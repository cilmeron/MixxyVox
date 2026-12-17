//! Native Windows System Tray (Notification Area) icon & Windows Startup (`HKCU\...\Run`) helper.
//!
//! Zero external dependencies beyond `windows` 0.58:
//! - Adds/removes `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\MixxyVoxBanana` (no UAC needed).
//! - Hosts a dedicated hidden Win32 window for `Shell_NotifyIconW` so left-click / double-click
//!   restores the hidden window directly via `ShowWindow` + `SetForegroundWindow` (even while
//!   `eframe` is paused in hidden state!), and right-click shows Open / Restart Audio / Quit.

use crate::model::EngineCommand;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};

pub const MAIN_WINDOW_TITLE: &str =
    "MixxyVox Banana 5.1 — Studio WASAPI Mixer & Real-Time AC-3 TOSLINK";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    ShowWindow,
    RestartAudio,
    QuitApp,
}

/// Formats the exact `HKCU\...\Run` command line for auto-start.
pub fn format_autostart_command(exe_path: &str, start_in_tray: bool) -> String {
    if start_in_tray {
        format!("\"{exe_path}\" --tray")
    } else {
        format!("\"{exe_path}\"")
    }
}

/// Reads whether `MixxyVoxBanana` is currently registered in `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
pub fn is_autostart_enabled() -> bool {
    #[cfg(windows)]
    unsafe {
        use windows::core::HSTRING;
        use windows::Win32::Foundation::ERROR_SUCCESS;
        use windows::Win32::System::Registry::{
            RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
        };

        let subkey = HSTRING::from("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
        let val_name = HSTRING::from("MixxyVoxBanana");
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, &subkey, 0, KEY_READ, &mut hkey) != ERROR_SUCCESS {
            return false;
        }
        let mut size = 0u32;
        let exists =
            RegQueryValueExW(hkey, &val_name, None, None, None, Some(&mut size)) == ERROR_SUCCESS
                && size > 2;
        let _ = RegCloseKey(hkey);
        exists
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Enables or disables Windows boot auto-start under the current user's Run key (no admin required).
pub fn set_autostart_enabled(enabled: bool, start_in_tray: bool) -> Result<(), String> {
    #[cfg(windows)]
    unsafe {
        use windows::core::HSTRING;
        use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
        use windows::Win32::System::Registry::{
            RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
            KEY_SET_VALUE, REG_SZ,
        };

        let subkey = HSTRING::from("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
        let val_name = HSTRING::from("MixxyVoxBanana");
        let mut hkey = HKEY::default();
        let open_err = RegOpenKeyExW(HKEY_CURRENT_USER, &subkey, 0, KEY_SET_VALUE, &mut hkey);
        if open_err != ERROR_SUCCESS {
            return Err(format!("Failed to open HKCU Run registry key ({open_err:?})"));
        }

        let res = if enabled {
            let exe = std::env::current_exe()
                .map_err(|e| format!("Could not resolve current exe path: {e}"))?;
            let cmd = format_autostart_command(&exe.to_string_lossy(), start_in_tray);
            let wide: Vec<u16> = cmd.encode_utf16().chain(std::iter::once(0)).collect();
            let bytes = std::slice::from_raw_parts(
                wide.as_ptr() as *const u8,
                wide.len() * std::mem::size_of::<u16>(),
            );
            let err = RegSetValueExW(hkey, &val_name, 0, REG_SZ, Some(bytes));
            if err != ERROR_SUCCESS {
                Err(format!("Failed to write startup registry value ({err:?})"))
            } else {
                Ok(())
            }
        } else {
            let err = RegDeleteValueW(hkey, &val_name);
            if err == ERROR_SUCCESS || err == ERROR_FILE_NOT_FOUND {
                Ok(())
            } else {
                Err(format!("Failed to remove startup registry value ({err:?})"))
            }
        };

        let _ = RegCloseKey(hkey);
        res
    }
    #[cfg(not(windows))]
    {
        let _ = (enabled, start_in_tray);
        Err("Windows startup registration is only supported on Windows".to_string())
    }
}

/// Finds the native Win32 HWND of our main eframe window by exact window title.
pub fn find_main_window_hwnd() -> isize {
    #[cfg(windows)]
    unsafe {
        use windows::core::{HSTRING, PCWSTR};
        use windows::Win32::UI::WindowsAndMessaging::FindWindowW;
        let title = HSTRING::from(MAIN_WINDOW_TITLE);
        FindWindowW(PCWSTR::null(), PCWSTR(title.as_ptr()))
            .map(|h| h.0 as isize)
            .unwrap_or(0)
    }
    #[cfg(not(windows))]
    {
        0
    }
}

/// Shows or hides the main Win32 window directly so it can always be restored from the tray.
pub fn set_native_window_visible(hwnd_raw: isize, visible: bool) {
    #[cfg(windows)]
    if hwnd_raw != 0 {
        unsafe {
            use windows::Win32::Foundation::HWND;
            use windows::Win32::UI::WindowsAndMessaging::{
                SetForegroundWindow, ShowWindow, SW_HIDE, SW_RESTORE, SW_SHOW,
            };
            let hwnd = HWND(hwnd_raw as *mut _);
            if visible {
                let _ = ShowWindow(hwnd, SW_SHOW);
                let _ = ShowWindow(hwnd, SW_RESTORE);
                let _ = SetForegroundWindow(hwnd);
            } else {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (hwnd_raw, visible);
    }
}

pub struct SystemTrayHandle {
    pub action_rx: crossbeam_channel::Receiver<TrayAction>,
    pub main_hwnd: Arc<AtomicIsize>,
    pub force_quit: Arc<AtomicBool>,
    tray_hwnd: Arc<AtomicIsize>,
    join: Option<JoinHandle<()>>,
}

impl SystemTrayHandle {
    pub fn start(
        egui_ctx: egui::Context,
        engine_cmd_tx: crossbeam_channel::Sender<EngineCommand>,
    ) -> Self {
        let (action_tx, action_rx) = crossbeam_channel::unbounded();
        let main_hwnd = Arc::new(AtomicIsize::new(find_main_window_hwnd()));
        let force_quit = Arc::new(AtomicBool::new(false));
        let tray_hwnd = Arc::new(AtomicIsize::new(0));

        let main_c = Arc::clone(&main_hwnd);
        let fq_c = Arc::clone(&force_quit);
        let tray_c = Arc::clone(&tray_hwnd);

        let join = thread::Builder::new()
            .name("mixxyvox-system-tray".into())
            .spawn(move || {
                #[cfg(windows)]
                win_tray::run_tray_loop(egui_ctx, action_tx, engine_cmd_tx, main_c, fq_c, tray_c);
                #[cfg(not(windows))]
                {
                    let _ = (egui_ctx, action_tx, engine_cmd_tx, main_c, fq_c, tray_c);
                }
            })
            .ok();

        Self {
            action_rx,
            main_hwnd,
            force_quit,
            tray_hwnd,
            join,
        }
    }

    /// Updates the stored main window HWND once eframe's window is created.
    pub fn refresh_main_hwnd(&self) {
        if self.main_hwnd.load(Ordering::Relaxed) == 0 {
            let h = find_main_window_hwnd();
            if h != 0 {
                self.main_hwnd.store(h, Ordering::Relaxed);
            }
        }
    }

    /// Updates the tray icon hover tooltip (e.g. shows live AC-3 status or DEVICE DROPPED alert).
    pub fn set_tooltip(&self, text: &str) {
        #[cfg(windows)]
        {
            let h = self.tray_hwnd.load(Ordering::Relaxed);
            if h != 0 {
                win_tray::update_tooltip(h, text);
            }
        }
        #[cfg(not(windows))]
        {
            let _ = text;
        }
    }
}

impl Drop for SystemTrayHandle {
    fn drop(&mut self) {
        #[cfg(windows)]
        {
            let h = self.tray_hwnd.load(Ordering::Relaxed);
            if h != 0 {
                unsafe {
                    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
                    use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};
                    let _ = PostMessageW(HWND(h as *mut _), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
        }
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

#[cfg(windows)]
mod win_tray {
    use super::{find_main_window_hwnd, set_native_window_visible, TrayAction};
    use crate::model::EngineCommand;
    use crossbeam_channel::Sender;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
    use std::sync::Arc;
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        CreateBitmap, CreateDIBSection, DeleteObject, GetDC, ReleaseDC, BITMAPINFO,
        BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Shell::{
        Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
        NOTIFYICONDATAW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
        DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW,
        GetWindowLongPtrW, PostMessageW, PostQuitMessage, RegisterClassW, RegisterWindowMessageW,
        SetForegroundWindow, SetWindowLongPtrW, TrackPopupMenu, TranslateMessage, CW_USEDEFAULT,
        GWLP_USERDATA, HICON, ICONINFO, MF_SEPARATOR, MF_STRING, MSG, TPM_BOTTOMALIGN,
        TPM_LEFTALIGN, TPM_RIGHTBUTTON, WINDOW_EX_STYLE, WM_APP, WM_CLOSE, WM_COMMAND, WM_DESTROY,
        WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_RBUTTONUP, WNDCLASSW, WS_OVERLAPPEDWINDOW,
    };

    const TRAY_UID: u32 = 1;
    const WM_TRAYICON: u32 = WM_APP + 42;
    const IDM_OPEN: usize = 1001;
    const IDM_RESTART: usize = 1002;
    const IDM_QUIT: usize = 1003;

    struct TrayState {
        egui_ctx: egui::Context,
        action_tx: Sender<TrayAction>,
        engine_cmd_tx: Sender<EngineCommand>,
        main_hwnd: Arc<AtomicIsize>,
        force_quit: Arc<AtomicBool>,
        hicon: HICON,
        taskbar_created_msg: u32,
    }

    pub fn update_tooltip(tray_hwnd_raw: isize, text: &str) {
        unsafe {
            let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
            nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = HWND(tray_hwnd_raw as *mut _);
            nid.uID = TRAY_UID;
            nid.uFlags = NIF_TIP;
            write_wide_tip(&mut nid.szTip, text);
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    fn write_wide_tip(dst: &mut [u16; 128], text: &str) {
        dst.fill(0);
        for (i, ch) in text.encode_utf16().take(127).enumerate() {
            dst[i] = ch;
        }
    }

    /// Creates a crisp 32x32 Win32 HICON matching MixxyVox Banana's 3-bar dark studio badge.
    unsafe fn create_studio_hicon() -> Option<HICON> {
        let size = 32i32;
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = size;
        bmi.bmiHeader.biHeight = -size; // top-down
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB.0;

        let hdc = GetDC(HWND::default());
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let hbm_color = CreateDIBSection(hdc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        let _ = ReleaseDC(HWND::default(), hdc);
        if bits.is_null() {
            let _ = DeleteObject(hbm_color);
            return None;
        }

        let px = std::slice::from_raw_parts_mut(bits as *mut u8, (size * size * 4) as usize);
        let bars = [
            (7i32, 22i32, [34u8, 211, 238]),   // Cyan
            (14i32, 26i32, [167u8, 139, 250]), // Violet
            (21i32, 20i32, [52u8, 211, 153]),  // Emerald
        ];
        for y in 0..size {
            for x in 0..size {
                let idx = ((y * size + x) * 4) as usize;
                let border = x < 2 || x >= size - 2 || y < 2 || y >= size - 2;
                let mut rgb = if border {
                    [34u8, 211, 238]
                } else {
                    [14u8, 19, 29]
                };
                for &(bx, bh, col) in &bars {
                    if x >= bx && x < bx + 4 && y >= size - 4 - bh && y < size - 4 {
                        rgb = col;
                    }
                }
                // Win32 32bpp DIB expects BGRA
                px[idx] = rgb[2];
                px[idx + 1] = rgb[1];
                px[idx + 2] = rgb[0];
                px[idx + 3] = 255;
            }
        }

        let mask_bytes = vec![0u8; ((size * size) / 8) as usize];
        let hbm_mask = CreateBitmap(size, size, 1, 1, Some(mask_bytes.as_ptr() as *const _));

        let info = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: hbm_mask,
            hbmColor: hbm_color,
        };
        let icon = CreateIconIndirect(&info).ok();
        let _ = DeleteObject(hbm_color);
        let _ = DeleteObject(hbm_mask);
        icon
    }

    unsafe fn add_tray_icon(hwnd: HWND, hicon: HICON) {
        let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = TRAY_UID;
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = WM_TRAYICON;
        nid.hIcon = hicon;
        write_wide_tip(&mut nid.szTip, "MixxyVox Banana 5.1 — Running");
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);
    }

    unsafe fn remove_tray_icon(hwnd: HWND) {
        let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = TRAY_UID;
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    }

    unsafe fn restore_main_window(state: &TrayState) {
        let mut h = state.main_hwnd.load(Ordering::Relaxed);
        if h == 0 {
            h = find_main_window_hwnd();
            if h != 0 {
                state.main_hwnd.store(h, Ordering::Relaxed);
            }
        }
        set_native_window_visible(h, true);
        state
            .egui_ctx
            .send_viewport_cmd(egui::ViewportCommand::Visible(true));
        state
            .egui_ctx
            .send_viewport_cmd(egui::ViewportCommand::Focus);
        state.egui_ctx.request_repaint();
        let _ = state.action_tx.send(TrayAction::ShowWindow);
    }

    unsafe fn quit_main_window(state: &TrayState) {
        state.force_quit.store(true, Ordering::SeqCst);
        let _ = state.action_tx.send(TrayAction::QuitApp);
        let mut h = state.main_hwnd.load(Ordering::Relaxed);
        if h == 0 {
            h = find_main_window_hwnd();
        }
        // Wake the window so eframe processes the close command cleanly even if hidden
        state
            .egui_ctx
            .send_viewport_cmd(egui::ViewportCommand::Close);
        state.egui_ctx.request_repaint();
        if h != 0 {
            let _ = PostMessageW(HWND(h as *mut _), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut TrayState;
        if !ptr.is_null() {
            let state = &*ptr;
            if msg == state.taskbar_created_msg && state.taskbar_created_msg != 0 {
                add_tray_icon(hwnd, state.hicon);
                return LRESULT(0);
            }
            if msg == WM_TRAYICON {
                let mouse_msg = (lparam.0 & 0xFFFF) as u32;
                if mouse_msg == WM_LBUTTONUP || mouse_msg == WM_LBUTTONDBLCLK {
                    restore_main_window(state);
                    return LRESULT(0);
                } else if mouse_msg == WM_RBUTTONUP {
                    if let Ok(hmenu) = CreatePopupMenu() {
                        let open_txt = HSTRING::from("Open MixxyVox Banana 5.1");
                        let rest_txt = HSTRING::from("Restart Audio Engine");
                        let quit_txt = HSTRING::from("Quit MixxyVox");
                        let _ = AppendMenuW(hmenu, MF_STRING, IDM_OPEN, PCWSTR(open_txt.as_ptr()));
                        let _ =
                            AppendMenuW(hmenu, MF_STRING, IDM_RESTART, PCWSTR(rest_txt.as_ptr()));
                        let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());
                        let _ = AppendMenuW(hmenu, MF_STRING, IDM_QUIT, PCWSTR(quit_txt.as_ptr()));

                        let mut pt = POINT::default();
                        let _ = GetCursorPos(&mut pt);
                        let _ = SetForegroundWindow(hwnd);
                        let _ = TrackPopupMenu(
                            hmenu,
                            TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON,
                            pt.x,
                            pt.y,
                            0,
                            hwnd,
                            None,
                        );
                        let _ = DestroyMenu(hmenu);
                    }
                    return LRESULT(0);
                }
            } else if msg == WM_COMMAND {
                let cmd_id = wparam.0 & 0xFFFF;
                match cmd_id {
                    IDM_OPEN => restore_main_window(state),
                    IDM_RESTART => {
                        let _ = state.engine_cmd_tx.send(EngineCommand::RestartEngine);
                        let _ = state.action_tx.send(TrayAction::RestartAudio);
                        state.egui_ctx.request_repaint();
                    }
                    IDM_QUIT => quit_main_window(state),
                    _ => {}
                }
                return LRESULT(0);
            }
        }

        if msg == WM_CLOSE {
            let _ = DestroyWindow(hwnd);
            return LRESULT(0);
        }
        if msg == WM_DESTROY {
            remove_tray_icon(hwnd);
            PostQuitMessage(0);
            return LRESULT(0);
        }

        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    pub fn run_tray_loop(
        egui_ctx: egui::Context,
        action_tx: Sender<TrayAction>,
        engine_cmd_tx: Sender<EngineCommand>,
        main_hwnd: Arc<AtomicIsize>,
        force_quit: Arc<AtomicBool>,
        tray_hwnd_out: Arc<AtomicIsize>,
    ) {
        unsafe {
            let Ok(hinst) = GetModuleHandleW(None) else {
                return;
            };
            let class_name = HSTRING::from("MixxyVoxBananaTrayClass");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(wnd_proc),
                hInstance: hinst.into(),
                lpszClassName: PCWSTR(class_name.as_ptr()),
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let Ok(hwnd) = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                PCWSTR(class_name.as_ptr()),
                PCWSTR(class_name.as_ptr()),
                WS_OVERLAPPEDWINDOW,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                0,
                0,
                None,
                None,
                hinst,
                None,
            ) else {
                return;
            };

            let hicon = create_studio_hicon().unwrap_or_default();
            let tc_name = HSTRING::from("TaskbarCreated");
            let taskbar_created_msg = RegisterWindowMessageW(PCWSTR(tc_name.as_ptr()));

            let state = Box::new(TrayState {
                egui_ctx,
                action_tx,
                engine_cmd_tx,
                main_hwnd,
                force_quit,
                hicon,
                taskbar_created_msg,
            });
            let state_ptr = Box::into_raw(state);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
            tray_hwnd_out.store(hwnd.0 as isize, Ordering::SeqCst);

            add_tray_icon(hwnd, hicon);

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            tray_hwnd_out.store(0, Ordering::SeqCst);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            let boxed = Box::from_raw(state_ptr);
            if !boxed.hicon.is_invalid() {
                let _ = DestroyIcon(boxed.hicon);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::format_autostart_command;

    #[test]
    fn test_autostart_command_formatting() {
        assert_eq!(
            format_autostart_command(r"C:\Apps\mixxyvox-banana.exe", false),
            "\"C:\\Apps\\mixxyvox-banana.exe\""
        );
        assert_eq!(
            format_autostart_command(r"C:\Apps\mixxyvox-banana.exe", true),
            "\"C:\\Apps\\mixxyvox-banana.exe\" --tray"
        );
    }
}
