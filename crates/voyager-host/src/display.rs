use tracing::info;
#[cfg(windows)]
use tracing::warn;
use voyager_protocol::library::LaunchMode;

#[derive(Debug, Clone, Copy)]
pub struct DisplaySnapshot {
    pub monitor_count: i32,
    pub virtual_width: i32,
    pub virtual_height: i32,
}

/// Captures current display topology so the watchdog can restore it reliably after streaming.
#[cfg(windows)]
pub fn capture_display_snapshot() -> DisplaySnapshot {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, SM_CMONITORS, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
    };
    unsafe {
        DisplaySnapshot {
            monitor_count: GetSystemMetrics(SM_CMONITORS),
            virtual_width: GetSystemMetrics(SM_CXVIRTUALSCREEN),
            virtual_height: GetSystemMetrics(SM_CYVIRTUALSCREEN),
        }
    }
}

#[cfg(not(windows))]
pub fn capture_display_snapshot() -> DisplaySnapshot {
    DisplaySnapshot {
        monitor_count: 1,
        virtual_width: 1920,
        virtual_height: 1080,
    }
}

/// RAII Guard that ensures physical PC monitors are restored and woken up even on panic or Ctrl+C.
pub struct DisplayWatchdogGuard {
    original: DisplaySnapshot,
    mode: LaunchMode,
    active: bool,
}

impl DisplayWatchdogGuard {
    pub fn enter(mode: LaunchMode) -> Self {
        let original = capture_display_snapshot();
        info!(
            "DisplayWatchdog armed (mode={:?}, original_monitors={}, virtual={}x{})",
            mode, original.monitor_count, original.virtual_width, original.virtual_height
        );
        Self {
            original,
            mode,
            active: true,
        }
    }

    pub fn restore_now(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        restore_physical_displays(self.original, self.mode);
    }
}

impl Drop for DisplayWatchdogGuard {
    fn drop(&mut self) {
        self.restore_now();
    }
}

#[cfg(windows)]
pub fn restore_physical_displays(original: DisplaySnapshot, mode: LaunchMode) {
    use std::process::Command;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SendMessageTimeoutW, HWND_BROADCAST, SC_MONITORPOWER, SMTO_ABORTIFHUNG, WM_SYSCOMMAND,
    };

    let current = capture_display_snapshot();
    if original.monitor_count >= 2 && current.monitor_count < 2 {
        info!(
            "Restoring extended multi-monitor layout ({} -> {} monitors)",
            current.monitor_count, original.monitor_count
        );
        let _ = Command::new(r"C:\Windows\System32\DisplaySwitch.exe")
            .arg("/extend")
            .status();
    }

    if matches!(mode, LaunchMode::PrivateMonitorOff) || original.monitor_count >= 2 {
        unsafe {
            let mut result = 0usize;
            SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SYSCOMMAND,
                SC_MONITORPOWER as usize,
                -1,
                SMTO_ABORTIFHUNG,
                1000,
                &mut result,
            );
        }
    }
    info!("Physical displays restored and wake signal sent");
}

#[cfg(not(windows))]
pub fn restore_physical_displays(_original: DisplaySnapshot, _mode: LaunchMode) {
    info!("Display restore is a no-op on non-Windows hosts");
}

