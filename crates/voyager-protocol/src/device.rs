use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VideoCodec {
    H264,
    Hevc,
    Av1,
}

fn default_refresh_hz() -> u32 {
    60
}

fn default_wifi_5ghz() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceProfile {
    pub model_name: String,
    pub screen_width: u32,
    pub screen_height: u32,
    #[serde(default = "default_refresh_hz")]
    pub display_refresh_hz: u32,
    pub max_decode_width: u32,
    pub max_decode_height: u32,
    pub max_decode_fps: u32,
    pub max_pixels_per_sec: u64,
    pub supports_hevc: bool,
    pub supports_av1: bool,
    #[serde(default)]
    pub bluetooth_gamepad_active: bool,
    #[serde(default = "default_wifi_5ghz")]
    pub wifi_band_5ghz: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct NegotiatedStreamTarget {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub codec: VideoCodec,
    pub initial_bitrate_kbps: u32,
    pub bt_coexistence_guard: bool,
}

impl DeviceProfile {
    /// Conservative mobile profile for mid-range 1080p60 hardware decoders (e.g., Snapdragon 685).
    pub fn midrange_20_9_60fps(model_name: impl Into<String>) -> Self {
        Self {
            model_name: model_name.into(),
            screen_width: 2400,
            screen_height: 1080,
            display_refresh_hz: 120,
            max_decode_width: 1920,
            max_decode_height: 1080,
            max_decode_fps: 60,
            max_pixels_per_sec: 1920 * 1080 * 60,
            supports_hevc: true,
            supports_av1: false,
            bluetooth_gamepad_active: true,
            wifi_band_5ghz: false,
        }
    }

    /// Computes an aspect-ratio-preserving resolution and FPS strictly within hardware decoder
    /// and phone display refresh-rate limits, snapping cleanly to the panel's cadence.
    pub fn negotiate_stream_target(
        &self,
        requested_max_height: u32,
        requested_fps: u32,
    ) -> NegotiatedStreamTarget {
        let display_hz = self.display_refresh_hz.clamp(30, 240);
        let raw_fps = requested_fps
            .min(self.max_decode_fps.max(15))
            .min(display_hz)
            .clamp(15, 240);

        // Snap to clean display refresh cadence to avoid pulldown micro-stutter
        // (e.g., 120Hz -> 120/60/40/30, 90Hz -> 90/60/45/30, 60Hz -> 60/30).
        let safe_fps = if raw_fps > 120 {
            raw_fps
        } else if raw_fps >= 115 && display_hz >= 120 {
            120
        } else if raw_fps >= 85 && display_hz >= 90 {
            90
        } else if raw_fps >= 58 {
            60
        } else if raw_fps >= 43 && display_hz == 90 {
            45
        } else {
            raw_fps
        }
        .min(raw_fps);

        let aspect = (self.screen_width.max(1) as f64) / (self.screen_height.max(1) as f64);

        let mut height = requested_max_height
            .min(self.screen_height)
            .min(self.max_decode_height)
            .max(360);
        let mut width = ((height as f64) * aspect).round() as u32;

        if width > self.max_decode_width {
            width = self.max_decode_width;
            height = ((width as f64) / aspect).round() as u32;
        }

        // Enforce decoder pixel-rate budget while preserving aspect ratio.
        let mut pixels_per_sec = u64::from(width) * u64::from(height) * u64::from(safe_fps);
        if pixels_per_sec > self.max_pixels_per_sec && self.max_pixels_per_sec > 0 {
            let scale = (self.max_pixels_per_sec as f64 / pixels_per_sec as f64).sqrt();
            width = ((width as f64) * scale).floor() as u32;
            height = ((height as f64) * scale).floor() as u32;
            pixels_per_sec = u64::from(width) * u64::from(height) * u64::from(safe_fps);
        }

        // Align dimensions down to multiples of 8 for hardware encoders/decoders.
        width = (width / 8).max(80) * 8;
        height = (height / 8).max(45) * 8;

        let codec = if self.supports_hevc {
            VideoCodec::Hevc
        } else {
            VideoCodec::H264
        };

        let bt_coexistence_guard = self.bluetooth_gamepad_active && !self.wifi_band_5ghz;
        let base_bitrate = if pixels_per_sec <= 1600 * 720 * 30 {
            4_500
        } else if pixels_per_sec <= 1600 * 720 * 60 {
            8_000
        } else {
            14_000
        };

        let initial_bitrate_kbps = if bt_coexistence_guard {
            base_bitrate.min(7_000)
        } else {
            base_bitrate
        };

        NegotiatedStreamTarget {
            width,
            height,
            fps: safe_fps,
            codec,
            initial_bitrate_kbps,
            bt_coexistence_guard,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamps_midrange_decoder_without_breaking_20_9_aspect() {
        let profile = DeviceProfile::midrange_20_9_60fps("Redmi Note 12 4G");
        let target = profile.negotiate_stream_target(720, 120);

        assert_eq!(target.width, 1600);
        assert_eq!(target.height, 720);
        assert_eq!(target.fps, 60);
        assert_eq!(target.codec, VideoCodec::Hevc);
        assert!(target.bt_coexistence_guard);
        assert!(target.initial_bitrate_kbps <= 7_000);
    }

    #[test]
    fn enforces_max_decode_width_for_1080p_request() {
        let profile = DeviceProfile::midrange_20_9_60fps("Midrange 20:9");
        let target = profile.negotiate_stream_target(1080, 60);

        assert!(target.width <= 1920);
        assert_eq!(target.width % 8, 0);
        assert_eq!(target.height % 8, 0);
        assert_eq!(target.fps, 60);
    }

    #[test]
    fn negotiates_90hz_and_120hz_and_deserializes_android_profile_json() {
        let json = r#"{
            "model_name": "Pixel 9 Pro",
            "screen_width": 2400,
            "screen_height": 1080,
            "display_refresh_hz": 120,
            "max_decode_width": 1920,
            "max_decode_height": 1080,
            "max_decode_fps": 120,
            "max_pixels_per_sec": 248832000,
            "supports_hevc": true,
            "supports_av1": true,
            "bluetooth_gamepad_active": false,
            "wifi_band_5ghz": true
        }"#;
        let profile: DeviceProfile = serde_json::from_str(json).expect("deserialize profile");
        let mut profile_240 = profile.clone();
        profile_240.display_refresh_hz = 240;
        profile_240.max_decode_fps = 240;
        assert_eq!(profile_240.negotiate_stream_target(720, 240).fps, 240);
        assert_eq!(profile_240.negotiate_stream_target(720, 15).fps, 15);

        let target_120 = profile.negotiate_stream_target(720, 120);
        assert_eq!(target_120.fps, 120);

        let mut profile_90 = profile.clone();
        profile_90.display_refresh_hz = 90;
        let target_90 = profile_90.negotiate_stream_target(720, 120);
        assert_eq!(target_90.fps, 90);
    }
}
