use crate::abr::{AbrDecision, NetworkTelemetry};
use crate::device::{DeviceProfile, NegotiatedStreamTarget};
use crate::library::{GameEntry, LaunchMode};
use crate::media::{AudioFramePacket, VideoChunkPacket, VideoCodecFormat};
use crate::{PROTOCOL_MAGIC, PROTOCOL_VERSION};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Error)]
pub enum WireError {
    #[error("packet too short (got {0} bytes)")]
    TooShort(usize),
    #[error("invalid protocol magic header")]
    InvalidMagic,
    #[error("unsupported protocol version {0}")]
    UnsupportedVersion(u16),
    #[error("bincode error: {0}")]
    Codec(#[from] bincode::Error),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SessionState {
    Library,
    LaunchingSplash {
        game_id: Uuid,
        game_title: String,
        status_text: String,
    },
    WaitingForWindow {
        game_id: Uuid,
        game_title: String,
    },
    InGame {
        game_id: Uuid,
        game_title: String,
        mode: LaunchMode,
    },
    Paused {
        game_id: Uuid,
    },
    Stopped,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GamepadState {
    pub buttons_mask: u32,
    pub left_trigger: u8,
    pub right_trigger: u8,
    pub left_stick_x: i16,
    pub left_stick_y: i16,
    pub right_stick_x: i16,
    pub right_stick_y: i16,
}

/// A pointer update. Wheel values use Windows wheel units (120 per detent).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MouseState {
    pub dx: i16,
    pub dy: i16,
    pub abs_x: u16,
    pub abs_y: u16,
    pub is_absolute: bool,
    /// Snapshot of all currently pressed buttons.
    pub buttons: u8,
    pub wheel_y: i16,
    pub wheel_x: i16,
}

impl MouseState {
    pub const LEFT: u8 = 1;
    pub const RIGHT: u8 = 2;
    pub const MIDDLE: u8 = 4;
    pub const BACK: u8 = 8;
    pub const FORWARD: u8 = 16;
}

/// A keyboard event injected on the Windows host (Unicode text and/or Win32 virtual-key code).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyboardEvent {
    pub text: String,
    pub vk_code: u16,
    /// Modifier bitmask: 1 = Ctrl, 2 = Shift, 4 = Alt.
    pub modifiers: u8,
}

