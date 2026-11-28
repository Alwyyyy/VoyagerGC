pub mod decoder;

use anyhow::{anyhow, Result};
use std::ffi::{CStr, CString};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::os::raw::c_char;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use voyager_protocol::abr::{AbrDecision, NetworkTelemetry};
use voyager_protocol::device::{DeviceProfile, NegotiatedStreamTarget};
use voyager_protocol::library::{GameEntry, LaunchMode};
use voyager_protocol::packet::{Packet, SessionState};
use voyager_protocol::pairing::PairingTicket;
use voyager_transport::crypto::PeerRole;
use voyager_transport::lan_beacon::discover_lan_host;
use voyager_transport::session::EncryptedUdpEndpoint;

pub struct VoyagerClient {
    endpoint: EncryptedUdpEndpoint,
    host_addr: SocketAddr,
    pub host_name: String,
    pub negotiated: NegotiatedStreamTarget,
    pub encoder_backend: String,
    pub state: SessionState,
}

impl VoyagerClient {
    pub async fn connect_with_ticket(
        ticket: &PairingTicket,
        client_name: String,
        device: DeviceProfile,
        requested_max_height: u32,
        requested_fps: u32,
    ) -> Result<Self> {
        let host_addr = match discover_lan_host(
            &ticket.host_public_key_b64,
            Duration::from_millis(750),
        )
        .await
        {
            Some(lan_addr) => lan_addr,
            None => format!("{}:{}", ticket.lan_hint, ticket.udp_port).parse()?,
        };

        let shared_key = ticket.session_key_bytes()?;
        let bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0);
        let endpoint = EncryptedUdpEndpoint::bind(bind_addr, shared_key, PeerRole::Client).await?;

        endpoint
            .send_packet(
                &Packet::HandshakeHello {
                    client_name,
                    device,
                    requested_max_height,
                    requested_fps,
                },
                host_addr,
            )
            .await?;

        let (ack, peer) =
            tokio::time::timeout(Duration::from_secs(5), endpoint.recv_packet()).await??;
        match ack {
            Packet::HandshakeAck {
                host_name,
                negotiated,
                encoder_backend,
            } => Ok(Self {
                endpoint,
                host_addr: peer,
                host_name,
                negotiated,
                encoder_backend,
                state: SessionState::Library,
            }),
            other => Err(anyhow!("unexpected handshake response: {other:?}")),
        }
    }

    pub async fn fetch_library(&self) -> Result<Vec<GameEntry>> {
        self.endpoint
            .send_packet(&Packet::LibraryRequest, self.host_addr)
            .await?;
        let (resp, _) =
            tokio::time::timeout(Duration::from_secs(5), self.endpoint.recv_packet()).await??;
        match resp {
            Packet::LibraryResponse { games } => Ok(games),
            other => Err(anyhow!("unexpected library response: {other:?}")),
        }
    }

    pub async fn measure_rtt_ms(&self) -> Result<f32> {
        let now_us = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_micros() as u64)
            .unwrap_or(0);
        self.endpoint
            .send_packet(
                &Packet::Ping {
                    client_time_us: now_us,
                },
                self.host_addr,
            )
            .await?;
        let (resp, _) =
            tokio::time::timeout(Duration::from_secs(3), self.endpoint.recv_packet()).await??;
        let done_us = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_micros() as u64)
            .unwrap_or(now_us);
        match resp {
            Packet::Pong { client_time_us, .. } => {
                Ok((done_us.saturating_sub(client_time_us) as f32) / 1000.0)
            }
            other => Err(anyhow!("unexpected pong response: {other:?}")),
        }
    }

    pub async fn send_telemetry(&self, telemetry: NetworkTelemetry) -> Result<AbrDecision> {
        self.endpoint
            .send_packet(&Packet::TelemetryFeedback(telemetry), self.host_addr)
            .await?;
        let (resp, _) =
            tokio::time::timeout(Duration::from_secs(3), self.endpoint.recv_packet()).await??;
        match resp {
            Packet::AbrUpdate(decision) => Ok(decision),
            other => Err(anyhow!("unexpected ABR response: {other:?}")),
        }
    }

    pub async fn request_launch(&mut self, game_id: uuid::Uuid, mode: LaunchMode) -> Result<()> {
        self.endpoint
            .send_packet(&Packet::LaunchGame { game_id, mode }, self.host_addr)
            .await?;
        Ok(())
    }

    pub async fn stop_session(&mut self) -> Result<()> {
        self.endpoint
            .send_packet(&Packet::StopSession, self.host_addr)
            .await?;
        self.state = SessionState::Stopped;
        Ok(())
    }
}

/// C-ABI export callable from Android JNI to compute safe hardware decode parameters without Error -5.
///
/// # Safety
/// `profile_json` must be either null or a valid, NUL-terminated UTF-8 C string pointer.
/// The returned pointer (if non-null) must be freed with [`voyager_free_string`].
#[no_mangle]
pub unsafe extern "C" fn voyager_negotiate_profile_json(
    profile_json: *const c_char,
    requested_height: u32,
    requested_fps: u32,
) -> *mut c_char {
    if profile_json.is_null() {
        return std::ptr::null_mut();
    }
    let Ok(input) = CStr::from_ptr(profile_json).to_str() else {
        return std::ptr::null_mut();
    };
    let Ok(profile) = serde_json::from_str::<DeviceProfile>(input) else {
        return std::ptr::null_mut();
    };
    let target = profile.negotiate_stream_target(requested_height, requested_fps);
    let Ok(out_json) = serde_json::to_string(&target) else {
        return std::ptr::null_mut();
    };
    CString::new(out_json)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

/// Frees strings allocated by `voyager_negotiate_profile_json`.
///
/// # Safety
/// `ptr` must be either null or a pointer previously returned by [`voyager_negotiate_profile_json`],
/// and must not be freed more than once.
#[no_mangle]
pub unsafe extern "C" fn voyager_free_string(ptr: *mut c_char) {
    if !ptr.is_null() {
        let _ = CString::from_raw(ptr);
    }
}
