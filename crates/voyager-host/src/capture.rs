use serde::{Deserialize, Serialize};
use voyager_protocol::library::LaunchMode;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HardwareEncoderBackend {
    NvidiaNvenc,
    AmdAmf,
    IntelQsv,
    SoftwareFallback,
}

impl HardwareEncoderBackend {
    pub fn as_label(self) -> &'static str {
        match self {
            Self::NvidiaNvenc => "NVENC (Ultra-Low-Latency)",
            Self::AmdAmf => "AMD AMF (Speed / Ultra-Low-Latency)",
            Self::IntelQsv => "Intel QuickSync (Low-Latency)",
            Self::SoftwareFallback => "CPU Fallback",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioIsolationMode {
    /// Captures system virtual sink (Private Mode).
    VirtualSink,
    /// Captures only the launched game process via WASAPI Process Loopback (Ghost Mode).
    WasapiProcessLoopback,
}

pub fn audio_mode_for_launch(mode: LaunchMode) -> AudioIsolationMode {
    match mode {
        LaunchMode::GhostBackground => AudioIsolationMode::WasapiProcessLoopback,
        LaunchMode::PrivateMonitorOff | LaunchMode::Desktop => AudioIsolationMode::VirtualSink,
    }
}

/// Detects the primary GPU hardware encoder backend on the host PC.
#[cfg(windows)]
pub fn detect_hardware_encoder() -> HardwareEncoderBackend {
    use std::path::Path;
    if Path::new(r"C:\Windows\System32\nvEncodeAPI64.dll").exists() {
        return HardwareEncoderBackend::NvidiaNvenc;
    }
    if Path::new(r"C:\Windows\System32\amfrt64.dll").exists() {
        return HardwareEncoderBackend::AmdAmf;
    }
    if Path::new(r"C:\Windows\System32\libmfxhw64.dll").exists() {
        return HardwareEncoderBackend::IntelQsv;
    }
    HardwareEncoderBackend::SoftwareFallback
}

#[cfg(not(windows))]
pub fn detect_hardware_encoder() -> HardwareEncoderBackend {
    HardwareEncoderBackend::SoftwareFallback
}
