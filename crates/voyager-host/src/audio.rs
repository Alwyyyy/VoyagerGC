use voyager_protocol::library::LaunchMode;
use voyager_protocol::media::AudioFramePacket;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioCaptureConfig {
    pub sample_rate_hz: u32,
    pub channels: u8,
    pub frame_duration_ms: u16,
    pub isolation: AudioIsolationMode,
}

impl AudioCaptureConfig {
    pub fn low_latency_stereo(mode: LaunchMode) -> Self {
        Self {
            sample_rate_hz: 48_000,
            channels: 2,
            frame_duration_ms: 20,
            isolation: audio_mode_for_launch(mode),
        }
    }

    pub fn samples_per_frame(&self) -> usize {
        ((self.sample_rate_hz as usize) * usize::from(self.frame_duration_ms)) / 1_000
    }
}

/// Frames low-latency audio payloads with monotonic sequencing for encrypted UDP delivery.
pub struct AudioFramer {
    cfg: AudioCaptureConfig,
    seq: u32,
}

impl AudioFramer {
    pub fn new(cfg: AudioCaptureConfig) -> Self {
        Self { cfg, seq: 0 }
    }

    pub fn next_packet(
        &mut self,
        capture_time_us: u64,
        encoded_payload: Vec<u8>,
    ) -> AudioFramePacket {
        self.seq = self.seq.wrapping_add(1);
        AudioFramePacket {
            seq: self.seq,
            sample_rate_hz: self.cfg.sample_rate_hz,
            channels: self.cfg.channels,
            capture_time_us,
            payload: encoded_payload,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_wasapi_process_loopback_for_ghost_mode() {
        let ghost = AudioCaptureConfig::low_latency_stereo(LaunchMode::GhostBackground);
        assert_eq!(ghost.isolation, AudioIsolationMode::WasapiProcessLoopback);
        assert_eq!(ghost.samples_per_frame(), 960);

        let priv_mode = AudioCaptureConfig::low_latency_stereo(LaunchMode::PrivateMonitorOff);
        assert_eq!(priv_mode.isolation, AudioIsolationMode::VirtualSink);

        let mut framer = AudioFramer::new(ghost);
        let p1 = framer.next_packet(1000, vec![1, 2, 3, 4]);
        let p2 = framer.next_packet(21_000, vec![5, 6, 7, 8]);
        assert_eq!(p1.seq, 1);
        assert_eq!(p2.seq, 2);
        assert_eq!(p2.sample_rate_hz, 48_000);
    }
}
