//! Native pet right-click context menu for `apps/meapet-desktop` (Phase 3A).
//!
//! Launches a lightweight popup menu anchored at the right-click screen position on a
//! dedicated helper thread so the pet window's winit event loop never blocks.

/// Actions selectable from the desktop pet right-click context menu.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ContextMenuAction {
    OpenPanel,
    PatHead,
    ToggleVoiceInput,
    WatchScreenNow,
    SetSizeFactor(f32),
    ToggleStandby,
    CheckUpdates,
    CancelTurn,
    Quit,
}

/// Current state flags shown in the context menu labels.
#[derive(Clone, Copy, Debug, Default)]
pub struct ContextMenuState {
    pub standby_click_through: bool,
    pub voice_listening: bool,
    pub watcher_enabled: bool,
    pub size_factor: f32,
}

/// Opens the pet right-click context menu at `(screen_x, screen_y)` without blocking the caller.
pub fn show_pet_context_menu<F>(
    screen_x: i32,
    screen_y: i32,
    state: ContextMenuState,
    on_action: F,
) where
    F: Fn(ContextMenuAction) + Send + 'static,
{
    #[cfg(target_os = "windows")]
    {
        win32_menu::spawn_menu(screen_x, screen_y, state, on_action);
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (screen_x, screen_y, state);
        // On Linux without GTK, right-click opens the Tauri interactive panel directly.
        on_action(ContextMenuAction::OpenPanel);
    }
}

#[cfg(target_os = "windows")]
mod win32_menu {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;

