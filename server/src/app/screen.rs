//! Lightweight Windows screen context for "Point & Ask" (`Ctrl+Shift+T`) and `screen_context` tool.
//! Reads foreground window, process name, cursor position, window under cursor, and visible child controls.
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlInfo {
    pub class_name: String,
    pub text: String,
    pub rect: Rect,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenContext {
    pub window_title: String,
    pub process_name: String,
    pub window_rect: Option<Rect>,
    pub cursor_x: i32,
    pub cursor_y: i32,
    pub cursor_text: String,
    pub controls: Vec<ControlInfo>,
    pub redacted: bool,
    pub reason: Option<String>,
}

const DENY_PROCESSES: &[&str] = &[
    "1password",
    "bitwarden",
    "keepass",
    "keepassxc",
    "lastpass",
    "dashlane",
    "protonpass",
];

const DENY_TITLE_SUBSTRS: &[&str] = &[
    "inprivate",
    "incognito",
    "private browsing",
    "navegación privada",
    "navegacion privada",
    "1password",
    "bitwarden",
    "keepass",
];

fn is_relie_overlay_title(title: &str) -> bool {
    matches!(title, "Relie Island" | "Relie Overlay")
}

pub fn is_denylisted(process_name: &str, title: &str) -> bool {
    let proc_low = process_name.to_ascii_lowercase();
    if DENY_PROCESSES.iter().any(|p| proc_low.contains(p)) {
        return true;
    }
    let title_low = title.to_ascii_lowercase();
    DENY_TITLE_SUBSTRS.iter().any(|t| title_low.contains(t))
}

#[cfg(windows)]
pub fn capture_context() -> ScreenContext {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, POINT, RECT};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumChildWindows, GetAncestor, GetClassNameW, GetCursorPos, GetForegroundWindow, GetWindow, GetWindowRect,
        GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible, WindowFromPoint, GA_ROOT, GW_HWNDNEXT,
    };

    unsafe fn hwnd_text(hwnd: HWND) -> String {
        let mut buf = [0u16; 512];
        let len = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        if len <= 0 {
            return String::new();
        }
        OsString::from_wide(&buf[..len as usize]).to_string_lossy().trim().to_string()
    }

    unsafe fn hwnd_class(hwnd: HWND) -> String {
        let mut buf = [0u16; 128];
        let len = GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        if len <= 0 {
            return String::new();
        }
        OsString::from_wide(&buf[..len as usize]).to_string_lossy().trim().to_string()
    }

    unsafe fn hwnd_rect(hwnd: HWND) -> Option<Rect> {
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        if GetWindowRect(hwnd, &mut r) == 0 {
            return None;
        }
        Some(Rect {
            x: r.left,
            y: r.top,
            width: (r.right - r.left).max(0),
            height: (r.bottom - r.top).max(0),
        })
    }

    unsafe fn process_name_for(hwnd: HWND) -> String {
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == 0 {
            return String::new();
        }
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return String::new();
        };
        let mut buf = [0u16; 512];
        let mut size = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, windows::core::PWSTR(buf.as_mut_ptr()), &mut size).is_ok();
        let _ = CloseHandle(handle);
        if !ok || size == 0 {
            return String::new();
        }
        let full = OsString::from_wide(&buf[..size as usize]).to_string_lossy().to_string();
        std::path::Path::new(&full)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string()
    }

    unsafe extern "system" fn enum_child(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let out = &mut *(lparam as *mut Vec<ControlInfo>);
        if out.len() >= 80 {
            return 0;
        }
        if IsWindowVisible(hwnd) == 0 {
            return 1;
        }
        let text = hwnd_text(hwnd);
        if text.is_empty() {
            return 1;
        }
        if let Some(rect) = hwnd_rect(hwnd) {
            if rect.width > 0 && rect.height > 0 {
                out.push(ControlInfo {
                    class_name: hwnd_class(hwnd),
                    text: text.chars().take(120).collect(),
                    rect,
                });
            }
        }
        1
    }

    unsafe {
        let mut pt = POINT { x: 0, y: 0 };
        let _ = GetCursorPos(&mut pt);
        let fg = GetForegroundWindow();
        let cursor_hwnd = WindowFromPoint(pt);

        let mut target_hwnd = if !fg.is_null() {
            fg
        } else if !cursor_hwnd.is_null() {
            GetAncestor(cursor_hwnd, GA_ROOT)
        } else {
            std::ptr::null_mut()
        };

        // If the foreground window is Relie's own overlay/island (e.g. user clicked the face),
        // walk the Z-order to the first visible non-overlay application window behind it.
        if !target_hwnd.is_null() && is_relie_overlay_title(&hwnd_text(target_hwnd)) {
            let mut cur = GetWindow(target_hwnd, GW_HWNDNEXT);
            let mut found = std::ptr::null_mut();
            while !cur.is_null() {
                if IsWindowVisible(cur) != 0 {
                    let t = hwnd_text(cur);
                    if !t.is_empty() && !is_relie_overlay_title(&t) {
                        found = cur;
                        break;
                    }
                }
                cur = GetWindow(cur, GW_HWNDNEXT);
            }
            target_hwnd = found;
        }

        let window_title = if !target_hwnd.is_null() { hwnd_text(target_hwnd) } else { String::new() };
        let process_name = if !target_hwnd.is_null() { process_name_for(target_hwnd) } else { String::new() };

        if is_denylisted(&process_name, &window_title) {
            return ScreenContext {
                window_title: "[redacted]".into(),
                process_name,
                window_rect: None,
                cursor_x: pt.x,
                cursor_y: pt.y,
                cursor_text: String::new(),
                controls: Vec::new(),
                redacted: true,
                reason: Some("Foreground window is in the privacy denylist".into()),
            };
        }

        let window_rect = if !target_hwnd.is_null() { hwnd_rect(target_hwnd) } else { None };
        let cursor_root_title = if !cursor_hwnd.is_null() {
            let root = GetAncestor(cursor_hwnd, GA_ROOT);
            if !root.is_null() { hwnd_text(root) } else { String::new() }
        } else {
            String::new()
        };
        let cursor_text = if !cursor_hwnd.is_null() && !is_relie_overlay_title(&cursor_root_title) {
            hwnd_text(cursor_hwnd)
        } else {
            String::new()
        };
        let mut controls = Vec::new();
        if !target_hwnd.is_null() {
            EnumChildWindows(target_hwnd, Some(enum_child), (&mut controls as *mut Vec<ControlInfo>) as LPARAM);
        }

        ScreenContext {
            window_title,
            process_name,
            window_rect,
            cursor_x: pt.x,
            cursor_y: pt.y,
            cursor_text,
            controls,
            redacted: false,
            reason: None,
        }
    }
}

#[cfg(not(windows))]
pub fn capture_context() -> ScreenContext {
    ScreenContext {
        window_title: String::new(),
        process_name: String::new(),
        window_rect: None,
        cursor_x: 0,
        cursor_y: 0,
        cursor_text: String::new(),
        controls: Vec::new(),
        redacted: false,
        reason: Some("Screen context is only supported on Windows".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn denylist_blocks_password_managers_and_private_windows() {
        assert!(is_denylisted("1Password.exe", "Vault"));
        assert!(is_denylisted("Bitwarden.exe", "Bitwarden"));
        assert!(is_denylisted("chrome.exe", "New Incognito Tab - Google Chrome"));
        assert!(is_denylisted("msedge.exe", "InPrivate - Microsoft Edge"));
        assert!(!is_denylisted("Code.exe", "talking.rs - relie - Visual Studio Code"));
    }
}
