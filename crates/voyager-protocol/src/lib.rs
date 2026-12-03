pub mod abr;
pub mod audio_codec;
pub mod device;
pub mod library;
pub mod media;
pub mod packet;
pub mod pairing;

pub const PROTOCOL_VERSION: u16 = 3;
pub const PROTOCOL_MAGIC: [u8; 4] = *b"VGC1";
pub const DEFAULT_UDP_PORT: u16 = 48900;
pub const DEFAULT_LAN_BEACON_PORT: u16 = 48901;
