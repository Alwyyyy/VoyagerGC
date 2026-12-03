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
pub fn restore_physical_displays(original: DisplaySnapshot, _mode: LaunchMode) {
    use std::process::Command;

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
    info!("Physical displays checked and restored");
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

/// Finds a game's main top-level window (by PID, install directory, executable hint, or title),
/// un-minimizes it, brings it to the foreground with active input focus, and enforces Borderless
/// Fullscreen if the window is still windowed so the stream fills the screen cleanly.
#[cfg(windows)]
pub fn focus_and_fullscreen_game_window(
    title_hint: &str,
    exe_hint: &str,
    pid: Option<u32>,
    game_dir: Option<&str>,
) -> bool {
    use std::ffi::c_void;
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
    use windows_sys::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, EnumWindows, GetClassNameW, GetForegroundWindow, GetSystemMetrics,
        GetWindowLongW, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
        GetWindowThreadProcessId, IsIconic, IsWindowVisible, SetForegroundWindow, SetWindowLongW,
        SetWindowPos, ShowWindow, GWL_EXSTYLE, GWL_STYLE, HWND_TOP, SM_CXSCREEN, SM_CYSCREEN,
        SWP_FRAMECHANGED, SWP_SHOWWINDOW, SW_RESTORE, SW_SHOW, WS_CAPTION, WS_EX_CLIENTEDGE,
        WS_EX_DLGMODALFRAME, WS_EX_STATICEDGE, WS_EX_TOOLWINDOW, WS_EX_WINDOWEDGE, WS_MAXIMIZEBOX,
        WS_MINIMIZEBOX, WS_SYSMENU, WS_THICKFRAME,
    };

    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;

    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(desired_access: u32, inherit: i32, process_id: u32) -> isize;
        fn QueryFullProcessImageNameW(
            h_process: isize,
            flags: u32,
            exe_name: *mut u16,
            size: *mut u32,
        ) -> i32;
        fn CloseHandle(handle: isize) -> i32;
        fn GetCurrentThreadId() -> u32;
    }

    #[link(name = "user32")]
    extern "system" {
        fn AttachThreadInput(id_attach: u32, id_attach_to: u32, attach: i32) -> i32;
        fn SetActiveWindow(hwnd: HWND) -> HWND;
    }

    fn process_image_path(proc_id: u32) -> Option<String> {
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, proc_id);
            if h == 0 {
                return None;
            }
            let mut buf = [0u16; 512];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len);
            CloseHandle(h);
            if ok != 0 && len > 0 {
                Some(String::from_utf16_lossy(&buf[..len as usize]))
            } else {
                None
            }
        }
    }

    struct Search {
        title_needle: String,
        exe_needle: String,
        pid: Option<u32>,
        dir_prefix: Option<String>,
        best: Option<(u8, HWND)>,
    }

    let dir_prefix = game_dir.and_then(|d| {
        let trimmed = d.trim().trim_end_matches(['\\', '/']);
        (!trimmed.is_empty()).then(|| format!("{}\\", trimmed.to_ascii_lowercase()))
    });
    let exe_needle = std::path::Path::new(exe_hint)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(exe_hint)
        .trim()
        .to_ascii_lowercase();

    let mut search = Search {
        title_needle: title_hint.trim().to_ascii_lowercase(),
        exe_needle,
        pid,
        dir_prefix,
        best: None,
    };

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let s = &mut *(lparam as *mut Search);
        let iconic = IsIconic(hwnd) != 0;
        if IsWindowVisible(hwnd) == 0 && !iconic {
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
        let exstyle = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if (exstyle & WS_EX_TOOLWINDOW) != 0 {
            return 1;
        }
        let mut cls = [0u16; 64];
        let cls_len = GetClassNameW(hwnd, cls.as_mut_ptr(), cls.len() as i32);
        let cls_name = String::from_utf16_lossy(&cls[..cls_len.max(0) as usize]);
        if matches!(
            cls_name.as_str(),
            "Progman" | "WorkerW" | "Shell_TrayWnd" | "SecondaryTrayWnd" | "ConsoleWindowClass"
        ) {
            return 1;
        }

        let mut win_pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut win_pid);
        if win_pid == std::process::id() {
            return 1;
        }

        let title_len = GetWindowTextLengthW(hwnd);
        let title_lower = if title_len > 0 {
            let mut buf = vec![0u16; (title_len + 1) as usize];
            let copied = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
            String::from_utf16_lossy(&buf[..copied.max(0) as usize]).to_ascii_lowercase()
        } else {
            String::new()
        };
        if title_lower.contains("voyager gc") {
            return 1;
        }

        let mut score: u8 = 0;
        if s.pid.is_some_and(|p| p == win_pid) {
            score = score.max(4);
        }
        if let Some(img) = process_image_path(win_pid) {
            let img_lower = img.to_ascii_lowercase();
            if s.dir_prefix
                .as_ref()
                .is_some_and(|dir| img_lower.starts_with(dir))
            {
                score = score.max(3);
            }
            if !s.exe_needle.is_empty()
                && std::path::Path::new(&img_lower)
                    .file_stem()
                    .and_then(|st| st.to_str())
                    .is_some_and(|st| st == s.exe_needle)
            {
                score = score.max(3);
            }
        }
        if !title_lower.is_empty()
            && ((!s.title_needle.is_empty() && title_lower.contains(&s.title_needle))
                || (!s.exe_needle.is_empty() && title_lower.contains(&s.exe_needle)))
        {
            score = score.max(2);
        }

        if score == 0 {
            return 1;
        }

        // Skip tiny splash/helper windows unless minimized.
        if !iconic {
            let mut rc = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            if GetWindowRect(hwnd, &mut rc) != 0
                && ((rc.right - rc.left) < 200 || (rc.bottom - rc.top) < 140)
            {
                return 1;
            }
        }

        if s.best.is_none_or(|(best_score, _)| score > best_score) {
            s.best = Some((score, hwnd));
        }
        1
    }

    unsafe {
        EnumWindows(Some(enum_proc), (&mut search as *mut Search) as LPARAM);
        let Some((_, hwnd)) = search.best else {
            return false;
        };

        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        } else {
            ShowWindow(hwnd, SW_SHOW);
        }

        let fg = GetForegroundWindow();
        let cur_tid = GetCurrentThreadId();
        let fg_tid = if !fg.is_null() {
            GetWindowThreadProcessId(fg, std::ptr::null_mut())
        } else {
            0
        };
        let target_tid = GetWindowThreadProcessId(hwnd, std::ptr::null_mut());
        if fg_tid != 0 && fg_tid != cur_tid {
            AttachThreadInput(cur_tid, fg_tid, 1);
        }
        if target_tid != 0 && target_tid != cur_tid {
            AttachThreadInput(cur_tid, target_tid, 1);
        }

        let scr_w = GetSystemMetrics(SM_CXSCREEN).max(640);
        let scr_h = GetSystemMetrics(SM_CYSCREEN).max(360);
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        let has_chrome = (style & (WS_CAPTION | WS_THICKFRAME)) != 0;
        let needs_fullscreen = if GetWindowRect(hwnd, &mut rc) != 0 {
            (rc.right - rc.left) < scr_w - 8 || (rc.bottom - rc.top) < scr_h - 8 || has_chrome
        } else {
            has_chrome
        };

        if needs_fullscreen {
            let clean_style = style
                & !(WS_CAPTION | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_SYSMENU);
            SetWindowLongW(hwnd, GWL_STYLE, clean_style as i32);
            let exstyle = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            let clean_ex = exstyle
                & !(WS_EX_DLGMODALFRAME | WS_EX_CLIENTEDGE | WS_EX_STATICEDGE | WS_EX_WINDOWEDGE);
            SetWindowLongW(hwnd, GWL_EXSTYLE, clean_ex as i32);
            SetWindowPos(
                hwnd,
                HWND_TOP,
                0,
                0,
                scr_w,
                scr_h,
                SWP_FRAMECHANGED | SWP_SHOWWINDOW,
            );
        }

        BringWindowToTop(hwnd);
        SetForegroundWindow(hwnd);
        SetActiveWindow(hwnd);

        if target_tid != 0 && target_tid != cur_tid {
            AttachThreadInput(cur_tid, target_tid, 0);
        }
        if fg_tid != 0 && fg_tid != cur_tid {
            AttachThreadInput(cur_tid, fg_tid, 0);
        }

        info!(
            "Focused game window for '{}' (fullscreen_enforced={}, screen={}x{})",
            title_hint, needs_fullscreen, scr_w, scr_h
        );
        true
    }
}

#[cfg(not(windows))]
pub fn focus_and_fullscreen_game_window(
    _title_hint: &str,
    _exe_hint: &str,
    _pid: Option<u32>,
    _game_dir: Option<&str>,
) -> bool {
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
