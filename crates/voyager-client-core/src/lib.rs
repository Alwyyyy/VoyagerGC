pub mod decoder;
#[cfg(target_os = "android")]
pub mod jni_android;
#[cfg(feature = "desktop-player")]
#[path = "desktop/player.rs"]
pub mod player;

use anyhow::{anyhow, Result};
use decoder::{FramePacer, FramePacingPolicy};
use std::ffi::{CStr, CString};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::os::raw::c_char;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use voyager_protocol::abr::{AbrDecision, NetworkTelemetry};
use voyager_protocol::audio_codec::decode_stereo_ima_adpcm;
use voyager_protocol::device::{DeviceProfile, NegotiatedStreamTarget};
use voyager_protocol::library::{GameEntry, LaunchMode};
use voyager_protocol::media::{FrameReassembler, VideoCodecFormat};
use voyager_protocol::packet::{Packet, SessionState};
use voyager_protocol::pairing::PairingTicket;
use voyager_transport::crypto::PeerRole;
use voyager_transport::lan_beacon::discover_lan_host;
use voyager_transport::session::{EncryptedUdpEndpoint, MAX_UDP_DATAGRAM};
use voyager_transport::wan::ConnectionPath;

#[derive(Debug, Clone)]
pub struct StreamBenchmarkReport {
    pub codec: VideoCodecFormat,
    pub frames_received: u32,
    pub valid_frames: u32,
    pub keyframes: u32,
    pub audio_frames_received: u32,
    pub decoded_audio_samples: usize,
    pub elapsed_secs: f32,
    pub effective_fps: f32,
    pub avg_frame_kb: f32,
    pub throughput_mbps: f32,
    pub avg_frame_latency_ms: f32,
    pub fec_recoveries: u64,
    pub dropped_incomplete_frames: u64,
}

pub struct VoyagerClient {
    endpoint: EncryptedUdpEndpoint,
    host_addr: SocketAddr,
    pub connection_path: ConnectionPath,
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
        let lan_candidate: Option<SocketAddr> = match discover_lan_host(
            &ticket.host_public_key_b64,
            Duration::from_millis(400),
        )
        .await
        {
            Some(lan_addr) => Some(lan_addr),
            None => format!("{}:{}", ticket.lan_hint, ticket.udp_port)
                .parse()
                .ok(),
        };
        let vpn_candidate = ticket.tailscale_ip.as_ref().and_then(|ip| {
            format!("{}:{}", ip, ticket.udp_port)
                .parse::<SocketAddr>()
                .ok()
        });
        let wan_candidate: Option<SocketAddr> = ticket
            .wan_endpoint
            .as_deref()
            .and_then(|s| s.parse::<SocketAddr>().ok());

