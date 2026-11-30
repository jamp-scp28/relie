//! Win32 side of the island window: overlay styles (`WS_EX_TOPMOST`, tool window, no-activate),
//! `WDA_EXCLUDEFROMCAPTURE`, show/hide, and the bottom-right anchored resize that the WebView2 island did
//! in `desktop/src/main.rs::resize_island_anchored`.
//!
//! The geometry is pure (`anchored_rect`, `initial_rect`, `clamp_logical`) so it is unit-tested on any OS;
//! the HWND calls are Windows-only and compile to no-ops elsewhere.

/// Collapsed pill: just the robot face (logical pixels, same as the WebView2 island).
pub const COLLAPSED_W: f32 = 84.0;
pub const COLLAPSED_H: f32 = 80.0;
/// Width when a card (approval, guide, Point & Ask) is open.
pub const EXPANDED_W: f32 = 280.0;
/// Bounds the old `on_document_title_changed` handler clamped to.
pub const MIN_W: f32 = 72.0;
pub const MAX_W: f32 = 360.0;
pub const MIN_H: f32 = 72.0;
pub const MAX_H: f32 = 520.0;
/// Gap kept from the work-area edges on first placement.
pub const EDGE_MARGIN: i32 = 12;
/// Omnibar width and vertical bounds (logical pixels).
pub const OMNIBAR_W: f32 = 680.0;
pub const OMNIBAR_MIN_H: f32 = 84.0;
pub const OMNIBAR_MAX_H: f32 = 680.0;
/// Gap from the top of the work area for centered-top overlays (e.g. Omnibar).
pub const OMNIBAR_TOP_MARGIN: f32 = 48.0;

/// A rectangle in physical (device) pixels, `right`/`bottom` exclusive like Win32 `RECT`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub const fn new(left: i32, top: i32, width: i32, height: i32) -> Self {
        Self { left, top, right: left + width, bottom: top + height }
    }
    pub const fn width(&self) -> i32 {
        self.right - self.left
    }
    pub const fn height(&self) -> i32 {
        self.bottom - self.top
    }
}

/// Clamps a requested logical size to the island's allowed range.
pub fn clamp_logical(width: f32, height: f32) -> (f32, f32) {
    (width.clamp(MIN_W, MAX_W), height.clamp(MIN_H, MAX_H))
}

/// Logical -> physical pixels at `scale` (1.0 = 96 DPI), never below 1px.
pub fn to_physical(logical: f32, scale: f32) -> i32 {
    (logical * scale).round().max(1.0) as i32
}

/// New window rect after resizing to `new_w` x `new_h` physical pixels while keeping the bottom-right
/// corner where it was (so the face doesn't jump and a collapsed pill leaves no invisible click-blocking
/// area), then clamped inside `work_area` when known.
pub fn anchored_rect(old: Rect, new_w: i32, new_h: i32, work_area: Option<Rect>) -> Rect {
    let new_w = new_w.max(1);
    let new_h = new_h.max(1);
    let mut x = old.right - new_w;
    let mut y = old.bottom - new_h;
    if let Some(wa) = work_area {
        let max_x = (wa.right - new_w).max(wa.left);
        let max_y = (wa.bottom - new_h).max(wa.top);
        x = x.clamp(wa.left, max_x);
        y = y.clamp(wa.top, max_y);
    }
    Rect::new(x, y, new_w, new_h)
}

/// First placement: bottom-right corner of the work area (taskbar excluded), `margin` px from the
/// top/left edges at most, mirroring the WebView2 island's initial position.
pub fn initial_rect(work_area: Rect, w: i32, h: i32, margin: i32) -> Rect {
    let x = (work_area.right - w).max(work_area.left + margin);
    let y = (work_area.bottom - h).max(work_area.top + margin);
    Rect::new(x, y, w, h)
}

/// Clamps a requested logical size to the omnibar's allowed range.
pub fn clamp_omnibar_logical(width: f32, height: f32) -> (f32, f32) {
    (width.clamp(MIN_W, OMNIBAR_W), height.clamp(OMNIBAR_MIN_H, OMNIBAR_MAX_H))
}

