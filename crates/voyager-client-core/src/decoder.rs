/// Zero-queue frame pacing policy that drops stale frames instead of letting decode latency stack.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FramePacingPolicy {
    PreferLowestLatency,
    Balanced,
}

#[derive(Debug, Clone)]
pub struct FramePacer {
    policy: FramePacingPolicy,
    last_rendered_frame_id: u32,
    dropped_stale_frames: u64,
}

impl FramePacer {
    pub fn new(policy: FramePacingPolicy) -> Self {
        Self {
            policy,
            last_rendered_frame_id: 0,
            dropped_stale_frames: 0,
        }
    }

    /// Returns true if the frame should be submitted to the hardware surface immediately.
    pub fn should_render(&mut self, frame_id: u32, queued_frames: u8) -> bool {
        if frame_id <= self.last_rendered_frame_id {
            self.dropped_stale_frames += 1;
            return false;
        }
        if self.policy == FramePacingPolicy::PreferLowestLatency && queued_frames > 1 {
            self.dropped_stale_frames += 1;
            return false;
        }
        self.last_rendered_frame_id = frame_id;
        true
    }

    pub fn dropped_stale_frames(&self) -> u64 {
        self.dropped_stale_frames
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drops_excess_queued_frames_in_lowest_latency_mode() {
        let mut pacer = FramePacer::new(FramePacingPolicy::PreferLowestLatency);
        assert!(pacer.should_render(1, 0));
        assert!(!pacer.should_render(2, 2));
        assert!(pacer.should_render(3, 0));
        assert_eq!(pacer.dropped_stale_frames(), 1);
    }
}
