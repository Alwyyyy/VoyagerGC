use crate::crypto::{CryptoError, PeerRole, SessionCipher};
use crate::wan::{discover_public_endpoint, send_stun_keepalive, WanDiscoveryResult};
use std::net::SocketAddr;
use std::time::Duration;
use thiserror::Error;
use tokio::net::UdpSocket;
use voyager_protocol::packet::{decode_packet, encode_packet_into, Packet, WireError};

pub const MAX_UDP_DATAGRAM: usize = 65_507;

#[derive(Debug, Error)]
pub enum TransportError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("wire codec error: {0}")]
    Wire(#[from] WireError),
    #[error("crypto error: {0}")]
    Crypto(#[from] CryptoError),
}

/// Single-port encrypted UDP endpoint supporting seamless LAN <-> WAN peer roaming.
pub struct EncryptedUdpEndpoint {
    socket: UdpSocket,
    cipher: SessionCipher,
}

impl EncryptedUdpEndpoint {
    pub async fn bind(
        bind_addr: SocketAddr,
        shared_key: [u8; 32],
        role: PeerRole,
    ) -> Result<Self, TransportError> {
        let socket = UdpSocket::bind(bind_addr).await?;
        // Leave headroom for a burst of shards from a large keyframe on both Host and Client.
        let sock_ref = socket2::SockRef::from(&socket);
        let _ = sock_ref.set_send_buffer_size(2 * 1024 * 1024);
        let _ = sock_ref.set_recv_buffer_size(2 * 1024 * 1024);
        let _ = role;
        Ok(Self {
            socket,
            cipher: SessionCipher::new(shared_key, role),
        })
    }

    pub fn local_addr(&self) -> Result<SocketAddr, TransportError> {
        Ok(self.socket.local_addr()?)
    }

    /// Queries public STUN servers on this exact UDP socket to learn its external NAT-mapped address.
    pub async fn discover_wan_endpoint(&self, timeout: Duration) -> Option<WanDiscoveryResult> {
        discover_public_endpoint(&self.socket, timeout).await
    }

    /// Sends a lightweight STUN keepalive packet on this UDP socket to keep NAT pinholes open.
    pub async fn send_wan_keepalive(&self) {
        send_stun_keepalive(&self.socket).await;
    }

    /// Sends an authenticated UDP hole-punch packet to open stateful NAT pinholes before handshaking.
    pub async fn send_nat_punch(
        &self,
        target: SocketAddr,
        nonce: u64,
    ) -> Result<usize, TransportError> {
        self.send_packet(&Packet::NatPunch { nonce }, target).await
    }

    pub async fn send_packet(
        &self,
        packet: &Packet,
        target: SocketAddr,
    ) -> Result<usize, TransportError> {
        self.send_packet_buffered(packet, target, &mut Vec::new())
            .await
    }

    pub async fn send_packet_buffered(
        &self,
        packet: &Packet,
        target: SocketAddr,
        buffer: &mut Vec<u8>,
    ) -> Result<usize, TransportError> {
        self.cipher
            .seal_into(buffer, |buffer| -> Result<(), TransportError> {
                encode_packet_into(packet, buffer)?;
                Ok(())
            })?;
        Ok(self.socket.send_to(buffer, target).await?)
    }

    pub async fn recv_packet(&self) -> Result<(Packet, SocketAddr), TransportError> {
        let mut buf = Box::new([0u8; MAX_UDP_DATAGRAM]);
        self.recv_packet_with_buffer(&mut buf).await
    }

    pub async fn recv_packet_with_buffer(
        &self,
        buf: &mut [u8; MAX_UDP_DATAGRAM],
    ) -> Result<(Packet, SocketAddr), TransportError> {
        loop {
            let (len, peer) = self.socket.recv_from(buf).await?;
            match self.cipher.open_in_place(&mut buf[..len]) {
                Ok(plain) => {
                    let packet = decode_packet(plain)?;
                    return Ok((packet, peer));
                }
                Err(_) => {
                    // Drop unauthenticated or malformed stray UDP datagrams silently.
                    continue;
                }
            }
        }
    }
}

/// Detects the preferred outbound local IPv4 address without sending network traffic.
pub fn detect_local_ipv4() -> String {
    let Ok(sock) = std::net::UdpSocket::bind("0.0.0.0:0") else {
        return "127.0.0.1".into();
    };
    if sock.connect("8.8.8.8:80").is_ok() {
        if let Ok(addr) = sock.local_addr() {
            return addr.ip().to_string();
        }
    }
    "127.0.0.1".into()
}

/// Detects the local Tailscale IPv4 address (100.64.0.0/10) if Tailscale is connected.
pub fn detect_tailscale_ipv4() -> Option<String> {
    let sock = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("100.100.100.100:80").ok()?;
    if let std::net::IpAddr::V4(v4) = sock.local_addr().ok()?.ip() {
        let o = v4.octets();
        if o[0] == 100 && (o[1] & 0xC0) == 64 {
            return Some(v4.to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use voyager_protocol::device::DeviceProfile;

    #[test]
    fn full_video_shard_fits_ipv6_minimum_mtu_after_encryption() {
        use voyager_protocol::media::{
            packetize_video_frame, VideoCodecFormat, VideoFrameMeta, MAX_VIDEO_CHUNK_PAYLOAD,
        };
        let meta = VideoFrameMeta {
            stream_id: 1,
            frame_id: 1,
            width: 1920,
            height: 1080,
            codec: VideoCodecFormat::H264AnnexB,
            is_keyframe: true,
            capture_time_us: 0,
        };
        let shard = packetize_video_frame(meta, &[0; MAX_VIDEO_CHUNK_PAYLOAD], 20).remove(0);
        let mut wire = Vec::new();
        encode_packet_into(&Packet::VideoShard(shard), &mut wire).unwrap();
        let cipher = SessionCipher::new([0; 32], PeerRole::Host);
        let sealed = cipher.seal(&wire).unwrap();
        assert!(sealed.len() + 40 + 8 <= 1280);
    }

    #[tokio::test]
    async fn encrypted_udp_loopback_handshake() {
        let shared_key = [0x9Au8; 32];
        let host =
            EncryptedUdpEndpoint::bind("127.0.0.1:0".parse().unwrap(), shared_key, PeerRole::Host)
                .await
                .expect("bind host");
        let client = EncryptedUdpEndpoint::bind(
            "127.0.0.1:0".parse().unwrap(),
            shared_key,
            PeerRole::Client,
        )
        .await
        .expect("bind client");

        let host_addr = host.local_addr().unwrap();
        let hello = Packet::HandshakeHello {
            client_name: "Voyager-Unit-Test".into(),
            device: DeviceProfile::midrange_20_9_60fps("UnitPhone"),
            requested_max_height: 720,
            requested_fps: 60,
        };

        client.send_packet(&hello, host_addr).await.expect("send");
        let (received, from) = host.recv_packet().await.expect("recv");
        assert_eq!(received, hello);
        assert_eq!(from, client.local_addr().unwrap());
    }
}