/// Relocates any visible top-level windows stranded off-screen onto the active primary viewport.
#[cfg(windows)]
pub fn rescue_offscreen_windows() -> usize {
    use std::ffi::c_void;
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
    use windows_sys::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetClassNameW, GetSystemMetrics, GetWindowLongW, GetWindowRect,
        GetWindowTextLengthW, IsIconic, IsWindowVisible, IsZoomed, SetWindowPos, ShowWindow,
        SystemParametersInfoW, GWL_EXSTYLE, SM_CXSCREEN, SM_CYSCREEN, SPI_GETWORKAREA,
        SWP_NOACTIVATE, SWP_NOZORDER, SWP_SHOWWINDOW, SW_MAXIMIZE, SW_RESTORE, WS_EX_TOOLWINDOW,
    };

    struct Context {
        work: RECT,
        scr_w: i32,
        scr_h: i32,
        moved: usize,
    }

    let mut work = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    let (scr_w, scr_h) = unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            (&mut work as *mut RECT).cast::<c_void>(),
            0,
        );
        (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN))
    };

    if work.right <= work.left {
        work.left = 0;
        work.top = 0;
        work.right = scr_w;
        work.bottom = scr_h;
    }

    let mut ctx = Context {
        work,
        scr_w,
        scr_h,
        moved: 0,
    };

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam as *mut Context);
        if IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 {
            return 1;
        }
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED as u32,
            (&mut cloaked as *mut u32).cast::<c_void>(),
            std::mem::size_of::<u32>() as u32,
        );
        if cloaked != 0 || GetWindowTextLengthW(hwnd) <= 0 {
            return 1;
        }

        let exstyle = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if (exstyle & WS_EX_TOOLWINDOW) != 0 {
            return 1;
        }

        let mut cls = [0u16; 64];
        let cls_len = GetClassNameW(hwnd, cls.as_mut_ptr(), cls.len() as i32);
        let cls_name = String::from_utf16_lossy(&cls[..cls_len.max(0) as usize]);
        if matches!(
            cls_name.as_str(),
            "Progman" | "WorkerW" | "Shell_TrayWnd" | "SecondaryTrayWnd"
        ) {
            return 1;
        }

        let mut rc = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        if GetWindowRect(hwnd, &mut rc) == 0 {
            return 1;
        }

        let win_w = rc.right - rc.left;
        let win_h = rc.bottom - rc.top;
        if win_w <= 60 || win_h <= 60 {
            return 1;
        }

        let work_w = (ctx.work.right - ctx.work.left).max(640);
        let work_h = (ctx.work.bottom - ctx.work.top).max(360);

        if IsZoomed(hwnd) != 0 {
            if rc.left < -32 || rc.top < -32 || rc.left >= ctx.scr_w || rc.top >= ctx.scr_h {
                ShowWindow(hwnd, SW_RESTORE);
                SetWindowPos(
                    hwnd,
                    std::ptr::null_mut(),
                    ctx.work.left + 16,
                    ctx.work.top + 16,
                    win_w.min(work_w - 32),
                    win_h.min(work_h - 32),
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                ShowWindow(hwnd, SW_MAXIMIZE);
                ctx.moved += 1;
            }
            return 1;
        }

        let off_screen = rc.left < ctx.work.left - 40
            || rc.top < ctx.work.top - 10
            || rc.left > ctx.work.right - 100
            || rc.top > ctx.work.bottom - 60
            || win_w > work_w + 30
            || win_h > work_h + 30;

        if off_screen {
            let new_w = win_w.min(work_w - 20);
            let new_h = win_h.min(work_h - 20);
            let new_x = ctx.work.left + ((work_w - new_w).max(0) / 2);
            let new_y = ctx.work.top + ((work_h - new_h).max(0) / 2);
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                new_x,
                new_y,
                new_w,
                new_h,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            ctx.moved += 1;
        }
        1
    }

    unsafe {
        if EnumWindows(Some(enum_proc), (&mut ctx as *mut Context) as LPARAM) == 0 {
            warn!("EnumWindows returned 0 while rescuing off-screen windows");
        }
    }
    ctx.moved
}

#[cfg(not(windows))]
pub fn rescue_offscreen_windows() -> usize {
    0
}

/// Checks whether a visible top-level window matching the game title or hint has appeared.
#[cfg(windows)]
pub fn is_game_window_ready(title_hint: &str) -> bool {
    use std::ffi::c_void;
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows_sys::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextLengthW, GetWindowTextW, IsWindowVisible,
    };

    struct Search {
        needle: String,
        found: bool,
    }

    let mut search = Search {
        needle: title_hint.to_ascii_lowercase(),
        found: false,
    };

    unsafe extern "system" fn cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let search = &mut *(lparam as *mut Search);
        if IsWindowVisible(hwnd) == 0 {
            return 1;
        }
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED as u32,
            (&mut cloaked as *mut u32).cast::<c_void>(),
            std::mem::size_of::<u32>() as u32,
        );
        if cloaked != 0 {
            return 1;
        }
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return 1;
        }
        let mut buf = vec![0u16; (len + 1) as usize];
        let copied = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        let text = String::from_utf16_lossy(&buf[..copied.max(0) as usize]).to_ascii_lowercase();
        if !search.needle.is_empty() && text.contains(&search.needle) {
            search.found = true;
            return 0;
        }
        1
    }

    unsafe {
        EnumWindows(Some(cb), (&mut search as *mut Search) as LPARAM);
    }
    search.found
}

#[cfg(not(windows))]
pub fn is_game_window_ready(_title_hint: &str) -> bool {
    true
}

#[derive(Default)]
pub struct PhoneDisplay {
    #[cfg(windows)]
    original: Option<windows_sys::Win32::Graphics::Gdi::DEVMODEW>,
}

impl PhoneDisplay {
    pub fn apply(&mut self, width: u16, height: u16) -> (u16, u16) {
        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::Graphics::Gdi::*;
            let mut current: DEVMODEW = std::mem::zeroed();
            current.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
            if EnumDisplaySettingsW(std::ptr::null(), ENUM_CURRENT_SETTINGS, &mut current) != 0 {
                let mut requested = current;
                requested.dmPelsWidth = width.into();
                requested.dmPelsHeight = height.into();
                requested.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT;
                if current.dmPelsWidth == u32::from(width)
                    && current.dmPelsHeight == u32::from(height)
                {
                    return (width, height);
                }
                if ChangeDisplaySettingsW(&requested, CDS_FULLSCREEN) == DISP_CHANGE_SUCCESSFUL {
                    self.original.get_or_insert(current);
                } else {
                    let scale = (f64::from(width) / f64::from(current.dmPelsWidth))
                        .min(f64::from(height) / f64::from(current.dmPelsHeight));
                    return (
                        ((f64::from(current.dmPelsWidth) * scale) as u16) & !1,
                        ((f64::from(current.dmPelsHeight) * scale) as u16) & !1,
                    );
                }
            }
        }
        (width, height)
    }
}

impl Drop for PhoneDisplay {
    fn drop(&mut self) {
        #[cfg(windows)]
        if let Some(original) = self.original.take() {
            unsafe {
                windows_sys::Win32::Graphics::Gdi::ChangeDisplaySettingsW(&original, 0);
            }
        }
    }
}