/// Centered horizontally at `top_margin` physical pixels below the top of `work_area`.
pub fn centered_top_rect(work_area: Rect, w: i32, h: i32, top_margin: i32) -> Rect {
    let w = w.max(1);
    let h = h.max(1);
    let x = work_area.left + ((work_area.width() - w) / 2).max(0);
    let max_y = (work_area.bottom - h).max(work_area.top);
    let y = (work_area.top + top_margin).clamp(work_area.top, max_y);
    Rect::new(x, y, w, h)
}

/// Converts a raw Windows `CF_DIB` / `CF_DIBV5` buffer into PNG bytes by prepending a 14-byte
/// `BITMAPFILEHEADER` and decoding with `image`.
pub fn dib_to_png(dib: &[u8]) -> Option<Vec<u8>> {
    if dib.len() < 16 {
        return None;
    }
    let bi_size = u32::from_le_bytes(dib[0..4].try_into().ok()?) as usize;
    if bi_size < 12 || bi_size > dib.len() {
        return None;
    }
    let color_bytes = if bi_size >= 40 {
        let bit_count = u16::from_le_bytes(dib[14..16].try_into().ok()?);
        let compression = u32::from_le_bytes(dib[16..20].try_into().ok()?);
        let clr_used = u32::from_le_bytes(dib[32..36].try_into().ok()?) as usize;
        if bi_size == 40 && compression == 3 {
            12
        } else if bi_size == 40 && compression == 6 {
            16
        } else if clr_used > 0 {
            clr_used.saturating_mul(4)
        } else if bit_count <= 8 {
            (1usize << bit_count) * 4
        } else {
            0
        }
    } else {
        0
    };
    let offset = 14usize.checked_add(bi_size)?.checked_add(color_bytes)?;
    let total = 14usize.checked_add(dib.len())?;
    let mut bmp = Vec::with_capacity(total);
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&(total as u32).to_le_bytes());
    bmp.extend_from_slice(&0u32.to_le_bytes());
    bmp.extend_from_slice(&(offset as u32).to_le_bytes());
    bmp.extend_from_slice(dib);

    let img = image::load_from_memory_with_format(&bmp, image::ImageFormat::Bmp).ok()?;
    let mut png = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .ok()?;
    Some(png)
}

/// Maps a local image file extension to `(ext, mime)` if supported by `/api/attachments` or BMP.
pub fn image_meta_for_path(path: &std::path::Path) -> Option<(&'static str, &'static str)> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "png" => Some(("png", "image/png")),
        "jpg" | "jpeg" => Some(("jpg", "image/jpeg")),
        "gif" => Some(("gif", "image/gif")),
        "webp" => Some(("webp", "image/webp")),
        "bmp" => Some(("bmp", "image/bmp")),
        _ => None,
    }
}

/// Opt-in escape hatch (`RELIE_ALLOW_CAPTURE=1`) so overlay windows (Island, Omnibar) can be
/// included in screen captures (e.g. for documentation screenshots). Excluded by default.
pub(crate) fn parse_allow_capture(val: Option<&str>) -> bool {
    matches!(val.map(|s| s.trim().to_ascii_lowercase()).as_deref(), Some("1" | "true" | "yes"))
}

pub(crate) fn allow_screen_capture() -> bool {
    parse_allow_capture(std::env::var("RELIE_ALLOW_CAPTURE").ok().as_deref())
}

#[cfg(windows)]
pub use imp::*;
#[cfg(not(windows))]
pub use stub::*;

