use tracing::debug;
#[cfg(windows)]
use tracing::{info, warn};
use voyager_protocol::packet::{GamepadState, KeyboardEvent, MouseState};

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

    /// Connects and plugs in a virtual Xbox 360 controller ahead of time so non-Steam games
    /// that only enumerate XInput/DirectInput devices at startup detect it immediately.
    pub fn pre_connect(&mut self) {
        #[cfg(windows)]
        self.ensure_vigem_plugged();
    }

    /// Lazily connects and plugs in a virtual Xbox 360 controller on first input packet.
    #[cfg(windows)]
    fn ensure_vigem_plugged(&mut self) {
        if !self.vigem_enabled || self.vigem_target.is_some() {
            return;
        }
        if self.vigem_attempted {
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
                    Err(err) => {
                        warn!("ViGEmBus target.plugin() failed: {:?}", err);
                        self.vigem_attempted = false;
                    }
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
    const ABSOLUTE: u32 = 0x8000;
    const WHEEL: u32 = 0x0800;
    const HWHEEL: u32 = 0x1000;
    const SM_CXSCREEN: i32 = 0;
    const SM_CYSCREEN: i32 = 1;

    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }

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
        pub(super) fn SendInput(count: u32, inputs: *const core::ffi::c_void, size: i32) -> u32;
        fn GetCursorPos(lp_point: *mut Point) -> i32;
        fn SetCursorPos(x: i32, y: i32) -> i32;
        fn GetSystemMetrics(index: i32) -> i32;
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
            // Map 0..65534 strictly onto the primary captured monitor (no VIRTUALDESK) so
            // multi-monitor PCs never send phone taps onto the second monitor.
            batch.push(
                i32::from(state.abs_x.min(65534)),
                i32::from(state.abs_y.min(65534)),
                0,
                MOVE | ABSOLUTE,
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
                batch.inputs.as_ptr().cast(),
                std::mem::size_of::<Input>() as i32,
            )
        };
        if !state.is_absolute && (state.dx != 0 || state.dy != 0) {
            // Keep relative pointer movement confined inside the primary captured monitor.
            unsafe {
                let sw = GetSystemMetrics(SM_CXSCREEN);
                let sh = GetSystemMetrics(SM_CYSCREEN);
                let mut pt = Point { x: 0, y: 0 };
                if sw > 0 && sh > 0 && GetCursorPos(&mut pt) != 0 {
                    let cx = pt.x.clamp(0, sw - 1);
                    let cy = pt.y.clamp(0, sh - 1);
                    if cx != pt.x || cy != pt.y {
                        SetCursorPos(cx, cy);
                    }
                }
            }
        }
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
        assert_eq!(events[0].mouse.flags, MOVE | ABSOLUTE);
        assert_eq!((events[0].mouse.dx, events[0].mouse.dy), (65534, 32000));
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

#[derive(Default)]
pub struct KeyboardBridge {
    last_seq: Option<u32>,
}

impl KeyboardBridge {
    pub fn apply(&mut self, seq: u32, event: &KeyboardEvent) {
        if self.last_seq.is_some_and(|last| {
            let distance = seq.wrapping_sub(last);
            distance == 0 || distance >= (1 << 31)
        }) {
            return;
        }
        self.last_seq = Some(seq);
        send_keyboard(event);
    }

    pub fn reset(&mut self) {
        self.last_seq = None;
    }
}

#[cfg(not(windows))]
fn send_keyboard(_event: &KeyboardEvent) {}

#[cfg(not(windows))]
pub fn is_cursor_ibeam() -> bool {
    false
}

#[cfg(not(windows))]
#[allow(dead_code)]
pub fn query_cursor_screen_pos() -> Option<(i32, i32, bool)> {
    None
}

#[cfg(windows)]
mod keyboard_win32 {
    use voyager_protocol::packet::KeyboardEvent;

    const INPUT_KEYBOARD: u32 = 1;
    const KEYEVENTF_KEYUP: u32 = 0x0002;
    const KEYEVENTF_UNICODE: u32 = 0x0004;
    const CURSOR_SHOWING: u32 = 0x0000_0001;
    const IDC_IBEAM: usize = 32513;

    const VK_CONTROL: u16 = 0x11;
    const VK_SHIFT: u16 = 0x10;
    const VK_MENU: u16 = 0x12;

