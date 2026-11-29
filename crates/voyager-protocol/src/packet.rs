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
        width: u16,
        height: u16,
        fps: u8,
        max_frames: u32,
        codec: VideoCodecFormat,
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
        width: u16,
        height: u16,
        fps: u8,
        codec: VideoCodecFormat,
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
}

pub fn encode_packet(packet: &Packet) -> Result<Vec<u8>, WireError> {
    let body = bincode::serialize(packet)?;
    let mut out = Vec::with_capacity(6 + body.len());
    out.extend_from_slice(&PROTOCOL_MAGIC);
    out.extend_from_slice(&PROTOCOL_VERSION.to_le_bytes());
    out.extend_from_slice(&body);
    Ok(out)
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