#[cfg(windows)]
mod imp {
    use super::{
        anchored_rect, centered_top_rect, clamp_logical, clamp_omnibar_logical, initial_rect, to_physical, Rect,
        EDGE_MARGIN,
    };
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
    };
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetClientRect, GetWindowLongPtrW, GetWindowRect, IsIconic, IsWindowVisible, SetForegroundWindow,
        SetWindowDisplayAffinity, SetWindowLongPtrW, SetWindowPos, ShowWindow, GWL_EXSTYLE, GWL_STYLE,
        HWND_NOTOPMOST, HWND_TOPMOST, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
        SWP_SHOWWINDOW, SW_HIDE, SW_RESTORE, SW_SHOW, WDA_EXCLUDEFROMCAPTURE, WS_CAPTION, WS_EX_APPWINDOW,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU,
        WS_THICKFRAME,
    };

    /// The island's native window handle. Plain integer so it is `Send` and can be stored in GPUI views.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Hwnd(isize);

    impl Hwnd {
        fn raw(self) -> HWND {
            HWND(self.0 as *mut core::ffi::c_void)
        }
        /// From the value in `IslandEvent::Ready { hwnd }`.
        pub fn from_isize(raw: isize) -> Self {
            Self(raw)
        }
        pub fn as_isize(self) -> isize {
            self.0
        }
    }

    /// Native handle of a GPUI window (Win32 backend).
    pub fn hwnd_of(window: &impl HasWindowHandle) -> Option<Hwnd> {
        match window.window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(h) => Some(Hwnd(h.hwnd.get())),
            _ => None,
        }
    }

    /// Display scale of the window (1.0 = 96 DPI).
    pub fn scale_factor(hwnd: Hwnd) -> f32 {
        let dpi = unsafe { GetDpiForWindow(hwnd.raw()) };
        if dpi == 0 {
            1.0
        } else {
            dpi as f32 / 96.0
        }
    }

    fn from_rect(r: RECT) -> Rect {
        Rect { left: r.left, top: r.top, right: r.right, bottom: r.bottom }
    }

    /// Work area (monitor minus taskbar) of the monitor the window is on.
    pub fn work_area(hwnd: Hwnd) -> Option<Rect> {
        unsafe {
            let mon = MonitorFromWindow(hwnd.raw(), MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO { cbSize: core::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            GetMonitorInfoW(mon, &mut info).as_bool().then(|| from_rect(info.rcWork))
        }
    }

    pub fn window_rect(hwnd: Hwnd) -> Option<Rect> {
        let mut r = RECT::default();
        unsafe { GetWindowRect(hwnd.raw(), &mut r) }.ok().map(|_| from_rect(r))
    }

    /// Outer size minus client size: the non-client frame still around the client area, in physical px.
    fn frame_extra(hwnd: Hwnd) -> (i32, i32) {
        let (Some(outer), mut client) = (window_rect(hwnd), RECT::default()) else { return (0, 0) };
        if unsafe { GetClientRect(hwnd.raw(), &mut client) }.is_err() {
            return (0, 0);
        }
        ((outer.width() - client.right).max(0), (outer.height() - client.bottom).max(0))
    }

    fn apply_overlay_styles_inner(hwnd: Hwnd, activatable: bool) {
        unsafe {
            let h = hwnd.raw();
            // GPUI's popup windows are created as WS_OVERLAPPED, which Windows turns into WS_CAPTION: an
            // invisible frame that shrinks the client area (18x10px at 125%) and clips right-aligned content.
            let style = GetWindowLongPtrW(h, GWL_STYLE) as u32;
            let frame = WS_CAPTION.0 | WS_THICKFRAME.0 | WS_SYSMENU.0 | WS_MINIMIZEBOX.0 | WS_MAXIMIZEBOX.0;
            SetWindowLongPtrW(h, GWL_STYLE, ((style & !frame) | WS_POPUP.0) as isize);
            let ex = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
            let mut ex = (ex | WS_EX_TOPMOST.0 | WS_EX_TOOLWINDOW.0) & !WS_EX_APPWINDOW.0;
            if activatable {
                ex &= !WS_EX_NOACTIVATE.0;
            } else {
                ex |= WS_EX_NOACTIVATE.0;
            }
            SetWindowLongPtrW(h, GWL_EXSTYLE, ex as isize);
            let _ = SetWindowPos(
                h,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
            if !crate::win32::allow_screen_capture() {
                let _ = SetWindowDisplayAffinity(h, WDA_EXCLUDEFROMCAPTURE);
            }
            // Windows 11 draws a 1px frame and rounds corners on every top-level window; on a transparent
            // pill that shows up as a grey rectangle around the face. (Both fail harmlessly on Windows 10.)
            let none = DWMWA_COLOR_NONE;
            let _ = DwmSetWindowAttribute(
                h,
                DWMWA_BORDER_COLOR,
                &none as *const u32 as *const core::ffi::c_void,
                core::mem::size_of::<u32>() as u32,
            );
            let corners = DWMWCP_DONOTROUND;
            let _ = DwmSetWindowAttribute(
                h,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &corners as *const _ as *const core::ffi::c_void,
                core::mem::size_of_val(&corners) as u32,
            );
        }
    }

    /// Makes the window behave like the WebView2 island: always on top, out of the taskbar and Alt+Tab,
    /// not activated by clicks (keeps focus in the user's app) and invisible to screen capture
    /// (so screenshots for Point & Ask never contain Relie's own face).
    pub fn apply_overlay_styles(hwnd: Hwnd) {
        apply_overlay_styles_inner(hwnd, false);
    }

    /// Overlay styles for an activating top-level window (e.g. Omnibar): always on top, out of the
    /// taskbar and Alt+Tab, frameless, excluded from capture, and allowed to take keyboard focus.
    pub fn apply_activating_overlay_styles(hwnd: Hwnd) {
        apply_overlay_styles_inner(hwnd, true);
    }

    /// Re-asserts `HWND_TOPMOST` (fullscreen apps and other topmost windows can push the island down).
    pub fn reassert_topmost(hwnd: Hwnd) {
        unsafe {
            let _ = SetWindowPos(hwnd.raw(), Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }

    /// Point & Ask needs keyboard input: drop `WS_EX_NOACTIVATE` and take focus while the card is open,
    /// then restore it so a click on the face never steals focus from the user's app.
    pub fn set_activatable(hwnd: Hwnd, activatable: bool) {
        unsafe {
            let h = hwnd.raw();
            let ex = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
            let ex = if activatable { ex & !WS_EX_NOACTIVATE.0 } else { ex | WS_EX_NOACTIVATE.0 };
            SetWindowLongPtrW(h, GWL_EXSTYLE, ex as isize);
            if activatable {
                let _ = SetForegroundWindow(h);
            }
        }
    }

    pub fn set_visible(hwnd: Hwnd, visible: bool) {
        unsafe {
            if visible {
                // SetWindowPos with SWP_SHOWWINDOW | SWP_NOACTIVATE shows the window and enforces
                // HWND_TOPMOST in one call without activating it.
                let _ = SetWindowPos(
                    hwnd.raw(),
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            } else {
                let _ = ShowWindow(hwnd.raw(), SW_HIDE);
            }
        }
    }

    /// Shows (activating and bringing to foreground) or hides an activating overlay window.
    pub fn set_visible_activating(hwnd: Hwnd, visible: bool) {
        unsafe {
            if visible {
                let _ = SetWindowPos(
                    hwnd.raw(),
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
                );
                force_foreground(hwnd);
            } else {
                let _ = ShowWindow(hwnd.raw(), SW_HIDE);
            }
        }
    }

    /// Shows (restoring if minimized and bringing to foreground without `WS_EX_TOPMOST`) or hides
    /// a normal application window.
    pub fn set_visible_normal(hwnd: Hwnd, visible: bool) {
        unsafe {
            let h = hwnd.raw();
            if visible {
                let ex = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
                if (ex & WS_EX_TOPMOST.0) != 0 {
                    let _ = SetWindowPos(
                        h,
                        Some(HWND_NOTOPMOST),
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                    );
                }
                if IsIconic(h).as_bool() {
                    let _ = ShowWindow(h, SW_RESTORE);
                } else {
                    let _ = ShowWindow(h, SW_SHOW);
                }
                force_foreground(hwnd);
            } else {
                let _ = ShowWindow(h, SW_HIDE);
            }
        }
    }

    /// `SetForegroundWindow` is refused when another app owns the foreground (the omnibar opened by a global
    /// hotkey while the user is in their browser): the window shows but typing goes elsewhere. Briefly sharing
    /// the foreground thread's input state lifts that lock.
    pub fn force_foreground(hwnd: Hwnd) {
        use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
        use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
        use windows::Win32::UI::WindowsAndMessaging::{BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId};
        unsafe {
            let h = hwnd.raw();
            if SetForegroundWindow(h).as_bool() && GetForegroundWindow() == h {
                return;
            }
            let fg = GetForegroundWindow();
            let fg_thread = GetWindowThreadProcessId(fg, None);
            let me = GetCurrentThreadId();
            let attached = fg_thread != 0 && fg_thread != me && AttachThreadInput(me, fg_thread, true).as_bool();
            let _ = BringWindowToTop(h);
            let _ = SetForegroundWindow(h);
            let _ = SetFocus(Some(h));
            if attached {
                let _ = AttachThreadInput(me, fg_thread, false);
            }
        }
    }

    pub fn is_visible(hwnd: Hwnd) -> bool {
        unsafe { IsWindowVisible(hwnd.raw()).as_bool() }
    }

    /// True while the window is minimized to the taskbar (`IsIconic`).
    pub fn is_minimized(hwnd: Hwnd) -> bool {
        unsafe { IsIconic(hwnd.raw()).as_bool() }
    }

    fn set_rect(hwnd: Hwnd, r: Rect) {
        unsafe {
            let _ = SetWindowPos(
                hwnd.raw(),
                None,
                r.left,
                r.top,
                r.width(),
                r.height(),
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    /// Resizes the client area to `width` x `height` logical pixels keeping the bottom-right corner anchored.
    /// Returns false when the size was already current (no Win32 call made).
    pub fn resize_anchored(hwnd: Hwnd, width: f32, height: f32) -> bool {
        let (width, height) = clamp_logical(width, height);
        let scale = scale_factor(hwnd);
        let (fw, fh) = frame_extra(hwnd);
        let (w, h) = (to_physical(width, scale) + fw, to_physical(height, scale) + fh);
        let Some(old) = window_rect(hwnd) else { return false };
        if old.width() == w && old.height() == h {
            return false;
        }
        set_rect(hwnd, anchored_rect(old, w, h, work_area(hwnd)));
        true
    }

    /// Moves the window to the bottom-right corner of its monitor's work area at the given logical size.
    pub fn place_bottom_right(hwnd: Hwnd, width: f32, height: f32) {
        let scale = scale_factor(hwnd);
        let (fw, fh) = frame_extra(hwnd);
        let (w, h) = (to_physical(width, scale) + fw, to_physical(height, scale) + fh);
        if let Some(wa) = work_area(hwnd) {
            set_rect(hwnd, initial_rect(wa, w, h, to_physical(EDGE_MARGIN as f32, scale)));
        }
    }

    /// Moves the window to the centered-top position of its monitor's work area at the given logical size.
    pub fn place_centered_top(hwnd: Hwnd, width: f32, height: f32, top_margin: f32) {
        let (width, height) = clamp_omnibar_logical(width, height);
        let scale = scale_factor(hwnd);
        let (fw, fh) = frame_extra(hwnd);
        let (w, h) = (to_physical(width, scale) + fw, to_physical(height, scale) + fh);
        if let Some(wa) = work_area(hwnd) {
            set_rect(hwnd, centered_top_rect(wa, w, h, to_physical(top_margin, scale)));
        }
    }

    /// Resizes the client area to `width` x `height` logical pixels while keeping the window centered-top.
    /// Returns false when the size was already current (no Win32 call made).
    pub fn resize_centered_top(hwnd: Hwnd, width: f32, height: f32, top_margin: f32) -> bool {
        let (width, height) = clamp_omnibar_logical(width, height);
        let scale = scale_factor(hwnd);
        let (fw, fh) = frame_extra(hwnd);
        let (w, h) = (to_physical(width, scale) + fw, to_physical(height, scale) + fh);
        let Some(old) = window_rect(hwnd) else { return false };
        if old.width() == w && old.height() == h {
            return false;
        }
        if let Some(wa) = work_area(hwnd) {
            set_rect(hwnd, centered_top_rect(wa, w, h, to_physical(top_margin, scale)));
        }
        true
    }

    /// Starts a native OS window drag (equivalent to `data-tauri-drag-region`).
    pub fn start_drag(hwnd: Hwnd) {
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        use windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
        use windows::Win32::UI::WindowsAndMessaging::{SendMessageW, HTCAPTION, WM_NCLBUTTONDOWN};
        unsafe {
            let _ = ReleaseCapture();
            let _ = SendMessageW(hwnd.raw(), WM_NCLBUTTONDOWN, Some(WPARAM(HTCAPTION as usize)), Some(LPARAM(0)));
        }
    }

    /// Reads an image from the Windows clipboard when GPUI's built-in clipboard reader missed it:
    /// - `CF_HDROP` pointing to an image file copied in Explorer;
    /// - `CF_DIBV5` (17) or `CF_DIB` (8) device-independent bitmaps (Paint, Greenshot, older apps).
    pub fn read_clipboard_image() -> Option<(&'static str, &'static str, Vec<u8>)> {
        use windows::Win32::Foundation::HGLOBAL;
        use windows::Win32::System::DataExchange::{
            CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
        };
        use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
        use windows::Win32::System::Ole::CF_HDROP;
        use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};

        const CF_DIB: u32 = 8;
        const CF_DIBV5: u32 = 17;
        const MAX_IMAGE_BYTES: usize = 20 * 1024 * 1024;

        unsafe {
            if OpenClipboard(None).is_err() {
                return None;
            }
            struct Guard;
            impl Drop for Guard {
                fn drop(&mut self) {
                    unsafe {
                        let _ = CloseClipboard();
                    }
                }
            }
            let _guard = Guard;

            let read_hglobal = |fmt: u32| -> Option<Vec<u8>> {
                let handle = GetClipboardData(fmt).ok()?;
                let hg = HGLOBAL(handle.0);
                let size = GlobalSize(hg);
                if size == 0 || size > MAX_IMAGE_BYTES {
                    return None;
                }
                let ptr = GlobalLock(hg);
                if ptr.is_null() {
                    return None;
                }
                let slice = std::slice::from_raw_parts(ptr as *const u8, size).to_vec();
                let _ = GlobalUnlock(hg);
                Some(slice)
            };

            if IsClipboardFormatAvailable(CF_HDROP.0 as u32).is_ok() {
                if let Ok(handle) = GetClipboardData(CF_HDROP.0 as u32) {
                    let hg = HGLOBAL(handle.0);
                    let ptr = GlobalLock(hg);
                    if !ptr.is_null() {
                        let hdrop = HDROP(ptr);
                        let count = DragQueryFileW(hdrop, u32::MAX, None);
                        let mut first_image: Option<std::path::PathBuf> = None;
                        for idx in 0..count {
                            let len = DragQueryFileW(hdrop, idx, None) as usize;
                            if len == 0 {
                                continue;
                            }
                            let mut buf = vec![0u16; len + 1];
                            let got = DragQueryFileW(hdrop, idx, Some(&mut buf));
                            if got > 0 {
                                let p = std::path::PathBuf::from(String::from_utf16_lossy(&buf[..got as usize]));
                                if super::image_meta_for_path(&p).is_some() && p.is_file() {
                                    first_image = Some(p);
                                    break;
                                }
                            }
                        }
                        let _ = GlobalUnlock(hg);
                        if let Some(p) = first_image {
                            if let Some((ext, mime)) = super::image_meta_for_path(&p) {
                                if let Ok(bytes) = std::fs::read(&p) {
                                    if bytes.len() <= MAX_IMAGE_BYTES {
                                        if ext == "bmp" {
                                            if let Ok(img) = image::load_from_memory_with_format(&bytes, image::ImageFormat::Bmp) {
                                                let mut png = Vec::new();
                                                if img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).is_ok() {
                                                    return Some(("png", "image/png", png));
                                                }
                                            }
                                        } else {
                                            return Some((ext, mime, bytes));
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            for fmt in [CF_DIBV5, CF_DIB] {
                if IsClipboardFormatAvailable(fmt).is_ok() {
                    if let Some(dib) = read_hglobal(fmt) {
                        if let Some(png) = super::dib_to_png(&dib) {
                            return Some(("png", "image/png", png));
                        }
                    }
                }
            }
        }
        None
    }
}

#[cfg(not(windows))]
mod stub {
    //! No-op stand-ins so the crate (and its tests) build on non-Windows hosts.
    use super::Rect;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Hwnd(isize);
    impl Hwnd {
        /// From the value in `IslandEvent::Ready { hwnd }`.
        pub fn from_isize(raw: isize) -> Self {
            Self(raw)
        }
        pub fn as_isize(self) -> isize {
            self.0
        }
    }
    pub fn hwnd_of(_window: &impl raw_window_handle::HasWindowHandle) -> Option<Hwnd> {
        None
    }
    pub fn scale_factor(_: Hwnd) -> f32 {
        1.0
    }
    pub fn start_drag(_: Hwnd) {}
    pub fn read_clipboard_image() -> Option<(&'static str, &'static str, Vec<u8>)> {
        None
    }
    pub fn work_area(_: Hwnd) -> Option<Rect> {
        None
    }
    pub fn window_rect(_: Hwnd) -> Option<Rect> {
        None
    }
    pub fn apply_overlay_styles(_: Hwnd) {}
    pub fn apply_activating_overlay_styles(_: Hwnd) {}
    pub fn reassert_topmost(_: Hwnd) {}
    pub fn set_activatable(_: Hwnd, _: bool) {}
    pub fn set_visible(_: Hwnd, _: bool) {}
    pub fn set_visible_activating(_: Hwnd, _: bool) {}
    pub fn set_visible_normal(_: Hwnd, _: bool) {}
    pub fn is_visible(_: Hwnd) -> bool {
        true
    }
    pub fn is_minimized(_: Hwnd) -> bool {
        false
    }
    pub fn resize_anchored(_: Hwnd, _: f32, _: f32) -> bool {
        false
    }
    pub fn place_bottom_right(_: Hwnd, _: f32, _: f32) {}
    pub fn place_centered_top(_: Hwnd, _: f32, _: f32, _: f32) {}
    pub fn resize_centered_top(_: Hwnd, _: f32, _: f32, _: f32) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: Rect = Rect { left: 0, top: 0, right: 1920, bottom: 1040 };

    #[test]
    fn expanding_keeps_bottom_right_corner() {
        let old = Rect::new(1836, 960, 84, 80);
        let new = anchored_rect(old, 280, 300, Some(WORK));
        assert_eq!((new.right, new.bottom), (old.right, old.bottom));
        assert_eq!((new.width(), new.height()), (280, 300));
    }

    #[test]
    fn collapsing_shrinks_toward_corner() {
        let old = Rect::new(1640, 740, 280, 300);
        let new = anchored_rect(old, 84, 80, Some(WORK));
        assert_eq!(new, Rect::new(1836, 960, 84, 80));
    }

    #[test]
    fn growth_is_clamped_inside_work_area() {
        // Face dragged near the top-left: growing up/left would leave the screen.
        let old = Rect::new(10, 10, 84, 80);
        let new = anchored_rect(old, 280, 440, Some(WORK));
        assert_eq!((new.left, new.top), (0, 0));
        assert_eq!((new.width(), new.height()), (280, 440));
    }

    #[test]
    fn oversize_window_pins_to_work_area_origin() {
        let tiny = Rect::new(100, 100, 200, 150);
        let new = anchored_rect(Rect::new(150, 150, 84, 80), 400, 300, Some(tiny));
        assert_eq!((new.left, new.top), (100, 100));
    }

    #[test]
    fn without_work_area_only_anchor_applies() {
        let new = anchored_rect(Rect::new(10, 10, 84, 80), 280, 300, None);
        assert_eq!(new, Rect::new(-186, -210, 280, 300));
    }

    #[test]
    fn zero_size_requests_become_one_pixel() {
        let new = anchored_rect(Rect::new(0, 0, 10, 10), 0, -5, None);
        assert_eq!((new.width(), new.height()), (1, 1));
    }

    #[test]
    fn initial_rect_sits_in_bottom_right_corner() {
        assert_eq!(initial_rect(WORK, 84, 80, 12), Rect::new(1836, 960, 84, 80));
        // Work area smaller than the window: keep the margin from the top-left instead.
        let small = Rect::new(0, 0, 50, 50);
        assert_eq!(initial_rect(small, 84, 80, 12), Rect::new(12, 12, 84, 80));
    }

    #[test]
    fn logical_sizes_are_clamped_and_scaled() {
        assert_eq!(clamp_logical(10.0, 9999.0), (MIN_W, MAX_H));
        assert_eq!(clamp_logical(280.0, 300.0), (280.0, 300.0));
        assert_eq!(to_physical(84.0, 1.5), 126);
        assert_eq!(to_physical(0.0, 2.0), 1);
    }

    #[test]
    fn centered_top_rect_centers_horizontally_and_keeps_top_margin() {
        assert_eq!(centered_top_rect(WORK, 640, 84, 48), Rect::new(640, 48, 640, 84));
        let offset_monitor = Rect { left: 1920, top: 0, right: 3840, bottom: 1040 };
        assert_eq!(centered_top_rect(offset_monitor, 640, 200, 48), Rect::new(2560, 48, 640, 200));
        // Tiny work area clamps to work-area bounds without overflowing.
        let tiny = Rect::new(0, 0, 300, 100);
        assert_eq!(centered_top_rect(tiny, 640, 200, 48), Rect::new(0, 0, 640, 200));
    }

    #[test]
    fn omnibar_logical_sizes_are_clamped() {
        assert_eq!(clamp_omnibar_logical(10.0, 10.0), (MIN_W, OMNIBAR_MIN_H));
        assert_eq!(clamp_omnibar_logical(9999.0, 9999.0), (OMNIBAR_W, OMNIBAR_MAX_H));
        assert_eq!(clamp_omnibar_logical(640.0, 220.0), (640.0, 220.0));
    }

    #[test]
    fn dib_to_png_converts_minimal_32bpp_dib() {
        // 40-byte BITMAPINFOHEADER (1x1, 32bpp, BI_RGB) + 1 BGRA pixel.
        let mut dib = Vec::new();
        dib.extend_from_slice(&40u32.to_le_bytes()); // biSize
        dib.extend_from_slice(&1i32.to_le_bytes());  // biWidth
        dib.extend_from_slice(&1i32.to_le_bytes());  // biHeight
        dib.extend_from_slice(&1u16.to_le_bytes());  // biPlanes
        dib.extend_from_slice(&32u16.to_le_bytes()); // biBitCount
        dib.extend_from_slice(&0u32.to_le_bytes());  // biCompression = BI_RGB
        dib.extend_from_slice(&4u32.to_le_bytes());  // biSizeImage
        dib.extend_from_slice(&[0u8; 16]);           // pels/clr
        dib.extend_from_slice(&[0x10, 0x20, 0x30, 0xFF]); // BGRA pixel

        let png = dib_to_png(&dib).expect("valid 1x1 DIB converts to PNG");
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert!(dib_to_png(&[1, 2, 3]).is_none());
    }

    #[test]
    fn image_meta_matches_supported_extensions() {
        use std::path::Path;
        assert_eq!(image_meta_for_path(Path::new("shot.PNG")), Some(("png", "image/png")));
        assert_eq!(image_meta_for_path(Path::new("pic.jpeg")), Some(("jpg", "image/jpeg")));
        assert_eq!(image_meta_for_path(Path::new("anim.gif")), Some(("gif", "image/gif")));
        assert_eq!(image_meta_for_path(Path::new("photo.webp")), Some(("webp", "image/webp")));
        assert_eq!(image_meta_for_path(Path::new("raw.bmp")), Some(("bmp", "image/bmp")));
        assert_eq!(image_meta_for_path(Path::new("notes.txt")), None);
    }

    #[test]
    fn allow_capture_env_parsing() {
        assert!(!parse_allow_capture(None));
        assert!(!parse_allow_capture(Some("")));
        assert!(!parse_allow_capture(Some("0")));
        assert!(!parse_allow_capture(Some("false")));
        assert!(parse_allow_capture(Some("1")));
        assert!(parse_allow_capture(Some("true")));
        assert!(parse_allow_capture(Some("TRUE")));
        assert!(parse_allow_capture(Some("yes")));
    }
}