        let shared_key = ticket.session_key_bytes()?;
        let bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0);
        let endpoint = EncryptedUdpEndpoint::bind(bind_addr, shared_key, PeerRole::Client).await?;

        let hello = Packet::HandshakeHello {
            client_name,
            device,
            requested_max_height,
            requested_fps,
        };

        // Race LAN Direct and WAN P2P hole-punching simultaneously; first authenticated ack wins.
        if let Some(lan_addr) = lan_candidate {
            let _ = endpoint.send_packet(&hello, lan_addr).await;
        }
        if let Some(wan_addr) = wan_candidate {
            let _ = endpoint.send_nat_punch(wan_addr, 0x5647_4332).await;
            let _ = endpoint.send_packet(&hello, wan_addr).await;
        }

        let mut vpn_retry = vpn_candidate.filter(|addr| Some(*addr) != lan_candidate);
        let deadline = Instant::now() + Duration::from_secs(5);
        while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
            let wait = if vpn_retry.is_some() {
                remaining.min(Duration::from_millis(300))
            } else {
                remaining
            };
            let (pkt, peer) = match tokio::time::timeout(wait, endpoint.recv_packet()).await {
                Ok(result) => result?,
                Err(_) => {
                    if let Some(addr) = vpn_retry.take() {
                        endpoint.send_packet(&hello, addr).await?;
                        continue;
                    }
                    break;
                }
            };
            match pkt {
                Packet::HandshakeAck {
                    host_name,
                    negotiated,
                    encoder_backend,
                } => {
                    let connection_path = if Some(peer) == vpn_candidate {
                        ConnectionPath::Tailscale
                    } else if Some(peer) == wan_candidate && Some(peer) != lan_candidate {
                        ConnectionPath::WanP2p
                    } else {
                        ConnectionPath::LanDirect
                    };
                    return Ok(Self {
                        endpoint,
                        host_addr: peer,
                        connection_path,
                        host_name,
                        negotiated,
                        encoder_backend,
                        state: SessionState::Library,
                    });
                }
                Packet::NatPunch { .. } => continue,
                other => return Err(anyhow!("unexpected handshake response: {other:?}")),
            }
        }

        Err(anyhow!("timed out waiting for HandshakeAck from host"))
    }

    pub async fn fetch_library(&self) -> Result<Vec<GameEntry>> {
        let mut buffer = Box::new([0; voyager_transport::session::MAX_UDP_DATAGRAM]);
        for _ in 0..3 {
            self.endpoint
                .send_packet(&Packet::LibraryRequest, self.host_addr)
                .await?;
            let mut library = voyager_protocol::library::LibraryAssembler::default();
            let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
            while let Ok(result) = tokio::time::timeout_at(
                deadline,
                self.endpoint.recv_packet_with_buffer(&mut buffer),
            )
            .await
            {
                let (packet, peer) = result?;
                if peer != self.host_addr {
                    continue;
                }
                match packet {
                    Packet::LibraryResponse { games } => return Ok(games),
                    Packet::LibraryPage(page) => {
                        if let Some(games) = library.push(page) {
                            return Ok(games);
                        }
                    }
                    _ => {}
                }
            }
        }
        Err(anyhow!("timed out waiting for the game library"))
    }

    pub async fn measure_rtt_ms(&self) -> Result<f32> {
        let now_us = now_micros();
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
        let done_us = now_micros();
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

    /// Streams live encrypted desktop video (H.264 Annex-B or JPEG) + WASAPI IMA-ADPCM audio.
    pub async fn run_live_stream_benchmark(
        &self,
        width: u16,
        height: u16,
        fps: u8,
        max_frames: u32,
        codec: VideoCodecFormat,
    ) -> Result<StreamBenchmarkReport> {
        let stream_id = now_micros();
        self.endpoint
            .send_packet(
                &Packet::StartStream {
                    stream_id,
                    width,
                    height,
                    fps: u16::from(fps),
                    max_frames,
                    codec,
                    manual_bitrate_kbps: None,
                    full_range: false,
                    hdr: false,
                    audio_channels: None,
                },
                self.host_addr,
            )
            .await?;

        let mut reassembler = FrameReassembler::for_stream(stream_id);
        let mut pacer = FramePacer::new(FramePacingPolicy::PreferLowestLatency);
        let started = Instant::now();
        let mut observed_codec = codec;
        let mut frames_received = 0u32;
        let mut valid_frames = 0u32;
        let mut keyframes = 0u32;
        let mut audio_frames_received = 0u32;
        let mut decoded_audio_samples = 0usize;
        let mut total_bytes = 0usize;
        let mut total_latency_ms = 0.0f64;
        let mut recv_buffer = Box::new([0u8; MAX_UDP_DATAGRAM]);
        let mut first_frame_at = None;
        let mut last_frame_at = started;

        let deadline = started + Duration::from_secs(15);
        while frames_received < max_frames {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            let recv = tokio::time::timeout(
                remaining.min(Duration::from_secs(3)),
                self.endpoint.recv_packet_with_buffer(&mut recv_buffer),
            )
            .await;
            let Ok(Ok((packet, _))) = recv else {
                break;
            };
            match packet {
                Packet::AudioFrame(audio) if audio.stream_id == stream_id => {
                    audio_frames_received += 1;
                    decoded_audio_samples += decode_stereo_ima_adpcm(&audio.payload).len();
                }
                Packet::VideoShard(shard) => {
                    if let Some(frame) = reassembler.push_shard(shard) {
                        if pacer.should_render(frame.frame_id, 0) {
                            observed_codec = frame.codec;
                            last_frame_at = Instant::now();
                            first_frame_at.get_or_insert(last_frame_at);
                            frames_received += 1;
                            total_bytes += frame.data.len();
                            if frame.is_keyframe {
                                keyframes += 1;
                            }
                            let is_valid = match frame.codec {
                                VideoCodecFormat::JpegBaseline => {
                                    frame.data.len() >= 4
                                        && frame.data[0..2] == [0xFF, 0xD8]
                                        && frame.data[frame.data.len() - 2..] == [0xFF, 0xD9]
                                }
                                VideoCodecFormat::H264AnnexB | VideoCodecFormat::HevcAnnexB => {
                                    frame.data.windows(4).any(|w| w == [0, 0, 0, 1])
                                        || frame.data.windows(3).any(|w| w == [0, 0, 1])
                                }
                            };
                            if is_valid {
                                valid_frames += 1;
                            }
                            let lat_us = now_micros().saturating_sub(frame.capture_time_us);
                            total_latency_ms += (lat_us as f64) / 1000.0;
                        }
                    }
                }
                _ => {}
            }
        }

        let _ = self
            .endpoint
            .send_packet(&Packet::StopStream, self.host_addr)
            .await;

        let elapsed_secs = first_frame_at
            .map(|first| (last_frame_at - first).as_secs_f32())
            .unwrap_or(0.0);
        let effective_fps = if elapsed_secs > 0.0 {
            frames_received.saturating_sub(1) as f32 / elapsed_secs
        } else {
            0.0
        };
        let avg_frame_kb = if frames_received > 0 {
            (total_bytes as f32 / frames_received as f32) / 1024.0
        } else {
            0.0
        };
        let throughput_mbps = if elapsed_secs > 0.0 {
            (total_bytes as f32 * 8.0) / elapsed_secs / 1_000_000.0
        } else {
            0.0
        };
        let avg_frame_latency_ms = if frames_received > 0 {
            (total_latency_ms / f64::from(frames_received)) as f32
        } else {
            0.0
        };

        Ok(StreamBenchmarkReport {
            codec: observed_codec,
            frames_received,
            valid_frames,
            keyframes,
            audio_frames_received,
            decoded_audio_samples,
            elapsed_secs,
            effective_fps,
            avg_frame_kb,
            throughput_mbps,
            avg_frame_latency_ms,
            fec_recoveries: reassembler.total_fec_recoveries(),
            dropped_incomplete_frames: reassembler.dropped_incomplete_frames(),
        })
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

fn now_micros() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_micros() as u64)
        .unwrap_or(0)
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
