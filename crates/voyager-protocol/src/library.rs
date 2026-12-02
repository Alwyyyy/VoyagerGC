use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GameSource {
    Steam,
    Epic,
    Ea,
    Manual,
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LaunchMode {
    /// Turns off physical PC monitors while streaming on an isolated virtual display.
    PrivateMonitorOff,
    /// Keeps the PC usable by others via per-window capture and per-process audio isolation.
    GhostBackground,
    /// Direct desktop fallback when needed.
    Desktop,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameProfile {
    pub target_fps: u32,
    pub max_bitrate_kbps: u32,
    pub default_mode: LaunchMode,
    pub terminate_on_pause: bool,
}

impl Default for GameProfile {
    fn default() -> Self {
        Self {
            target_fps: 60,
            max_bitrate_kbps: 10_000,
            default_mode: LaunchMode::PrivateMonitorOff,
            terminate_on_pause: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameEntry {
    pub id: Uuid,
    pub title: String,
    pub source: GameSource,
    pub app_id: Option<String>,
    pub launch_target: String,
    pub working_dir: Option<String>,
    pub executable_hint: Option<String>,
    pub cover_path: Option<String>,
    pub profile: GameProfile,
}
