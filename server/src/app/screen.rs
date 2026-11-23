//! Lightweight Windows screen context for "Point & Ask" (`Ctrl+Shift+T`) and `screen_context` tool.
//! Reads foreground window, process name, cursor position, window under cursor, and visible child controls.
//! Controls, the element under the cursor, the focused element and the selected text come from UI Automation
//! (IUIAutomation), which sees inside Chromium/Electron, WPF, UWP and WinUI apps; Win32 child windows are the fallback.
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
    /// UI Automation control type ("Button", "Edit", "Hyperlink"...); empty for Win32 child windows.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub control_type: String,
}

/// One UI Automation element (under the cursor, or with keyboard focus).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UiaElementInfo {
    pub name: String,
    pub control_type: String,
    /// ValuePattern value (text of an edit box, URL of an address bar...). Never read for password fields.
    pub value: String,
    pub automation_id: String,
    pub class_name: String,
    pub rect: Option<Rect>,
    pub is_password: bool,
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
    /// UI Automation element under the cursor.
    pub cursor_element: Option<UiaElementInfo>,
    /// UI Automation element with keyboard focus in the target window.
    pub focused: Option<UiaElementInfo>,
    /// Text selected in the focused (or hovered) element, via TextPattern.
    pub selected_text: String,
    /// Where `controls` came from: "uia", "win32" or "" (nothing read).
    pub source: String,
}

/// Collapses whitespace and keeps at most `max` chars.
fn clip(s: &str, max: usize) -> String {
    let mut out = String::new();
    for (i, word) in s.split_whitespace().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        out.push_str(word);
        if out.chars().count() >= max {
            break;
        }
    }
    if out.chars().count() > max {
        out = out.chars().take(max).collect();
    }
    out
}

/// UIA control-type id (UIA_ButtonControlTypeId = 50000 ...) to a stable English name.
fn control_type_name(id: i32) -> &'static str {
    const NAMES: [&str; 41] = [
        "Button", "Calendar", "CheckBox", "ComboBox", "Edit", "Hyperlink", "Image", "ListItem", "List", "Menu",
        "MenuBar", "MenuItem", "ProgressBar", "RadioButton", "ScrollBar", "Slider", "Spinner", "StatusBar", "Tab",
        "TabItem", "Text", "ToolBar", "ToolTip", "Tree", "TreeItem", "Custom", "Group", "Thumb", "DataGrid",
        "DataItem", "Document", "SplitButton", "Window", "Pane", "Header", "HeaderItem", "Table", "TitleBar",
        "Separator", "SemanticZoom", "AppBar",
    ];
    usize::try_from(id - 50000).ok().and_then(|i| NAMES.get(i).copied()).unwrap_or("")
}

/// Control types not worth listing as visible controls (chrome, not content). Their children are still walked.
fn is_noise_control_type(ct: &str) -> bool {
    matches!(ct, "TitleBar" | "ScrollBar" | "Thumb" | "Separator" | "Pane" | "Window" | "Group" | "Custom" | "")
}

