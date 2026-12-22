//! Which window is in front: the game, one of ours, or something else. Only window titles and
//! classes are read; the game process itself is never opened.

/// What the foreground window is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Front {
    /// the game client (not its launcher)
    Game,
    /// a window of this app (the overlay or the main window)
    Ours,
    Other,
    /// no foreground window (during Alt+Tab, for instance)
    Unknown,
}

#[cfg(windows)]
pub fn front() -> Front {
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetForegroundWindow, GetWindowTextW, GetWindowThreadProcessId};

    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return Front::Unknown;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == GetCurrentProcessId() {
            return Front::Ours;
        }
        let mut buf = [0u16; 256];
        let n = GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32).max(0) as usize;
        let class = String::from_utf16_lossy(&buf[..n]);
        let n = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32).max(0) as usize;
        let title = String::from_utf16_lossy(&buf[..n]);
        if is_game(&class, &title) {
            Front::Game
        } else {
            Front::Other
        }
    }
}

#[cfg(not(windows))]
pub fn front() -> Front {
    Front::Unknown
}

/// The launcher (Electron, "Chrome_WidgetWin_1") has the same title as the game, so the game is
/// told apart by its window class: Adobe AIR's, or the Flash projector's when the launcher uses that.
pub fn is_game(class: &str, title: &str) -> bool {
    (class == "ApolloRuntimeContentWindow" && title.contains("Dungeon Blitz")) || class.starts_with("ShockwaveFlash")
}

/// Shows or hides the overlay without taking the keyboard focus from the game, on top of it.
///
/// Done here rather than with Tauri's show/hide: Tauri's show activates the window, and it
/// re-shows a window it thinks is visible whenever another window flag changes. The overlay is
/// made shown (without focus) and left that way as far as Tauri knows; only this hides it.
#[cfg(windows)]
pub fn set_shown(w: &tauri::WebviewWindow, show: bool) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, ShowWindow, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE, SW_SHOWNOACTIVATE,
    };
    let Ok(h) = w.hwnd() else { return };
    let hwnd = h.0 as _;
    unsafe {
        if show {
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            // back above the game, even if it went full screen since
            SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE);
        } else {
            ShowWindow(hwnd, SW_HIDE);
        }
    }
}

#[cfg(not(windows))]
pub fn set_shown(w: &tauri::WebviewWindow, show: bool) {
    let _ = if show { w.show() } else { w.hide() };
}

#[cfg(test)]
mod tests {
    use super::is_game;

    #[test]
    fn game_not_launcher() {
        assert!(is_game("ApolloRuntimeContentWindow", "Dungeon Blitz: R"));
        assert!(!is_game("Chrome_WidgetWin_1", "Dungeon Blitz: R"), "the launcher");
        assert!(!is_game("MozillaWindowClass", "Dungeon Blitz: R wiki - Mozilla Firefox"));
    }
}
