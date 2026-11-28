use tracing::debug;
#[cfg(windows)]
use tracing::{info, warn};
use voyager_protocol::packet::GamepadState;

/// Binary report layout matching ViGEmBus `XUSB_REPORT` for Xbox 360 virtual controller injection.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct XusbGamepadReport {
    pub w_buttons: u16,
    pub left_trigger: u8,
    pub right_trigger: u8,
    pub thumb_lx: i16,
    pub thumb_ly: i16,
    pub thumb_rx: i16,
    pub thumb_ry: i16,
}

impl From<GamepadState> for XusbGamepadReport {
    fn from(s: GamepadState) -> Self {
        Self {
            w_buttons: (s.buttons_mask & 0xFFFF) as u16,
            left_trigger: s.left_trigger,
            right_trigger: s.right_trigger,
            thumb_lx: s.left_stick_x,
            thumb_ly: s.left_stick_y,
            thumb_rx: s.right_stick_x,
            thumb_ry: s.right_stick_y,
        }
    }
}

#[cfg(windows)]
struct ActiveVigemTarget {
    target: vigem_client::Xbox360Wired<vigem_client::Client>,
}

/// Live virtual Xbox 360 gamepad bridge backed by the signed `ViGEmBus` kernel driver on Windows.
pub struct VirtualGamepadBridge {
    last_seq: u32,
    last_state: GamepadState,
    last_report: XusbGamepadReport,
    total_packets: u64,
    vigem_enabled: bool,
    #[cfg(windows)]
    vigem_attempted: bool,
    #[cfg(windows)]
    vigem_target: Option<ActiveVigemTarget>,
}

impl VirtualGamepadBridge {
    pub fn new(vigem_enabled: bool) -> Self {
        Self {
            last_seq: 0,
            last_state: GamepadState::default(),
            last_report: XusbGamepadReport::default(),
            total_packets: 0,
            vigem_enabled,
            #[cfg(windows)]
            vigem_attempted: false,
            #[cfg(windows)]
            vigem_target: None,
        }
    }

    /// Lazily connects and plugs in a virtual Xbox 360 controller on first input packet.
    #[cfg(windows)]
    fn ensure_vigem_plugged(&mut self) {
        if !self.vigem_enabled || self.vigem_attempted {
            return;
        }
        self.vigem_attempted = true;
        match vigem_client::Client::connect() {
            Ok(client) => {
                let mut target =
                    vigem_client::Xbox360Wired::new(client, vigem_client::TargetId::XBOX360_WIRED);
                match target.plugin() {
                    Ok(()) => {
                        let _ = target.wait_ready();
                        info!("ViGEmBus virtual Xbox 360 controller plugged in");
                        self.vigem_target = Some(ActiveVigemTarget { target });
                    }
                    Err(err) => warn!("ViGEmBus target.plugin() failed: {:?}", err),
                }
            }
            Err(err) => warn!("ViGEmBus Client::connect() unavailable: {:?}", err),
        }
    }

    /// Applies an incoming gamepad packet only if its sequence number is fresher (UDP reorder guard),
    /// and injects the mapped XUSB report into ViGEmBus when available.
    pub fn apply_input(&mut self, seq: u32, state: GamepadState) -> bool {
        if seq <= self.last_seq && self.total_packets > 0 {
            return false;
        }
        self.last_seq = seq;
        self.last_state = state;
        self.last_report = XusbGamepadReport::from(state);
        self.total_packets += 1;

        #[cfg(windows)]
        {
            self.ensure_vigem_plugged();
            if let Some(active) = self.vigem_target.as_mut() {
                let report = vigem_client::XGamepad {
                    buttons: vigem_client::XButtons {
                        raw: self.last_report.w_buttons,
                    },
                    left_trigger: self.last_report.left_trigger,
                    right_trigger: self.last_report.right_trigger,
                    thumb_lx: self.last_report.thumb_lx,
                    thumb_ly: self.last_report.thumb_ly,
                    thumb_rx: self.last_report.thumb_rx,
                    thumb_ry: self.last_report.thumb_ry,
                };
                if let Err(err) = active.target.update(&report) {
                    warn!("ViGEmBus XUSB update failed: {:?}", err);
                }
            }
        }

        debug!(
            "Gamepad seq={} vigem={} buttons=0x{:04x} L=({},{}) R=({},{})",
            seq,
            self.vigem_enabled,
            self.last_report.w_buttons,
            self.last_report.thumb_lx,
            self.last_report.thumb_ly,
            self.last_report.thumb_rx,
            self.last_report.thumb_ry
        );
        true
    }

    /// Explicitly unplugs any active virtual controller (also happens automatically on Drop).
    pub fn disconnect(&mut self) {
        #[cfg(windows)]
        {
            if let Some(mut active) = self.vigem_target.take() {
                let _ = active.target.unplug();
                info!("ViGEmBus virtual Xbox 360 controller unplugged");
            }
            self.vigem_attempted = false;
        }
    }

    #[cfg(test)]
    pub fn last_state(&self) -> GamepadState {
        self.last_state
    }

    #[cfg(test)]
    pub fn last_xusb_report(&self) -> XusbGamepadReport {
        self.last_report
    }
}

impl Drop for VirtualGamepadBridge {
    fn drop(&mut self) {
        self.disconnect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drops_out_of_order_udp_gamepad_packets_and_maps_xusb_report() {
        let mut bridge = VirtualGamepadBridge::new(false);
        let s1 = GamepadState {
            buttons_mask: 0x1001,
            left_trigger: 180,
            right_trigger: 255,
            left_stick_x: 16_000,
            left_stick_y: -12_000,
            right_stick_x: 500,
            right_stick_y: -500,
        };
        let s2 = GamepadState {
            buttons_mask: 0x2000,
            ..Default::default()
        };

        assert!(bridge.apply_input(10, s1));
        assert!(!bridge.apply_input(9, s2));
        assert_eq!(bridge.last_state(), s1);
        assert_eq!(
            bridge.last_xusb_report(),
            XusbGamepadReport {
                w_buttons: 0x1001,
                left_trigger: 180,
                right_trigger: 255,
                thumb_lx: 16_000,
                thumb_ly: -12_000,
                thumb_rx: 500,
                thumb_ry: -500,
            }
        );
        assert!(bridge.apply_input(11, s2));
        assert_eq!(bridge.last_state(), s2);
    }
}