#[cfg(windows)]
mod uia {
    use super::{clip, control_type_name, is_noise_control_type, ControlInfo, Rect, UiaElementInfo};
    use std::collections::VecDeque;
    use std::time::{Duration, Instant};
    use windows::core::Interface;
    use windows::Win32::Foundation::{HWND, POINT, RECT};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
    };
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, CUIAutomation8, IUIAutomation, IUIAutomation2, IUIAutomationElement, IUIAutomationTextPattern,
        IUIAutomationValuePattern, UIA_TextPatternId, UIA_ValuePatternId,
    };

    /// Cross-process UIA calls to a hung app fail after this instead of the 20 s default.
    const CALL_TIMEOUT_MS: u32 = 600;
    /// Whole control walk budget, so Point & Ask stays snappy on huge trees (long web pages).
    const WALK_BUDGET: Duration = Duration::from_millis(700);
    const MAX_CONTROLS: usize = 80;
    const MAX_VISITED: usize = 800;
    const MAX_DEPTH: usize = 14;

    pub struct ComGuard(bool);
    impl ComGuard {
        pub fn init() -> Self {
            // S_OK / S_FALSE must be balanced by CoUninitialize; RPC_E_CHANGED_MODE (already STA) must not.
            let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            Self(hr.is_ok())
        }
    }
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    pub struct Uia {
        auto: IUIAutomation,
    }

    fn to_rect(r: RECT) -> Option<Rect> {
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        (w > 0 && h > 0).then_some(Rect { x: r.left, y: r.top, width: w, height: h })
    }

    impl Uia {
        pub fn new() -> Option<Self> {
            unsafe {
                let auto: IUIAutomation = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)
                    .or_else(|_| CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER))
                    .ok()?;
                if let Ok(a2) = auto.cast::<IUIAutomation2>() {
                    let _ = a2.SetConnectionTimeout(CALL_TIMEOUT_MS);
                    let _ = a2.SetTransactionTimeout(CALL_TIMEOUT_MS);
                }
                Some(Self { auto })
            }
        }

        pub fn element_at(&self, x: i32, y: i32) -> Option<IUIAutomationElement> {
            unsafe { self.auto.ElementFromPoint(POINT { x, y }).ok() }
        }

        pub fn focused(&self) -> Option<IUIAutomationElement> {
            unsafe { self.auto.GetFocusedElement().ok() }
        }

        pub fn info(el: &IUIAutomationElement) -> UiaElementInfo {
            unsafe {
                let is_password = el.CurrentIsPassword().map(|b| b.as_bool()).unwrap_or(false);
                UiaElementInfo {
                    name: el.CurrentName().map(|b| clip(&b.to_string(), 200)).unwrap_or_default(),
                    control_type: el.CurrentControlType().map(|c| control_type_name(c.0)).unwrap_or("").to_string(),
                    value: if is_password { String::new() } else { Self::value(el) },
                    automation_id: el.CurrentAutomationId().map(|b| clip(&b.to_string(), 120)).unwrap_or_default(),
                    class_name: el.CurrentClassName().map(|b| clip(&b.to_string(), 120)).unwrap_or_default(),
                    rect: el.CurrentBoundingRectangle().ok().and_then(to_rect),
                    is_password,
                }
            }
        }

        fn value(el: &IUIAutomationElement) -> String {
            unsafe {
                el.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                    .and_then(|p| p.CurrentValue())
                    .map(|b| clip(&b.to_string(), 500))
                    .unwrap_or_default()
            }
        }

        /// Selected text via TextPattern (editors, browsers, Word...). Empty if none or a password field.
        pub fn selected_text(el: &IUIAutomationElement) -> String {
            unsafe {
                if el.CurrentIsPassword().map(|b| b.as_bool()).unwrap_or(false) {
                    return String::new();
                }
                let Ok(tp) = el.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId) else {
                    return String::new();
                };
                let Ok(ranges) = tp.GetSelection() else { return String::new() };
                let n = ranges.Length().unwrap_or(0).clamp(0, 4);
                let mut parts = Vec::new();
                for i in 0..n {
                    if let Ok(t) = ranges.GetElement(i).and_then(|r| r.GetText(4000)) {
                        let t = t.to_string();
                        if !t.trim().is_empty() {
                            parts.push(t.trim().to_string());
                        }
                    }
                }
                let joined = parts.join("\n");
                if joined.chars().count() > 4000 { joined.chars().take(4000).collect() } else { joined }
            }
        }

        /// Breadth-first walk of the window's control view: visible, named, non-chrome elements, capped by count,
        /// depth and a time budget. Offscreen subtrees are skipped.
        pub fn controls(&self, hwnd: *mut core::ffi::c_void) -> Vec<ControlInfo> {
            let mut out = Vec::new();
            unsafe {
                let Ok(root) = self.auto.ElementFromHandle(HWND(hwnd)) else { return out };
                let Ok(walker) = self.auto.ControlViewWalker() else { return out };
                let started = Instant::now();
                let mut queue: VecDeque<(IUIAutomationElement, usize)> = VecDeque::new();
                queue.push_back((root, 0));
                let mut visited = 0usize;
                while let Some((parent, depth)) = queue.pop_front() {
                    if out.len() >= MAX_CONTROLS || visited >= MAX_VISITED || started.elapsed() > WALK_BUDGET {
                        break;
                    }
                    if depth >= MAX_DEPTH {
                        continue;
                    }
                    let mut child = walker.GetFirstChildElement(&parent).ok();
                    while let Some(el) = child {
                        visited += 1;
                        if out.len() >= MAX_CONTROLS || visited >= MAX_VISITED || started.elapsed() > WALK_BUDGET {
                            break;
                        }
                        let next = walker.GetNextSiblingElement(&el).ok();
                        if !el.CurrentIsOffscreen().map(|b| b.as_bool()).unwrap_or(false) {
                            let ct = el.CurrentControlType().map(|c| control_type_name(c.0)).unwrap_or("");
                            if !is_noise_control_type(ct) {
                                let name = el.CurrentName().map(|b| clip(&b.to_string(), 120)).unwrap_or_default();
                                if !name.is_empty() {
                                    if let Some(rect) = el.CurrentBoundingRectangle().ok().and_then(to_rect) {
                                        out.push(ControlInfo {
                                            class_name: el.CurrentClassName().map(|b| b.to_string()).unwrap_or_default(),
                                            text: name,
                                            rect,
                                            control_type: ct.to_string(),
                                        });
                                    }
                                }
                            }
                            queue.push_back((el, depth + 1));
                        }
                        child = next;
                    }
                }
            }
            out
        }
    }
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
                    control_type: String::new(),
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
                cursor_element: None,
                focused: None,
                selected_text: String::new(),
                source: String::new(),
            };
        }

        let window_rect = if !target_hwnd.is_null() { hwnd_rect(target_hwnd) } else { None };
        let cursor_root_title = if !cursor_hwnd.is_null() {
            let root = GetAncestor(cursor_hwnd, GA_ROOT);
            if !root.is_null() { hwnd_text(root) } else { String::new() }
        } else {
            String::new()
        };
        // The window under the cursor may belong to another app than the foreground one: apply the denylist to it too.
        let cursor_allowed = !cursor_hwnd.is_null() && !is_relie_overlay_title(&cursor_root_title) && {
            let root = GetAncestor(cursor_hwnd, GA_ROOT);
            !is_denylisted(&process_name_for(root), &cursor_root_title)
        };
        let mut cursor_text = if cursor_allowed { hwnd_text(cursor_hwnd) } else { String::new() };

        // UI Automation: element under the cursor, focused element, selection, and the control tree.
        let _com = uia::ComGuard::init();
        let automation = uia::Uia::new();
        let mut cursor_element = None;
        let mut focused = None;
        let mut selected_text = String::new();
        let mut controls = Vec::new();
        let mut source = String::new();
        if let Some(a) = automation.as_ref() {
            let hovered = if cursor_allowed { a.element_at(pt.x, pt.y) } else { None };
            if let Some(el) = hovered.as_ref() {
                let info = uia::Uia::info(el);
                // Win32 text of a Chromium/WPF host window is just its title; the UIA name is what's under the pointer.
                let label = if !info.name.is_empty() { &info.name } else { &info.value };
                if !label.is_empty() {
                    cursor_text = label.chars().take(200).collect();
                }
                cursor_element = Some(info);
            }
            // Keyboard focus lives in the foreground window by definition. Its UIA process id can't be compared to
            // the window's: Chromium/WebView2 content runs in a child process. When we skipped past Relie's overlay,
            // focus is in the overlay, so it's dropped.
            let focus_el = if !target_hwnd.is_null() && target_hwnd == fg { a.focused() } else { None };
            if let Some(el) = focus_el.as_ref() {
                focused = Some(uia::Uia::info(el));
                selected_text = uia::Uia::selected_text(el);
            }
            if selected_text.is_empty() {
                if let Some(el) = hovered.as_ref() {
                    selected_text = uia::Uia::selected_text(el);
                }
            }
            if !target_hwnd.is_null() {
                controls = a.controls(target_hwnd);
                if !controls.is_empty() {
                    source = "uia".into();
                }
            }
        }
        if controls.is_empty() && !target_hwnd.is_null() {
            EnumChildWindows(target_hwnd, Some(enum_child), (&mut controls as *mut Vec<ControlInfo>) as LPARAM);
            if !controls.is_empty() {
                source = "win32".into();
            }
        }
        // Drop COM objects before CoUninitialize (ComGuard drops last: declared first).
        drop(automation);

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
            cursor_element,
            focused,
            selected_text,
            source,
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
        cursor_element: None,
        focused: None,
        selected_text: String::new(),
        source: String::new(),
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

    #[test]
    fn clip_collapses_whitespace_and_truncates() {
        assert_eq!(clip("  hello 
	 world  ", 50), "hello world");
        assert_eq!(clip("abcdefghij", 4), "abcd");
        assert_eq!(clip("", 4), "");
    }

    #[test]
    fn control_type_names_map_uia_ids() {
        assert_eq!(control_type_name(50000), "Button");
        assert_eq!(control_type_name(50004), "Edit");
        assert_eq!(control_type_name(50030), "Document");
        assert_eq!(control_type_name(50040), "AppBar");
        assert_eq!(control_type_name(49999), "");
        assert_eq!(control_type_name(50041), "");
        assert!(is_noise_control_type("ScrollBar"));
        assert!(!is_noise_control_type("Hyperlink"));
    }

    /// Live smoke test against the real desktop: `cargo test -p <server> uia_live -- --ignored --nocapture`.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn uia_live_capture() {
        let t = std::time::Instant::now();
        let ctx = capture_context();
        println!("{}", serde_json::to_string_pretty(&ctx).unwrap());
        println!("took {:?}", t.elapsed());
    }
}
