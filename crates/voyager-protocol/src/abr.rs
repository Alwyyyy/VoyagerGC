use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NetworkTelemetry {
    pub rtt_ms: f32,
    pub jitter_ms: f32,
    pub packet_loss_pct: f32,
    pub decode_ms: f32,
    pub client_queue_frames: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AbrConfig {
    pub min_bitrate_kbps: u32,
    pub max_bitrate_kbps: u32,
    pub initial_bitrate_kbps: u32,
    pub bt_coexistence_guard: bool,
}

impl Default for AbrConfig {
    fn default() -> Self {
        Self {
            min_bitrate_kbps: 2_000,
            max_bitrate_kbps: 18_000,
            initial_bitrate_kbps: 8_000,
            bt_coexistence_guard: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CongestionState {
    Stable,
    CoexistenceThrottled,
    SevereCongestion,
    Recovering,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AbrDecision {
    pub target_bitrate_kbps: u32,
    pub fec_percentage: u8,
    pub request_idr_keyframe: bool,
    pub state: CongestionState,
}

/// Real-time EWMA Adaptive Bitrate and Dynamic FEC controller designed to keep frame queues near zero.
#[derive(Debug, Clone)]
pub struct AbrController {
    config: AbrConfig,
    current_bitrate_kbps: u32,
    stream_ceiling_kbps: u32,
    current_fec_percentage: u8,
    baseline_rtt_ms: f32,
    ewma_rtt_ms: f32,
    ewma_jitter_ms: f32,
    stable_ticks: u32,
}

impl AbrController {
    pub fn new(config: AbrConfig) -> Self {
        let start = config
            .initial_bitrate_kbps
            .clamp(config.min_bitrate_kbps, config.max_bitrate_kbps);
        Self {
            config,
            current_bitrate_kbps: start,
            stream_ceiling_kbps: config.max_bitrate_kbps,
            current_fec_percentage: 10,
            baseline_rtt_ms: 0.0,
            ewma_rtt_ms: 0.0,
            ewma_jitter_ms: 0.0,
            stable_ticks: 0,
        }
    }

    pub fn set_stream_ceiling(&mut self, ceiling_kbps: Option<u32>) {
        self.stream_ceiling_kbps = ceiling_kbps
            .unwrap_or(self.config.max_bitrate_kbps)
            .min(self.config.max_bitrate_kbps);
        self.current_bitrate_kbps = self.current_bitrate_kbps.min(self.stream_ceiling_kbps);
        self.stable_ticks = 0;
    }

    pub fn current_bitrate_kbps(&self) -> u32 {
        self.current_bitrate_kbps
    }

    pub fn current_fec_percentage(&self) -> u8 {
        self.current_fec_percentage
    }

    pub fn update(&mut self, sample: NetworkTelemetry) -> AbrDecision {
        let rtt = sample.rtt_ms.max(0.5);
        let jitter = sample.jitter_ms.max(0.0);

        if self.baseline_rtt_ms == 0.0 {
            self.baseline_rtt_ms = rtt;
            self.ewma_rtt_ms = rtt;
            self.ewma_jitter_ms = jitter;
        } else {
            // Track slow minimum RTT floor so baseline adapts between LAN and WAN roaming.
            if rtt < self.baseline_rtt_ms {
                self.baseline_rtt_ms = 0.7 * self.baseline_rtt_ms + 0.3 * rtt;
            } else {
                self.baseline_rtt_ms = 0.995 * self.baseline_rtt_ms + 0.005 * rtt;
            }
            self.ewma_rtt_ms = 0.75 * self.ewma_rtt_ms + 0.25 * rtt;
            self.ewma_jitter_ms = 0.75 * self.ewma_jitter_ms + 0.25 * jitter;
        }

        let rtt_inflation = self.ewma_rtt_ms - self.baseline_rtt_ms;
        let queue_overload = sample.client_queue_frames >= 2;
        let severe = sample.packet_loss_pct >= 3.0 || rtt_inflation >= 35.0 || queue_overload;
        let min_bitrate = self
            .config
            .min_bitrate_kbps
            .min((self.stream_ceiling_kbps / 2).max(500));
        let bt_spike = self.config.bt_coexistence_guard
            && (jitter >= 15.0 || rtt_inflation >= 15.0 || sample.packet_loss_pct >= 1.0);

        if severe {
            self.stable_ticks = 0;
            let dropped = (u64::from(self.current_bitrate_kbps) * 65 / 100) as u32;
            self.current_bitrate_kbps = dropped.max(min_bitrate);
            self.current_fec_percentage =
                if rtt_inflation >= 35.0 || (queue_overload && sample.packet_loss_pct < 3.0) {
                    10
                } else if sample.packet_loss_pct >= 5.0 {
                    20
                } else {
                    15
                };
            return AbrDecision {
                target_bitrate_kbps: self.current_bitrate_kbps,
                fec_percentage: self.current_fec_percentage,
                request_idr_keyframe: sample.packet_loss_pct >= 5.0,
                state: CongestionState::SevereCongestion,
            };
        }

        if bt_spike {
            self.stable_ticks = 0;
            let capped_max = (self.stream_ceiling_kbps / 2).max(min_bitrate);
            let reduced = (u64::from(self.current_bitrate_kbps) * 80 / 100) as u32;
            self.current_bitrate_kbps = reduced.clamp(min_bitrate, capped_max);
            self.current_fec_percentage = 15;
            return AbrDecision {
                target_bitrate_kbps: self.current_bitrate_kbps,
                fec_percentage: self.current_fec_percentage,
                request_idr_keyframe: false,
                state: CongestionState::CoexistenceThrottled,
            };
        }

        self.stable_ticks = self.stable_ticks.saturating_add(1);
        let state =
            if self.stable_ticks >= 4 && self.current_bitrate_kbps < self.stream_ceiling_kbps {
                self.current_bitrate_kbps =
                    (self.current_bitrate_kbps + 500).min(self.stream_ceiling_kbps);
                self.stable_ticks = 0;
                CongestionState::Recovering
            } else {
                CongestionState::Stable
            };

        self.current_fec_percentage = if sample.packet_loss_pct > 0.5 { 15 } else { 10 };
        AbrDecision {
            target_bitrate_kbps: self.current_bitrate_kbps,
            fec_percentage: self.current_fec_percentage,
            request_idr_keyframe: false,
            state,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_ceiling_survives_congestion_and_recovery() {
        let mut abr = AbrController::new(AbrConfig::default());
        abr.set_stream_ceiling(Some(1500));
        let calm = NetworkTelemetry {
            rtt_ms: 45.0,
            jitter_ms: 1.0,
            packet_loss_pct: 0.0,
            decode_ms: 5.0,
            client_queue_frames: 0,
        };
        for _ in 0..15 {
            assert_eq!(abr.update(calm).target_bitrate_kbps, 1500);
        }
        let busy = abr.update(NetworkTelemetry {
            client_queue_frames: 4,
            ..calm
        });
        assert_eq!(busy.target_bitrate_kbps, 975);
        assert_eq!(busy.fec_percentage, 10);
        abr.set_stream_ceiling(Some(900));
        assert_eq!(abr.update(calm).target_bitrate_kbps, 900);
    }

    #[test]
    fn cuts_bitrate_immediately_on_wifi_bluetooth_spike() {
        let mut abr = AbrController::new(AbrConfig {
            min_bitrate_kbps: 2_000,
            max_bitrate_kbps: 16_000,
            initial_bitrate_kbps: 10_000,
            bt_coexistence_guard: true,
        });

        let base = abr.update(NetworkTelemetry {
            rtt_ms: 4.0,
            jitter_ms: 1.0,
            packet_loss_pct: 0.0,
            decode_ms: 14.0,
            client_queue_frames: 0,
        });
        assert_eq!(base.state, CongestionState::Stable);

        let spike = abr.update(NetworkTelemetry {
            rtt_ms: 165.0,
            jitter_ms: 80.0,
            packet_loss_pct: 5.0,
            decode_ms: 15.0,
            client_queue_frames: 3,
        });
        assert_eq!(spike.state, CongestionState::SevereCongestion);
        assert_eq!(spike.target_bitrate_kbps, 6_500);
        assert_eq!(spike.fec_percentage, 10);
        assert!(spike.request_idr_keyframe);
    }

    #[test]
    fn recovers_bitrate_gradually_when_network_stabilizes() {
        let mut abr = AbrController::new(AbrConfig {
            min_bitrate_kbps: 2_000,
            max_bitrate_kbps: 12_000,
            initial_bitrate_kbps: 5_000,
            bt_coexistence_guard: false,
        });

        let calm = NetworkTelemetry {
            rtt_ms: 3.0,
            jitter_ms: 0.5,
            packet_loss_pct: 0.0,
            decode_ms: 12.0,
            client_queue_frames: 0,
        };
        for _ in 0..3 {
            let d = abr.update(calm);
            assert_eq!(d.state, CongestionState::Stable);
        }
        let rec = abr.update(calm);
        assert_eq!(rec.state, CongestionState::Recovering);
        assert_eq!(rec.target_bitrate_kbps, 5_500);
    }
}