impl KeyboardEvent {
    pub const MOD_CTRL: u8 = 1;
    pub const MOD_SHIFT: u8 = 2;
    pub const MOD_ALT: u8 = 4;
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Packet {
    HandshakeHello {
        client_name: String,
        device: DeviceProfile,
        requested_max_height: u32,
        requested_fps: u32,
    },
    HandshakeAck {
        host_name: String,
        negotiated: NegotiatedStreamTarget,
        encoder_backend: String,
    },
    LibraryRequest,
    LibraryResponse {
        games: Vec<GameEntry>,
    },
    AddManualGame {
        title: String,
        executable_path: String,
        cover_path: Option<String>,
    },
    LaunchGame {
        game_id: Uuid,
        mode: LaunchMode,
    },
    StopSession,
    SessionStateUpdate(SessionState),
    GamepadInput {
        seq: u32,
        state: GamepadState,
    },
    TelemetryFeedback(NetworkTelemetry),
    AbrUpdate(AbrDecision),
    StartStream {
        stream_id: u64,
        width: u16,
        height: u16,
        fps: u16,
        max_frames: u32,
        codec: VideoCodecFormat,
        manual_bitrate_kbps: Option<u32>,
        full_range: bool,
        hdr: bool,
        audio_channels: Option<u8>,
    },
    StopStream,
    VideoShard(VideoChunkPacket),
    AudioFrame(AudioFramePacket),
    NatPunch {
        nonce: u64,
    },
    Ping {
        client_time_us: u64,
    },
    Pong {
        client_time_us: u64,
        host_time_us: u64,
    },
    RequestKeyframe,
    PhoneStream {
        stream_id: u64,
        width: u16,
        height: u16,
        fps: u16,
        codec: VideoCodecFormat,
        manual_bitrate_kbps: Option<u32>,
        full_range: bool,
        hdr: bool,
        audio_channels: Option<u8>,
    },
    RequestArtwork,
    Artwork {
        id: Uuid,
        jpeg: String,
    },
    LaunchOnDisplay {
        game_id: Uuid,
        mode: LaunchMode,
        width: u16,
        height: u16,
    },
    InstallSteamGame {
        app_id: String,
    },
    MouseInput {
        seq: u32,
        state: MouseState,
    },
    GamepadRumble {
        low_freq: u8,
        high_freq: u8,
    },
    LibraryPage(crate::library::LibraryPage),
    KeyboardInput {
        seq: u32,
        event: KeyboardEvent,
    },
    CursorHint {
        is_text_input: bool,
    },
}

pub fn encode_packet(packet: &Packet) -> Result<Vec<u8>, WireError> {
    let mut out = Vec::new();
    encode_packet_into(packet, &mut out)?;
    Ok(out)
}

pub fn encode_packet_into(packet: &Packet, out: &mut Vec<u8>) -> Result<(), WireError> {
    out.extend_from_slice(&PROTOCOL_MAGIC);
    out.extend_from_slice(&PROTOCOL_VERSION.to_le_bytes());
    bincode::serialize_into(out, packet)?;
    Ok(())
}

pub fn decode_packet(bytes: &[u8]) -> Result<Packet, WireError> {
    if bytes.len() < 6 {
        return Err(WireError::TooShort(bytes.len()));
    }
    if bytes[0..4] != PROTOCOL_MAGIC {
        return Err(WireError::InvalidMagic);
    }
    let version = u16::from_le_bytes([bytes[4], bytes[5]]);
    if version != PROTOCOL_VERSION {
        return Err(WireError::UnsupportedVersion(version));
    }
    let packet = bincode::deserialize(&bytes[6..])?;
    Ok(packet)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_mouse_input() {
        let packet = Packet::MouseInput {
            seq: u32::MAX,
            state: MouseState {
                dx: -256,
                dy: 120,
                abs_x: u16::MAX,
                abs_y: 0,
                is_absolute: true,
                buttons: MouseState::LEFT | MouseState::BACK,
                wheel_y: -120,
                wheel_x: 120,
            },
        };
        assert_eq!(
            decode_packet(&encode_packet(&packet).unwrap()).unwrap(),
            packet
        );
    }

    #[test]
    fn round_trips_keyboard_and_cursor_hint() {
        let key = Packet::KeyboardInput {
            seq: 7,
            event: KeyboardEvent {
                text: "Hello!".into(),
                vk_code: 0x0D,
                modifiers: KeyboardEvent::MOD_CTRL,
            },
        };
        assert_eq!(decode_packet(&encode_packet(&key).unwrap()).unwrap(), key);

        let hint = Packet::CursorHint {
            is_text_input: true,
        };
        assert_eq!(decode_packet(&encode_packet(&hint).unwrap()).unwrap(), hint);
    }

    #[test]
    fn round_trips_extended_stream_requests() {
        for request in [
            Packet::StartStream {
                stream_id: 1,
                width: 1920,
                height: 1080,
                fps: 240,
                max_frames: 12,
                codec: VideoCodecFormat::HevcAnnexB,
                manual_bitrate_kbps: Some(100_000),
                full_range: true,
                hdr: true,
                audio_channels: Some(6),
            },
            Packet::PhoneStream {
                stream_id: 1,
                width: 2400,
                height: 1080,
                fps: 15,
                codec: VideoCodecFormat::H264AnnexB,
                manual_bitrate_kbps: None,
                full_range: false,
                hdr: false,
                audio_channels: None,
            },
        ] {
            assert_eq!(
                decode_packet(&encode_packet(&request).unwrap()).unwrap(),
                request
            );
        }
    }

    #[test]
    fn encodes_and_decodes_handshake_and_input_packets() {
        let pkt = Packet::HandshakeHello {
            client_name: "Android-Client".into(),
            device: DeviceProfile::midrange_20_9_60fps("TestPhone"),
            requested_max_height: 720,
            requested_fps: 60,
        };
        let wire = encode_packet(&pkt).expect("encode");
        let parsed = decode_packet(&wire).expect("decode");
        assert_eq!(parsed, pkt);

        let inp = Packet::GamepadInput {
            seq: 42,
            state: GamepadState {
                buttons_mask: 0x1001,
                left_trigger: 255,
                right_trigger: 120,
                left_stick_x: 12_000,
                left_stick_y: -8_000,
                right_stick_x: 0,
                right_stick_y: 4_000,
            },
        };
        let inp_wire = encode_packet(&inp).expect("encode input");
        assert!(inp_wire.len() < 48);
        assert_eq!(decode_packet(&inp_wire).expect("decode input"), inp);
    }
}
