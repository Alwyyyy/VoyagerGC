use tracing::debug;
use voyager_protocol::packet::GamepadState;

/// Tracks virtual controller input state destined for the signed ViGEmBus driver.
#[derive(Debug, Default)]
pub struct VirtualGamepadBridge {
    last_seq: u32,
    last_state: GamepadState,
    total_packets: u64,
}

impl VirtualGamepadBridge {
    pub fn new() -> Self {
        Self::default()
    }

    /// Applies an incoming gamepad packet only if its sequence number is fresher (UDP reorder guard).
    pub fn apply_input(&mut self, seq: u32, state: GamepadState) -> bool {
        if seq <= self.last_seq && self.total_packets > 0 {
            return false;
        }
        self.last_seq = seq;
        self.last_state = state;
        self.total_packets += 1;
        debug!(
            "Gamepad seq={} buttons=0x{:04x} L=({},{}) R=({},{})",
            seq,
            state.buttons_mask,
            state.left_stick_x,
            state.left_stick_y,
            state.right_stick_x,
            state.right_stick_y
        );
        true
    }

    #[cfg(test)]
    pub fn last_state(&self) -> GamepadState {
        self.last_state
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drops_out_of_order_udp_gamepad_packets() {
        let mut bridge = VirtualGamepadBridge::new();
        let s1 = GamepadState {
            buttons_mask: 1,
            ..Default::default()
        };
        let s2 = GamepadState {
            buttons_mask: 2,
            ..Default::default()
        };

        assert!(bridge.apply_input(10, s1));
        assert!(!bridge.apply_input(9, s2));
        assert_eq!(bridge.last_state(), s1);
        assert!(bridge.apply_input(11, s2));
        assert_eq!(bridge.last_state(), s2);
    }
}