    use windows_sys::Win32::Foundation::{HINSTANCE, HWND};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
        RegisterClassW, SetForegroundWindow, TrackPopupMenuEx, MF_CHECKED, MF_POPUP, MF_SEPARATOR,
        MF_STRING, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD, WNDCLASSW, WS_OVERLAPPED,
    };

    use super::{ContextMenuAction, ContextMenuState};

    static MENU_OPEN: AtomicBool = AtomicBool::new(false);

    const CMD_OPEN_PANEL: usize = 2001;
    const CMD_PAT_HEAD: usize = 2002;
    const CMD_TOGGLE_VOICE: usize = 2003;
    const CMD_WATCH_NOW: usize = 2004;
    const CMD_SIZE_75: usize = 2010;
    const CMD_SIZE_100: usize = 2011;
    const CMD_SIZE_125: usize = 2012;
    const CMD_SIZE_150: usize = 2013;
    const CMD_TOGGLE_STANDBY: usize = 2020;
    const CMD_CHECK_UPDATES: usize = 2021;
    const CMD_CANCEL_TURN: usize = 2022;
    const CMD_QUIT: usize = 2099;

    fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(Some(0)).collect()
    }

    pub fn spawn_menu<F>(x: i32, y: i32, state: ContextMenuState, on_action: F)
    where
        F: Fn(ContextMenuAction) + Send + 'static,
    {
        if MENU_OPEN
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let _ = thread::Builder::new()
            .name("meapet-context-menu".to_string())
            .spawn(move || {
                let picked = show_blocking(x, y, state);
                MENU_OPEN.store(false, Ordering::Release);
                if let Some(action) = picked {
                    on_action(action);
                }
            });
    }

    fn show_blocking(x: i32, y: i32, state: ContextMenuState) -> Option<ContextMenuAction> {
        unsafe {
            let hinst: HINSTANCE = GetModuleHandleW(ptr::null());
            let cls = to_wide("MeaPetContextMenuHost");
            let wc = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(DefWindowProcW),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinst,
                hIcon: ptr::null_mut(),
                hCursor: ptr::null_mut(),
                hbrBackground: ptr::null_mut(),
                lpszMenuName: ptr::null(),
                lpszClassName: cls.as_ptr(),
            };
            RegisterClassW(&wc);

            let hwnd: HWND = CreateWindowExW(
                0,
                cls.as_ptr(),
                to_wide("MeaPetMenu").as_ptr(),
                WS_OVERLAPPED,
                0,
                0,
                0,
                0,
                ptr::null_mut(),
                ptr::null_mut(),
                hinst,
                ptr::null(),
            );
            if hwnd.is_null() {
                return None;
            }

            let menu = CreatePopupMenu();
            if menu.is_null() {
                DestroyWindow(hwnd);
                return None;
            }

            AppendMenuW(menu, MF_STRING, CMD_OPEN_PANEL, to_wide("打开交互与配置面板").as_ptr());
            AppendMenuW(menu, MF_STRING, CMD_PAT_HEAD, to_wide("摸摸头互动").as_ptr());
            let voice_label = if state.voice_listening {
                "停止语音收音"
            } else {
                "开始语音输入"
            };
            AppendMenuW(menu, MF_STRING, CMD_TOGGLE_VOICE, to_wide(voice_label).as_ptr());
            AppendMenuW(menu, MF_STRING, CMD_WATCH_NOW, to_wide("立即看屏观察（需单次确认）").as_ptr());
            AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());

            // Window size preset submenu (`display.size_factor`)
            let size_menu = CreatePopupMenu();
            if !size_menu.is_null() {
                let presets = [
                    (CMD_SIZE_75, 0.75f32, "75% 紧凑"),
                    (CMD_SIZE_100, 1.00f32, "100% 标准"),
                    (CMD_SIZE_125, 1.25f32, "125% 偏大"),
                    (CMD_SIZE_150, 1.50f32, "150% 大号"),
                ];
                for (id, sf, label) in presets {
                    let flags = if (state.size_factor - sf).abs() < 0.03 {
                        MF_STRING | MF_CHECKED
                    } else {
                        MF_STRING
                    };
                    AppendMenuW(size_menu, flags, id, to_wide(label).as_ptr());
                }
                AppendMenuW(
                    menu,
                    MF_POPUP,
                    size_menu as usize,
                    to_wide("窗口大小比例").as_ptr(),
                );
            }

            let standby_flags = if state.standby_click_through {
                MF_STRING | MF_CHECKED
            } else {
                MF_STRING
            };
            AppendMenuW(
                menu,
                standby_flags,
                CMD_TOGGLE_STANDBY,
                to_wide("待机点击穿透").as_ptr(),
            );
            AppendMenuW(menu, MF_STRING, CMD_CANCEL_TURN, to_wide("取消当前回复").as_ptr());
            AppendMenuW(menu, MF_STRING, CMD_CHECK_UPDATES, to_wide("检查更新").as_ptr());
            AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());
            AppendMenuW(menu, MF_STRING, CMD_QUIT, to_wide("退出 MeaPet").as_ptr());

            SetForegroundWindow(hwnd);
            let cmd = TrackPopupMenuEx(
                menu,
                TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RETURNCMD,
                x,
                y,
                hwnd,
                ptr::null(),
            ) as usize;

            DestroyMenu(menu);
            DestroyWindow(hwnd);

            match cmd {
                CMD_OPEN_PANEL => Some(ContextMenuAction::OpenPanel),
                CMD_PAT_HEAD => Some(ContextMenuAction::PatHead),
                CMD_TOGGLE_VOICE => Some(ContextMenuAction::ToggleVoiceInput),
                CMD_WATCH_NOW => Some(ContextMenuAction::WatchScreenNow),
                CMD_SIZE_75 => Some(ContextMenuAction::SetSizeFactor(0.75)),
                CMD_SIZE_100 => Some(ContextMenuAction::SetSizeFactor(1.0)),
                CMD_SIZE_125 => Some(ContextMenuAction::SetSizeFactor(1.25)),
                CMD_SIZE_150 => Some(ContextMenuAction::SetSizeFactor(1.5)),
                CMD_TOGGLE_STANDBY => Some(ContextMenuAction::ToggleStandby),
                CMD_CHECK_UPDATES => Some(ContextMenuAction::CheckUpdates),
                CMD_CANCEL_TURN => Some(ContextMenuAction::CancelTurn),
                CMD_QUIT => Some(ContextMenuAction::Quit),
                _ => None,
            }
        }
    }
}
