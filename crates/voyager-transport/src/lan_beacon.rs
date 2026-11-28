use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;
use tokio::net::UdpSocket;
use tracing::{debug, warn};
use voyager_protocol::DEFAULT_LAN_BEACON_PORT;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LanBeaconPayload {
    pub host_name: String,
    pub host_public_key_b64: String,
    pub udp_port: u16,
}

/// Broadcasts host presence on local LAN so clients on the same Wi-Fi auto-connect with <2ms latency.
pub async fn run_lan_beacon(payload: LanBeaconPayload) {
    let bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0);
    let Ok(socket) = UdpSocket::bind(bind_addr).await else {
        warn!("Failed to bind LAN discovery broadcaster");
        return;
    };
    if let Err(err) = socket.set_broadcast(true) {
        warn!("Failed to enable UDP broadcast for LAN discovery: {err}");
        return;
    }

    let broadcast_target =
        SocketAddr::new(IpAddr::V4(Ipv4Addr::BROADCAST), DEFAULT_LAN_BEACON_PORT);
    let Ok(encoded) = serde_json::to_vec(&payload) else {
        return;
    };

    let mut ticker = tokio::time::interval(Duration::from_secs(2));
    loop {
        ticker.tick().await;
        if let Err(err) = socket.send_to(&encoded, broadcast_target).await {
            debug!("LAN beacon send skipped: {err}");
        }
    }
}

/// Listens briefly for a matching host LAN beacon before falling back to P2P/WAN hints.
pub async fn discover_lan_host(
    expected_public_key_b64: &str,
    timeout: Duration,
) -> Option<SocketAddr> {
    let bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), DEFAULT_LAN_BEACON_PORT);
    let socket = UdpSocket::bind(bind_addr).await.ok()?;
    let mut buf = [0u8; 1024];

    let deadline = tokio::time::Instant::now() + timeout;
    while tokio::time::Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(remaining, socket.recv_from(&mut buf)).await {
            Ok(Ok((len, src))) => {
                if let Ok(beacon) = serde_json::from_slice::<LanBeaconPayload>(&buf[..len]) {
                    if beacon.host_public_key_b64 == expected_public_key_b64 {
                        return Some(SocketAddr::new(src.ip(), beacon.udp_port));
                    }
                }
            }
            _ => break,
        }
    }
    None
}
