use crate::state::HostRuntimeState;
use std::sync::Arc;

#[cfg(windows)]
use std::sync::atomic::{AtomicIsize, Ordering};

/// Opens the local Web Dashboard in the user's default browser on Windows.
#[cfg(windows)]
pub fn open_dashboard_url(url: &str) {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let op: Vec<u16> = "open\0".encode_utf16().collect();
    let target: Vec<u16> = url.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            op.as_ptr(),
            target.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        );
    }
}

#[cfg(not(windows))]
pub fn open_dashboard_url(_url: &str) {}

pub struct TrayHandle {
    #[cfg(windows)]
    hwnd: Arc<AtomicIsize>,
}

impl TrayHandle {
    #[cfg(windows)]
    pub fn spawn(dashboard_url: String, state: Arc<HostRuntimeState>) -> Self {
        let hwnd_slot = Arc::new(AtomicIsize::new(0));
        let hwnd_bg = Arc::clone(&hwnd_slot);
        std::thread::spawn(move || {
            run_windows_tray_loop(dashboard_url, state, hwnd_bg);
        });
        Self { hwnd: hwnd_slot }
    }

    #[cfg(not(windows))]
    pub fn spawn(_dashboard_url: String, _state: Arc<HostRuntimeState>) -> Self {
        Self {}
    }
}

impl Drop for TrayHandle {
    fn drop(&mut self) {
        #[cfg(windows)]
        {
            use windows_sys::Win32::Foundation::HWND;
            use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};

            let raw = self.hwnd.swap(0, Ordering::SeqCst);
            if raw != 0 {
                unsafe {
                    PostMessageW(raw as HWND, WM_CLOSE, 0, 0);
                }
            }
        }
    }
}

#[cfg(windows)]
fn run_windows_tray_loop(
    dashboard_url: String,
    state: Arc<HostRuntimeState>,
    hwnd_slot: Arc<AtomicIsize>,
) {
    use crate::display;
    use std::sync::OnceLock;
    use tracing::warn;
    use voyager_protocol::library::LaunchMode;
    use windows_sys::Win32::Foundation::{GetLastError, HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Shell::{
        Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
        DispatchMessageW, GetCursorPos, GetMessageW, LoadIconW, PostQuitMessage, RegisterClassW,
        SetForegroundWindow, TrackPopupMenu, TranslateMessage, IDI_APPLICATION, MF_SEPARATOR,
        MF_STRING, MSG, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD, WM_APP, WM_CLOSE,
        WM_DESTROY, WM_LBUTTONDBLCLK, WM_RBUTTONUP, WNDCLASSW, WS_OVERLAPPED,
    };

    const WM_TRAY_CALLBACK: u32 = WM_APP + 42;
    const CMD_OPEN_DASHBOARD: u32 = 1001;
    const CMD_RESTORE_DISPLAYS: u32 = 1002;
    const CMD_QUIT: u32 = 1003;

    struct TrayContext {
        url: String,
        state: Arc<HostRuntimeState>,
    }

    static TRAY_CTX: OnceLock<TrayContext> = OnceLock::new();
    let _ = TRAY_CTX.set(TrayContext {
        url: dashboard_url,
        state,
    });

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_TRAY_CALLBACK => {
                let ev = (lparam as u32) & 0xFFFF;
                if ev == WM_LBUTTONDBLCLK {
                    if let Some(ctx) = TRAY_CTX.get() {
                        open_dashboard_url(&ctx.url);
                    }
                    return 0;
                }
                if ev == WM_RBUTTONUP {
                    let hmenu = CreatePopupMenu();
                    if !hmenu.is_null() {
                        let open_lbl = wide("Open Voyager GC Dashboard");
                        let restore_lbl = wide("Restore Physical Monitors");
                        let quit_lbl = wide("Quit Voyager GC Host");
                        AppendMenuW(
                            hmenu,
                            MF_STRING,
                            CMD_OPEN_DASHBOARD as usize,
                            open_lbl.as_ptr(),
                        );
                        AppendMenuW(
                            hmenu,
                            MF_STRING,
                            CMD_RESTORE_DISPLAYS as usize,
                            restore_lbl.as_ptr(),
                        );
                        AppendMenuW(hmenu, MF_SEPARATOR, 0, std::ptr::null());
                        AppendMenuW(hmenu, MF_STRING, CMD_QUIT as usize, quit_lbl.as_ptr());

                        let mut pt = POINT { x: 0, y: 0 };
                        GetCursorPos(&mut pt);
                        SetForegroundWindow(hwnd);
                        let cmd = TrackPopupMenu(
                            hmenu,
                            TPM_RETURNCMD | TPM_LEFTALIGN | TPM_BOTTOMALIGN,
                            pt.x,
                            pt.y,
                            0,
                            hwnd,
                            std::ptr::null(),
                        ) as u32;
                        DestroyMenu(hmenu);

                        if let Some(ctx) = TRAY_CTX.get() {
                            match cmd {
                                CMD_OPEN_DASHBOARD => open_dashboard_url(&ctx.url),
                                CMD_RESTORE_DISPLAYS => {
                                    let snap = display::capture_display_snapshot();
                                    display::restore_physical_displays(
                                        display::DisplaySnapshot {
                                            monitor_count: snap.monitor_count.max(2),
                                            ..snap
                                        },
                                        LaunchMode::PrivateMonitorOff,
                                    );
                                    let _ = display::rescue_offscreen_windows();
                                }
                                CMD_QUIT => {
                                    ctx.state.request_shutdown();
                                    DestroyWindow(hwnd);
                                }
                                _ => {}
                            }
                        }
                    }
                    return 0;
                }
            }
            WM_CLOSE => {
                DestroyWindow(hwnd);
                return 0;
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                return 0;
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
        );
        let hinstance = GetModuleHandleW(std::ptr::null());
        #[allow(clippy::manual_dangling_ptr)]
        let embedded_icon = LoadIconW(hinstance, 1usize as *const u16);
        let hicon = if !embedded_icon.is_null() {
            embedded_icon
        } else {
            LoadIconW(std::ptr::null_mut(), IDI_APPLICATION)
        };
        let class_name = wide("VoyagerGcTrayWindowClass");
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: hicon,
            hCursor: std::ptr::null_mut(),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class_name.as_ptr(),
        };
        RegisterClassW(&wc);

        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            wide("Voyager GC Tray").as_ptr(),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinstance,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            warn!("Failed to create Windows tray message window");
            return;
        }
        hwnd_slot.store(hwnd as isize, Ordering::SeqCst);

        let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = 1;
        nid.uFlags = NIF_MESSAGE | NIF_TIP | if !hicon.is_null() { NIF_ICON } else { 0 };
        nid.uCallbackMessage = WM_TRAY_CALLBACK;
        nid.hIcon = hicon;

        let tip: Vec<u16> = "Voyager GC Host (Double-click for Dashboard)"
            .encode_utf16()
            .collect();
        let copy_len = tip.len().min(nid.szTip.len() - 1);
        nid.szTip[..copy_len].copy_from_slice(&tip[..copy_len]);

        if Shell_NotifyIconW(NIM_ADD, &nid) == 0 {
            let err = GetLastError();
            tracing::debug!(
                "Windows System Tray icon unavailable (Shell_NotifyIconW error={:#x}, hicon={:?})",
                err,
                hicon
            );
        } else {
            tracing::info!("Windows System Tray icon active");
        }

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
        hwnd_slot.store(0, Ordering::SeqCst);
    }
}
