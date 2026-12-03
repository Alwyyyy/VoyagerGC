use tracing::debug;
#[cfg(windows)]
use tracing::{info, warn};
use voyager_protocol::packet::{GamepadState, MouseState};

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
        let advance = seq.wrapping_sub(self.last_seq);
        if self.total_packets > 0 && (advance == 0 || advance >= 1 << 31) {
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
        self.last_seq = 0;
        self.total_packets = 0;
        self.last_state = GamepadState::default();
        self.last_report = XusbGamepadReport::default();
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

#[derive(Default)]
pub struct MouseBridge {
    last_seq: Option<u32>,
    buttons: u8,
}

impl MouseBridge {
    pub fn apply(&mut self, seq: u32, state: MouseState) {
        if self.last_seq.is_some_and(|last| {
            let distance = seq.wrapping_sub(last);
            distance == 0 || distance >= (1 << 31)
        }) {
            return;
        }
        self.last_seq = Some(seq);
        self.buttons = send_mouse(self.buttons, state);
    }

    pub fn reset(&mut self) {
        self.buttons = send_mouse(self.buttons, MouseState::default());
        self.last_seq = None;
    }
}

impl Drop for MouseBridge {
    fn drop(&mut self) {
        self.reset();
    }
}

#[cfg(not(windows))]
fn send_mouse(_buttons: u8, _state: MouseState) -> u8 {
    0
}

#[cfg(windows)]
mod mouse_win32 {
    use voyager_protocol::packet::MouseState;

    const MOVE: u32 = 0x0001;
    const VIRTUALDESK: u32 = 0x4000;
    const ABSOLUTE: u32 = 0x8000;
    const WHEEL: u32 = 0x0800;
    const HWHEEL: u32 = 0x1000;

    #[derive(Clone, Copy, Default)]
    #[repr(C)]
    pub(super) struct MouseInput {
        pub dx: i32,
        pub dy: i32,
        pub data: u32,
        pub flags: u32,
        time: u32,
        extra_info: usize,
    }

    // MOUSEINPUT is the largest member of the Win32 INPUT union and defines its alignment.
    #[derive(Clone, Copy, Default)]
    #[repr(C)]
    pub(super) struct Input {
        kind: u32,
        pub mouse: MouseInput,
    }

    #[link(name = "user32")]
    extern "system" {
        fn SendInput(count: u32, inputs: *const Input, size: i32) -> u32;
    }

    struct Batch {
        inputs: [Input; 8],
        button_bits: [u8; 8],
        len: usize,
    }

    impl Batch {
        fn push(&mut self, dx: i32, dy: i32, data: u32, flags: u32, button: u8) {
            self.inputs[self.len].mouse = MouseInput {
                dx,
                dy,
                data,
                flags,
                ..Default::default()
            };
            self.button_bits[self.len] = button;
            self.len += 1;
        }
    }

    fn build_batch(buttons: u8, state: MouseState) -> Batch {
        let mut batch = Batch {
            inputs: [Input::default(); 8],
            button_bits: [0; 8],
            len: 0,
        };
        if state.is_absolute {
            batch.push(
                state.abs_x.into(),
                state.abs_y.into(),
                0,
                MOVE | ABSOLUTE | VIRTUALDESK,
                0,
            );
        } else if state.dx != 0 || state.dy != 0 {
            batch.push(state.dx.into(), state.dy.into(), 0, MOVE, 0);
        }

        // Each X button and each wheel axis needs its own mouseData field.
        for (bit, down, up, data) in [
            (MouseState::LEFT, 0x0002, 0x0004, 0),
            (MouseState::RIGHT, 0x0008, 0x0010, 0),
            (MouseState::MIDDLE, 0x0020, 0x0040, 0),
            (MouseState::BACK, 0x0080, 0x0100, 1),
            (MouseState::FORWARD, 0x0080, 0x0100, 2),
        ] {
            if (state.buttons ^ buttons) & bit != 0 {
                let flags = if state.buttons & bit != 0 { down } else { up };
                batch.push(0, 0, data, flags, bit);
            }
        }
        for (value, flags) in [(state.wheel_y, WHEEL), (state.wheel_x, HWHEEL)] {
            if value != 0 {
                batch.push(0, 0, i32::from(value) as u32, flags, 0);
            }
        }
        batch
    }

    pub(super) fn send_mouse(buttons: u8, state: MouseState) -> u8 {
        let batch = build_batch(buttons, state);
        if batch.len == 0 {
            return buttons;
        }
        let sent = unsafe {
            SendInput(
                batch.len as u32,
                batch.inputs.as_ptr(),
                std::mem::size_of::<Input>() as i32,
            )
        };
        batch.button_bits[..sent as usize]
            .iter()
            .fold(buttons, |mask, bit| mask ^ bit)
    }

    #[cfg(test)]
    #[test]
    fn maps_motion_button_edges_and_signed_wheels() {
        let state = MouseState {
            is_absolute: true,
            abs_x: 65535,
            abs_y: 32000,
            buttons: MouseState::RIGHT | MouseState::BACK | MouseState::FORWARD,
            wheel_y: -120,
            wheel_x: 120,
            ..Default::default()
        };
        let batch = build_batch(MouseState::LEFT | MouseState::RIGHT, state);
        let events = &batch.inputs[..batch.len];
        assert_eq!(events[0].mouse.flags, MOVE | ABSOLUTE | VIRTUALDESK);
        assert_eq!((events[0].mouse.dx, events[0].mouse.dy), (65535, 32000));
        assert_eq!(events[1].mouse.flags, 0x0004);
        assert_eq!((events[2].mouse.data, events[3].mouse.data), (1, 2));
        assert_eq!(
            (events[4].mouse.flags, events[4].mouse.data as i32),
            (WHEEL, -120)
        );
        assert_eq!((events[5].mouse.flags, events[5].mouse.data), (HWHEEL, 120));
        assert_eq!(events.len(), 6);
        let relative = build_batch(
            state.buttons,
            MouseState {
                dx: -4,
                dy: 9,
                buttons: state.buttons,
                ..Default::default()
            },
        );
        assert_eq!(relative.len, 1);
        let mouse = relative.inputs[0].mouse;
        assert_eq!((mouse.dx, mouse.dy, mouse.flags), (-4, 9, MOVE));
    }
}

#[cfg(windows)]
use mouse_win32::send_mouse;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_xbox_guide_button_in_xusb_report() {
        let report = XusbGamepadReport::from(GamepadState {
            buttons_mask: 0x1_0400,
            ..GamepadState::default()
        });
        assert_eq!(report.w_buttons, 0x0400);
        #[cfg(windows)]
        assert_eq!(report.w_buttons, vigem_client::XButtons::GUIDE);
    }

    #[test]
    fn rejects_stale_mouse_sequences_and_accepts_wraparound() {
        let mut mouse = MouseBridge::default();
        let state = MouseState::default();
        mouse.apply(u32::MAX, state);
        mouse.apply(u32::MAX - 1, state);
        assert_eq!(mouse.last_seq, Some(u32::MAX));
        mouse.apply(0, state);
        assert_eq!(mouse.last_seq, Some(0));
        mouse.reset();
        assert_eq!(mouse.last_seq, None);
    }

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