    #[derive(Clone, Copy, Default)]
    #[repr(C)]
    struct KeybdInput {
        w_vk: u16,
        w_scan: u16,
        dw_flags: u32,
        time: u32,
        dw_extra_info: usize,
    }

    #[derive(Clone, Copy)]
    #[repr(C)]
    union InputUnion {
        kbd: KeybdInput,
        #[allow(dead_code)]
        mouse: super::mouse_win32::MouseInput,
    }

    #[derive(Clone, Copy)]
    #[repr(C)]
    struct InputKbd {
        kind: u32,
        data: InputUnion,
    }

    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    struct CursorInfo {
        cb_size: u32,
        flags: u32,
        h_cursor: isize,
        pt_screen_pos: Point,
    }

    #[link(name = "user32")]
    extern "system" {
        fn GetCursorInfo(pci: *mut CursorInfo) -> i32;
        fn LoadCursorW(h_instance: isize, lp_cursor_name: usize) -> isize;
    }

    fn kbd_event(vk: u16, scan: u16, flags: u32) -> InputKbd {
        InputKbd {
            kind: INPUT_KEYBOARD,
            data: InputUnion {
                kbd: KeybdInput {
                    w_vk: vk,
                    w_scan: scan,
                    dw_flags: flags,
                    time: 0,
                    dw_extra_info: 0,
                },
            },
        }
    }

    pub(super) fn send_keyboard(event: &KeyboardEvent) {
        let mut inputs: Vec<InputKbd> = Vec::new();
        let mods = [
            (KeyboardEvent::MOD_CTRL, VK_CONTROL),
            (KeyboardEvent::MOD_SHIFT, VK_SHIFT),
            (KeyboardEvent::MOD_ALT, VK_MENU),
        ];

        if event.vk_code != 0 {
            for (bit, vk) in mods {
                if event.modifiers & bit != 0 {
                    inputs.push(kbd_event(vk, 0, 0));
                }
            }
            inputs.push(kbd_event(event.vk_code, 0, 0));
            inputs.push(kbd_event(event.vk_code, 0, KEYEVENTF_KEYUP));
            for (bit, vk) in mods.into_iter().rev() {
                if event.modifiers & bit != 0 {
                    inputs.push(kbd_event(vk, 0, KEYEVENTF_KEYUP));
                }
            }
        }

        for unit in event.text.encode_utf16() {
            if unit == b'\n' as u16 || unit == b'\r' as u16 {
                inputs.push(kbd_event(0x0D, 0, 0));
                inputs.push(kbd_event(0x0D, 0, KEYEVENTF_KEYUP));
            } else {
                inputs.push(kbd_event(0, unit, KEYEVENTF_UNICODE));
                inputs.push(kbd_event(0, unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
            }
        }

        if !inputs.is_empty() {
            // Confirm InputKbd size matches mouse_win32::Input (Win32 INPUT struct size).
            let stride = std::mem::size_of::<super::mouse_win32::Input>() as i32;
            debug_assert_eq!(std::mem::size_of::<InputKbd>() as i32, stride);
            unsafe {
                super::mouse_win32::SendInput(inputs.len() as u32, inputs.as_ptr().cast(), stride);
            }
        }
    }

    pub fn query_cursor_screen_pos() -> Option<(i32, i32, bool)> {
        unsafe {
            let ibeam = LoadCursorW(0, IDC_IBEAM);
            let mut info = CursorInfo {
                cb_size: std::mem::size_of::<CursorInfo>() as u32,
                flags: 0,
                h_cursor: 0,
                pt_screen_pos: Point { x: 0, y: 0 },
            };
            if GetCursorInfo(&mut info) == 0 || (info.flags & CURSOR_SHOWING) == 0 {
                return None;
            }
            Some((
                info.pt_screen_pos.x,
                info.pt_screen_pos.y,
                ibeam != 0 && info.h_cursor == ibeam,
            ))
        }
    }

    pub fn is_cursor_ibeam() -> bool {
        query_cursor_screen_pos().is_some_and(|(_, _, is_ibeam)| is_ibeam)
    }
}

#[cfg(windows)]
use keyboard_win32::send_keyboard;
#[cfg(windows)]
pub use keyboard_win32::{is_cursor_ibeam, query_cursor_screen_pos};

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
