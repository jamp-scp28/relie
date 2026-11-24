//! Relie desktop: a thin shell around the server. It runs relie_server in-process and opens a window on it; all
//! logic stays in the server, so the app and a browser at http://127.0.0.1:<port> behave the same. No Tauri commands;
//! the one thing only the shell can do is the system-wide push-to-talk hotkey (see `ptt`).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod island_audio;
mod island_bridge;
mod islandclient;
mod omnibar_bridge;
mod ops_bridge;

use std::path::Path;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri::{
    menu::{CheckMenuItem, Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    webview::NewWindowResponse,
    AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent,
};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

/// System-wide unified voice & Point & Ask hotkey:
/// - Hold (>= 240ms) anywhere in Windows: push-to-talk with the voice agent (zero focus steal).
/// - Quick tap (< 240ms): cancels the mic capture and opens Point & Ask with screen context.
/// Keep in step with PTT_LABEL in ui/lib/pttHotkey.ts.
const PTT_SHORTCUT: &str = "ctrl+alt+KeyS";
const OMNIBAR_SHORTCUT: &str = "ctrl+alt+KeyK";
const TAP_THRESHOLD: Duration = Duration::from_millis(240);
static PTT_PRESSED_AT: Mutex<Option<Instant>> = Mutex::new(None);
static GPUI_ISLAND_HWND: AtomicIsize = AtomicIsize::new(0);
static GPUI_OMNIBAR_HWND: AtomicIsize = AtomicIsize::new(0);
static GPUI_OPS_HWND: AtomicIsize = AtomicIsize::new(0);
static ISLAND_CMD: OnceLock<async_channel::Sender<island_gpui::IslandCommand>> = OnceLock::new();
static ISLAND_PTT: OnceLock<async_channel::Sender<island_bridge::PttEdge>> = OnceLock::new();
static OMNIBAR_CMD: OnceLock<async_channel::Sender<island_gpui::OmnibarCommand>> = OnceLock::new();
static OMNIBAR_OPENER: OnceLock<omnibar_bridge::OmnibarOpener> = OnceLock::new();
static OPS_CMD: OnceLock<async_channel::Sender<island_gpui::OpsCommand>> = OnceLock::new();
static SERVER_INFO: OnceLock<(u16, String)> = OnceLock::new();

fn toggle_omnibar() {
    if let Some(tx) = OMNIBAR_CMD.get() {
        let _ = tx.try_send(island_gpui::OmnibarCommand::Toggle);
    }
}

#[tauri::command]
fn open_omnibar(prefill: Option<String>) {
    if let Some(opener) = OMNIBAR_OPENER.get() {
        match prefill {
            Some(text) => {
                let _ = opener.open_with(text);
            }
            None => {
                let _ = opener.open();
            }
        }
    }
}

/// Every webview shares one WebView2 environment (same user data folder), and WebView2 refuses to create another
/// with different browser args (0x8007139F: the app panics at startup). So every window must pass exactly these.
const BROWSER_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,CalculateNativeWinOcclusion \
                            --disable-backgrounding-occluded-windows";

/// The page is an external URL with no Tauri IPC, so the shell hands the hotkey over as DOM events
/// (`relie:ptt` with "down" | "up" | "cancel", and `relie:point-ask` on quick tap) to the always-active island webview.
fn ptt(app: &AppHandle, state: ShortcutState) {
    let gpui_active = ISLAND_CMD.get().is_some();
    match state {
        ShortcutState::Pressed => {
            if let Ok(mut guard) = PTT_PRESSED_AT.lock() {
                if guard.is_some() {
                    return; // ignore OS key auto-repeat while held
                }
                *guard = Some(Instant::now());
            }
            if gpui_active {
                if let Some(ptt_tx) = ISLAND_PTT.get() {
                    let _ = ptt_tx.try_send(island_bridge::PttEdge::Down);
                }
            } else if let Some(w) = app.get_webview_window("island").or_else(|| app.get_webview_window("main")) {
                let _ = w.eval("window.dispatchEvent(new CustomEvent('relie:ptt', { detail: 'down' }))");
            }
        }
        ShortcutState::Released => {
            let started = PTT_PRESSED_AT.lock().ok().and_then(|mut g| g.take());
            let Some(started) = started else {
                return;
            };
            if started.elapsed() < TAP_THRESHOLD {
                if gpui_active {
                    if let Some(ptt_tx) = ISLAND_PTT.get() {
                        let _ = ptt_tx.try_send(island_bridge::PttEdge::Cancel);
                    }
                    if let Some(tx) = ISLAND_CMD.get() {
                        // Capture screen context BEFORE showing/focusing island so we read the user's target app and cursor.
                        let context = island_bridge::capture_prompt_context();
                        let _ = tx.try_send(island_gpui::IslandCommand::OpenPointAsk { context });
                    }
                } else {
                    if let Some(w) = app.get_webview_window("island").or_else(|| app.get_webview_window("main")) {
                        let _ = w.eval("window.dispatchEvent(new CustomEvent('relie:ptt', { detail: 'cancel' }))");
                    }
                    if let Some(w) = app.get_webview_window("island") {
                        // Capture screen context BEFORE showing/focusing island so we read the user's target app and cursor.
                        let ctx_json = relie_server::capture_screen_context().to_string();
                        let _ = w.show();
                        enforce_topmost(&w, true);
                        let _ = w.set_focus();
                        let _ = w.eval(format!(
                            "window.dispatchEvent(new CustomEvent('relie:point-ask', {{ detail: {ctx_json} }}))"
                        ));
                    }
                }
            } else if gpui_active {
                if let Some(ptt_tx) = ISLAND_PTT.get() {
                    let _ = ptt_tx.try_send(island_bridge::PttEdge::Up);
                }
            } else if let Some(w) = app.get_webview_window("island").or_else(|| app.get_webview_window("main")) {
                let _ = w.eval("window.dispatchEvent(new CustomEvent('relie:ptt', { detail: 'up' }))");
            }
        }
    }
}

fn exclude_from_capture(w: &WebviewWindow) {
    #[cfg(windows)]
    if let Ok(hwnd) = w.hwnd() {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE};
        unsafe {
            let _ = SetWindowDisplayAffinity(HWND(hwnd.0), WDA_EXCLUDEFROMCAPTURE);
        }
    }
    #[cfg(not(windows))]
    let _ = w;
}

pub(crate) fn log_island(msg: &str) {
    eprintln!("[island-gpui] {msg}");
    let dir = std::env::var_os("LOCALAPPDATA")
        .map(|d| std::path::PathBuf::from(d).join("Relie"))
        .unwrap_or_else(std::env::temp_dir);
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("island.log");
    if let Ok(meta) = std::fs::metadata(&path) {
        if meta.len() > 512 * 1024 {
            let _ = std::fs::rename(&path, dir.join("island.log.old"));
        }
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        use std::io::Write;
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let _ = writeln!(f, "[{ts}] {msg}");
    }
}

#[cfg(windows)]
fn enforce_topmost_hwnd(
    hwnd: windows::Win32::Foundation::HWND,
    force: bool,
    ignore_above: Option<windows::Win32::Foundation::HWND>,
) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindow, GetWindowLongPtrW, IsWindowVisible, SetWindowPos,
        GWL_EXSTYLE, GW_HWNDPREV, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
        WS_EX_TOPMOST,
    };
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() {
            return false;
        }
        let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let has_topmost = (ex_style & WS_EX_TOPMOST.0) != 0;
        let needs_reassert = force || !has_topmost || {
            let fg = GetForegroundWindow();
            let mut cur = GetWindow(hwnd, GW_HWNDPREV).unwrap_or_default();
            let mut steps = 0;
            let mut covered = false;
            while !cur.is_invalid() && steps < 128 {
                if ignore_above != Some(cur) && IsWindowVisible(cur).as_bool() {
                    let cur_ex = GetWindowLongPtrW(cur, GWL_EXSTYLE) as u32;
                    let is_topmost = (cur_ex & WS_EX_TOPMOST.0) != 0;
                    if (!fg.is_invalid() && cur == fg) || is_topmost {
                        covered = true;
                        break;
                    }
                }
                cur = GetWindow(cur, GW_HWNDPREV).unwrap_or_default();
                steps += 1;
            }
            covered
        };
        if needs_reassert {
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
            return true;
        }
    }
    false
}

/// Ensures an overlay window has `WS_EX_TOPMOST` and sits above the foreground window (including
/// focused or fullscreen third-party apps like Chrome) without stealing focus (`SWP_NOACTIVATE`).
/// Returns `true` if `SetWindowPos` was called to re-assert topmost Z-order.
fn enforce_topmost(w: &WebviewWindow, force: bool) -> bool {
    #[cfg(windows)]
    {
        let Ok(raw_hwnd) = w.hwnd() else { return false };
        enforce_topmost_hwnd(windows::Win32::Foundation::HWND(raw_hwnd.0), force, None)
    }
    #[cfg(not(windows))]
    {
        if force {
            let _ = w.set_always_on_top(true);
        }
        false
    }
}

/// Resizes the floating `island` window while preserving its bottom-right anchor so the robot face
/// stays in place and doesn't leave an invisible click-blocking area when collapsed.
fn resize_island_anchored(w: &WebviewWindow, width: f64, height: f64) {
    let scale = w.scale_factor().unwrap_or(1.0);
    let new_phys_w = (width * scale).round().max(1.0) as i32;
    let new_phys_h = (height * scale).round().max(1.0) as i32;
    if let (Ok(pos), Ok(size)) = (w.outer_position(), w.outer_size()) {
        let old_w = size.width as i32;
        let old_h = size.height as i32;
        if old_w == new_phys_w && old_h == new_phys_h {
            return;
        }
        let mut new_x = pos.x + old_w - new_phys_w;
        let mut new_y = pos.y + old_h - new_phys_h;
        if let Ok(Some(mon)) = w.current_monitor() {
            let wa = mon.work_area();
            let min_x = wa.position.x;
            let min_y = wa.position.y;
            let max_x = wa.position.x + wa.size.width as i32 - new_phys_w;
            let max_y = wa.position.y + wa.size.height as i32 - new_phys_h;
            new_x = new_x.clamp(min_x, max_x.max(min_x));
            new_y = new_y.clamp(min_y, max_y.max(min_y));
        }
        let _ = w.set_position(tauri::PhysicalPosition::new(new_x, new_y));
        let _ = w.set_size(tauri::LogicalSize::new(width, height));
    } else {
        let _ = w.set_size(tauri::LogicalSize::new(width, height));
    }
}

/// Re-asserts topmost ordering for `island` (Relie face) above any other non-foreground topmost windows.
fn sync_overlays_topmost(app: &AppHandle, force: bool) {
    #[cfg(windows)]
    let island_hwnd = {
        let raw = GPUI_ISLAND_HWND.load(Ordering::Acquire);
        if raw != 0 {
            Some(windows::Win32::Foundation::HWND(raw as *mut _))
        } else {
            app.get_webview_window("island")
                .and_then(|w| w.hwnd().ok())
                .map(|h| windows::Win32::Foundation::HWND(h.0))
        }
    };

    #[cfg(windows)]
    if let Some(hwnd) = island_hwnd {
        enforce_topmost_hwnd(hwnd, force, None);
        return;
    }
    if let Some(w) = app.get_webview_window("island") {
        enforce_topmost(&w, force);
    }
}

/// Monitors Windows foreground/move-size/restore events and periodic fullscreen transitions so
/// Relie's overlays stay above Chrome and other focused or fullscreen third-party applications.
fn spawn_topmost_monitor(app: AppHandle) {
    #[cfg(windows)]
    {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::OnceLock;
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
        use windows::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, GetMessageW, KillTimer, SetTimer, TranslateMessage,
            EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MOVESIZEEND, MSG,
            WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_TIMER,
        };

        static TOPMOST_APP: OnceLock<AppHandle> = OnceLock::new();
        static SYNC_PENDING: AtomicBool = AtomicBool::new(false);

        let _ = TOPMOST_APP.set(app);

        fn schedule_sync() {
            if SYNC_PENDING.swap(true, Ordering::AcqRel) {
                return;
            }
            if let Some(app) = TOPMOST_APP.get() {
                let app_clone = app.clone();
                if app
                    .run_on_main_thread(move || {
                        SYNC_PENDING.store(false, Ordering::Release);
                        sync_overlays_topmost(&app_clone, false);
                    })
                    .is_err()
                {
                    SYNC_PENDING.store(false, Ordering::Release);
                }
            } else {
                SYNC_PENDING.store(false, Ordering::Release);
            }
        }

        unsafe extern "system" fn win_event_proc(
            _hook: HWINEVENTHOOK,
            _event: u32,
            _hwnd: HWND,
            _id_object: i32,
            _id_child: i32,
            _id_event_thread: u32,
            _dwms_event_time: u32,
        ) {
            schedule_sync();
        }

        let _ = std::thread::Builder::new()
            .name("relie-topmost-monitor".into())
            .spawn(|| unsafe {
                let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
                let h_fg = SetWinEventHook(
                    EVENT_SYSTEM_FOREGROUND,
                    EVENT_SYSTEM_FOREGROUND,
                    None,
                    Some(win_event_proc),
                    0,
                    0,
                    flags,
                );
                let h_move = SetWinEventHook(
                    EVENT_SYSTEM_MOVESIZEEND,
                    EVENT_SYSTEM_MOVESIZEEND,
                    None,
                    Some(win_event_proc),
                    0,
                    0,
                    flags,
                );
                let h_min = SetWinEventHook(
                    EVENT_SYSTEM_MINIMIZEEND,
                    EVENT_SYSTEM_MINIMIZEEND,
                    None,
                    Some(win_event_proc),
                    0,
                    0,
                    flags,
                );
                let timer_id = SetTimer(None, 0, 1000, None);
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    if msg.message == WM_TIMER {
                        schedule_sync();
                    }
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                if timer_id != 0 {
                    let _ = KillTimer(None, timer_id);
                }
                for hook in [h_fg, h_move, h_min] {
                    if !hook.is_invalid() {
                        let _ = UnhookWinEvent(hook);
                    }
                }
            });
    }
    #[cfg(not(windows))]
    let _ = app;
}


/// Point the server at what the installer ships (plugins, the workspace template, the built UI) and at a workspace
/// in Documents until one is chosen in Settings. Anything already set in the environment wins.
fn point_at_bundle(app: &AppHandle) -> tauri::Result<()> {
    let set = |var: &str, value: &Path| {
        if std::env::var_os(var).is_none() {
            // Tauri hands out \\?\C:\... paths; agents' permission checks read those as network paths and refuse them.
            let value = value.to_string_lossy();
            std::env::set_var(var, value.strip_prefix(r"\\?\").unwrap_or(&value));
        }
    };
    let res = app.path().resource_dir()?;
    for (var, dir) in [("RELIE_PLUGINS", "plugins"), ("RELIE_TEMPLATE", "workspace.example"), ("RELIE_UI", "ui")] {
        if res.join(dir).is_dir() {
            set(var, &res.join(dir));
        }
    }
    let pointer = std::env::var_os("APPDATA").map(|a| Path::new(&a).join("Relie").join("config.json"));
    if !pointer.is_some_and(|p| p.is_file()) {
        set("RELIE_WORKSPACE", &app.path().document_dir()?.join("Relie"));
    }
    Ok(())
}

/// While the window is minimized or in the tray, tell WebView2 nobody is looking: the page goes `hidden` (the 3D
/// map stops, then lets go of its WebGL context) and the low memory target makes WebView2 trim caches and
/// working sets in its renderer and GPU processes. Back to normal before the window shows again.
fn set_idle(w: &WebviewWindow, idle: bool) {
    #[cfg(windows)]
    let _ = w.with_webview(move |wv| unsafe {
        use webview2_com::Microsoft::Web::WebView2::Win32::{
            ICoreWebView2_19, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
        };
        use windows::core::Interface;
        let controller = wv.controller();
        if !idle {
            let _ = controller.SetIsVisible(true);
        }
        if let Ok(core) = controller.CoreWebView2().and_then(|c| c.cast::<ICoreWebView2_19>()) {
            let level = if idle { COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW } else { COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL };
            let _ = core.SetMemoryUsageTargetLevel(level);
        }
        if idle {
            let _ = controller.SetIsVisible(false);
        }
    });
    #[cfg(not(windows))]
    let _ = (w, idle);
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum DrawerTarget {
    Default,
    Tab(String),
    Session(String),
    Goal(String),
}

impl DrawerTarget {
    fn from_ops_selection(id: String) -> Self {
        if let Some(goal_id) = id.strip_prefix("goal-") {
            Self::Goal(goal_id.to_string())
        } else {
            Self::Session(id)
        }
    }

    fn path(&self) -> String {
        match self {
            Self::Default => "/drawer".to_string(),
            Self::Tab(tab) => format!("/drawer?tab={}", ops_bridge::encode_segment(tab)),
            Self::Session(id) => format!("/drawer?session={}", ops_bridge::encode_segment(id)),
            Self::Goal(id) => format!("/drawer?goal={}", ops_bridge::encode_segment(id)),
        }
    }
}

fn attach_origin_guards<'a>(
    builder: WebviewWindowBuilder<'a, tauri::Wry, AppHandle>,
    port: u16,
) -> WebviewWindowBuilder<'a, tauri::Wry, AppHandle> {
    let origin = format!("http://127.0.0.1:{port}");
    let ours = move |url: &tauri::Url| url.origin().ascii_serialization() == origin;
    let ours2 = ours.clone();
    // Relie's own pages (file viewer tabs) open in an app window with the same cookie; the rest of the
    // web goes to the default browser.
    builder
        .on_new_window(move |url, _| {
            if ours(&url) {
                NewWindowResponse::Allow
            } else {
                if tauri_plugin_opener::open_url(url.as_str(), None::<&str>).is_err() {
                    let _ = relie_server::open_url(url.as_str());
                }
                NewWindowResponse::Deny
            }
        })
        .on_navigation(move |url| {
            ours2(url) || {
                if tauri_plugin_opener::open_url(url.as_str(), None::<&str>).is_err() {
                    let _ = relie_server::open_url(url.as_str());
                }
                false
            }
        })
}

fn create_main_window(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    let (port, token) = SERVER_INFO.get().expect("server started");
    // The auth link turns the token into a cookie, then redirects to the UI.
    let url = format!("http://127.0.0.1:{port}/api/auth?t={token}").parse().expect("auth url");
    let builder = WebviewWindowBuilder::new(app, "main", WebviewUrl::External(url))
        .title("Relie")
        .inner_size(1440.0, 900.0)
        .maximized(true)
        // Paint the window and webview in the 3D stage's clear color (#02040A), so a frame the GPU drops
        // shows the scene's own dark instead of a black (or white) flash.
        .background_color(tauri::window::Color(2, 4, 10, 255))
        // Windows: when the window sat idle (screen off, lock, another window on top), Chromium's occlusion
        // tracking marked it hidden and dropped its compositor surface and the WebGL frames; the first move
        // or click after that rebuilt them and flashed black. Keep it "visible" while it's shown; hiding to
        // the tray still pauses rendering. The first flags repeat wry's defaults, which this call replaces.
        .additional_browser_args(BROWSER_ARGS);
    attach_origin_guards(builder, *port).build()
}

fn open_drawer(app: &AppHandle, target: DrawerTarget) {
    let app_handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let Some((port, token)) = SERVER_INFO.get().cloned() else {
            return;
        };
        let drawer_path = target.path();
        if let Some(w) = app_handle.get_webview_window("drawer") {
            set_idle(&w, false);
            if let Ok(url) = format!("http://127.0.0.1:{port}{drawer_path}").parse() {
                let _ = w.navigate(url);
            }
            let _ = w.unminimize();
            let _ = w.show();
            let _ = w.set_focus();
            sync_overlays_topmost(&app_handle, false);
            return;
        }
        let encoded_next = ops_bridge::encode_segment(&drawer_path);
        let auth_url = format!("http://127.0.0.1:{port}/api/auth?t={token}&next={encoded_next}")
            .parse()
            .expect("drawer auth url");
        let builder = WebviewWindowBuilder::new(&app_handle, "drawer", WebviewUrl::External(auth_url))
            .title("Relie Drawer")
            .inner_size(1040.0, 760.0)
            .background_color(tauri::window::Color(2, 4, 10, 255))
            .additional_browser_args(BROWSER_ARGS)
            .on_document_title_changed(|window, title| {
                if title == "Relie Drawer|close" {
                    let _ = window.set_title("Relie Drawer");
                    let _ = window.hide();
                    if let Some(wv) = window.app_handle().get_webview_window("drawer") {
                        set_idle(&wv, true);
                    }
                }
            });
        match attach_origin_guards(builder, port).build() {
            Ok(w) => {
                let _ = w.set_focus();
                sync_overlays_topmost(&app_handle, false);
            }
            Err(e) => {
                log_island(&format!("drawer window build failed: {e}"));
            }
        }
    });
}

fn show(app: &AppHandle) {
    if let Some(tx) = OPS_CMD.get() {
        let _ = tx.try_send(island_gpui::OpsCommand::Show);
        sync_overlays_topmost(app, false);
        return;
    }
    if let Some(w) = app.get_webview_window("main") {
        set_idle(&w, false);
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        sync_overlays_topmost(app, false);
    } else {
        match create_main_window(app) {
            Ok(w) => {
                let _ = w.show();
                let _ = w.set_focus();
                sync_overlays_topmost(app, false);
            }
            Err(e) => eprintln!("failed to recreate main window: {e}"),
        }
    }
}

fn tray(app: &AppHandle) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Open Relie", true, None::<&str>)?;
    let drawer = MenuItem::with_id(app, "open_drawer", "Open Drawer", true, None::<&str>)?;
    let island = MenuItem::with_id(app, "toggle_island", "Toggle Floating Island", true, None::<&str>)?;
    let omnibar = MenuItem::with_id(app, "toggle_omnibar", "Toggle Omnibar", true, None::<&str>)?;
    let autostart = CheckMenuItem::with_id(app, "autostart", "Start with Windows", true, app.autolaunch().is_enabled().unwrap_or(false), None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit Relie", true, None::<&str>)?;
    TrayIconBuilder::new()
        .icon(app.default_window_icon().cloned().expect("app icon"))
        .tooltip("Relie")
        .menu(&Menu::with_items(app, &[&open, &drawer, &island, &omnibar, &autostart, &quit])?)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, e| match e.id.as_ref() {
            "open" => show(app),
            "open_drawer" => open_drawer(app, DrawerTarget::Default),
            "toggle_island" => {
                if let Some(tx) = ISLAND_CMD.get() {
                    let _ = tx.try_send(island_gpui::IslandCommand::Toggle);
                } else if let Some(w) = app.get_webview_window("island") {
                    if w.is_visible().unwrap_or(false) {
                        let _ = w.hide();
                    } else {
                        let _ = w.show();
                        enforce_topmost(&w, true);
                    }
                }
            }
            "toggle_omnibar" => toggle_omnibar(),
            "autostart" => {
                let a = app.autolaunch();
                let _ = if a.is_enabled().unwrap_or(false) { a.disable() } else { a.enable() };
            }
            "quit" => {
                if let Some(tx) = ISLAND_CMD.get() {
                    let _ = tx.try_send(island_gpui::IslandCommand::Quit);
                }
                if let Some(tx) = OMNIBAR_CMD.get() {
                    let _ = tx.try_send(island_gpui::OmnibarCommand::Quit);
                }
                if let Some(tx) = OPS_CMD.get() {
                    let _ = tx.try_send(island_gpui::OpsCommand::Quit);
                }
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, e| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                show(tray.app_handle());
            }
        })
        .build(app)?;
    Ok(())
}

fn local_now_utc() -> island_gpui::omnibar_model::LocalNow {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = y + if m <= 2 { 1 } else { 0 };
    island_gpui::omnibar_model::LocalNow {
        year: y as i32,
        month: m as u32,
        day: d as u32,
        hour: (rem / 3600) as u32,
        minute: ((rem % 3600) / 60) as u32,
    }
}

fn start_omnibar(app: AppHandle, port: u16, token: String, handle: island_gpui::OmnibarHandle) {
    use island_gpui::omnibar_view as view;
    use island_gpui::{OmnibarCommand, OmnibarEvent};
    use omnibar_bridge as bridge;

    let hwnd = match handle.events.recv_blocking() {
        Ok(OmnibarEvent::Ready { hwnd }) => hwnd,
        Ok(OmnibarEvent::Failed(err)) => {
            log_island(&format!("omnibar init failed: {err}"));
            return;
        }
        Ok(ev) => {
            log_island(&format!("omnibar unexpected startup event {ev:?}"));
            return;
        }
        Err(e) => {
            log_island(&format!("omnibar event channel closed ({e})"));
            return;
        }
    };

    log_island(&format!("omnibar ready hwnd=0x{hwnd:x}"));
    GPUI_OMNIBAR_HWND.store(hwnd, Ordering::Release);
    let host_cmd_tx = handle.sender();
    let _ = OMNIBAR_CMD.set(host_cmd_tx.clone());

    let (opener, opens_rx) = bridge::open_channel();
    let _ = OMNIBAR_OPENER.set(opener);

    let (bridge_cmd_tx, bridge_cmd_rx) = async_channel::unbounded();
    let (bridge_ev_tx, bridge_ev_rx) = async_channel::unbounded();
    bridge::start_bridge(port, token, bridge_cmd_tx, bridge_ev_rx, opens_rx);

    tauri::async_runtime::spawn(async move {
        let mut goal_jumps: Vec<view::JumpTarget> = Vec::new();
        let mut session_jumps: Vec<view::JumpTarget> = Vec::new();
        let map_sug = |s: bridge::Suggestion| view::Suggestion { label: s.label, hint: s.hint, insert: s.insert };
        let map_mod = |m: bridge::ModelOption| view::ModelOption { id: m.id, label: m.label };

        while let Ok(cmd) = bridge_cmd_rx.recv().await {
            match cmd {
                bridge::OmnibarCommand::Open { prefill } => {
                    if let Some(text) = prefill {
                        let _ = host_cmd_tx.send(OmnibarCommand::AddText(text)).await;
                    }
                    let _ = host_cmd_tx.send(OmnibarCommand::Focus).await;
                }
                bridge::OmnibarCommand::Prefill(text) => {
                    let _ = host_cmd_tx.send(OmnibarCommand::AddText(text)).await;
                }
                bridge::OmnibarCommand::SetSources(s) => {
                    let src = view::Sources {
                        links: s.links,
                        services: s.services,
                        files: s.files,
                        link_files: Default::default(),
                        commands: s.commands.into_iter().map(map_sug).collect(),
                        skills: s.skills.into_iter().map(map_sug).collect(),
                    };
                    let _ = host_cmd_tx.send(OmnibarCommand::SetSources(src)).await;
                }
                bridge::OmnibarCommand::SetProjects(p) => {
                    let _ = host_cmd_tx.send(OmnibarCommand::SetProjects(p)).await;
                }
                bridge::OmnibarCommand::SetLinkFiles { link, files } => {
                    let _ = host_cmd_tx.send(OmnibarCommand::SetLinkFiles { link, files }).await;
                }
                bridge::OmnibarCommand::SetModels(m) => {
                    let _ = host_cmd_tx
                        .send(OmnibarCommand::SetModels {
                            claude: m.claude.into_iter().map(map_mod).collect(),
                            agy: m.agy.into_iter().map(map_mod).collect(),
                        })
                        .await;
                }
                bridge::OmnibarCommand::SetEngineState(e) => {
                    let eng = if e.engine.eq_ignore_ascii_case("agy") {
                        view::Engine::Agy
                    } else {
                        view::Engine::Claude
                    };
                    let _ = host_cmd_tx
                        .send(OmnibarCommand::SetEngineState {
                            engine: eng,
                            claude_model: e.claude_model,
                            agy_model: e.agy_model,
                        })
                        .await;
                }
                bridge::OmnibarCommand::SetGoals(goals) => {
                    goal_jumps = goals
                        .into_iter()
                        .map(|g| view::JumpTarget {
                            kind: view::JumpKind::Goal,
                            id: g.id.to_string(),
                            title: g.title,
                            status: Some(g.status),
                            project: g.project,
                        })
                        .collect();
                    let mut all = goal_jumps.clone();
                    all.extend(session_jumps.iter().cloned());
                    let _ = host_cmd_tx.send(OmnibarCommand::SetJumpTargets(all)).await;
                }
                bridge::OmnibarCommand::SetSessions(sessions) => {
                    session_jumps = sessions
                        .into_iter()
                        .map(|s| view::JumpTarget {
                            kind: view::JumpKind::Session,
                            id: s.id,
                            title: s.title,
                            status: Some(s.status),
                            project: s.project,
                        })
                        .collect();
                    let mut all = goal_jumps.clone();
                    all.extend(session_jumps.iter().cloned());
                    let _ = host_cmd_tx.send(OmnibarCommand::SetJumpTargets(all)).await;
                }
                bridge::OmnibarCommand::Submitted { .. } | bridge::OmnibarCommand::FollowUpSent { .. } => {
                    let _ = host_cmd_tx.send(OmnibarCommand::Submitted).await;
                    let _ = host_cmd_tx.send(OmnibarCommand::Hide).await;
                }
                bridge::OmnibarCommand::Note(text) => {
                    let _ = host_cmd_tx
                        .send(OmnibarCommand::Toast {
                            kind: view::ToastKind::Success,
                            text,
                        })
                        .await;
                }
                bridge::OmnibarCommand::Error(text) => {
                    let _ = host_cmd_tx.send(OmnibarCommand::SubmitFailed(text)).await;
                }
                bridge::OmnibarCommand::Dictation(phase) => {
                    let d = match phase {
                        bridge::DictationPhase::Idle => view::Dictation::Off,
                        bridge::DictationPhase::Listening => view::Dictation::Recording,
                        bridge::DictationPhase::Transcribing => view::Dictation::Transcribing,
                    };
                    let _ = host_cmd_tx.send(OmnibarCommand::SetDictation(d)).await;
                }
                bridge::OmnibarCommand::DictationLevel(_) => {}
                bridge::OmnibarCommand::DictationText(text) => {
                    let _ = host_cmd_tx.send(OmnibarCommand::DictationResult(text)).await;
                }
            }
        }
    });

    let host_events = handle.events;
    tauri::async_runtime::spawn(async move {
        let engine_str = |e: view::Engine| match e {
            view::Engine::Claude => "claude".to_string(),
            view::Engine::Agy => "agy".to_string(),
        };
        while let Ok(ev) = host_events.recv().await {
            let mapped = match ev {
                OmnibarEvent::VisibilityChanged(true) => Some(bridge::OmnibarEvent::Opened),
                OmnibarEvent::VisibilityChanged(false) => Some(bridge::OmnibarEvent::Closed),
                OmnibarEvent::Ready { .. }
                | OmnibarEvent::Failed(_)
                | OmnibarEvent::Exited
                | OmnibarEvent::ImagePasted { .. }
                | OmnibarEvent::Close => None,
                OmnibarEvent::Submit { text, project, engine, .. } => {
                    // parse_reminder accepts any text (no date means today), so only an explicit /remind is a
                    // reminder; everything else starts an agent.
                    let reminder = island_gpui::omnibar_model::is_remind_command(&text)
                        .then(|| island_gpui::omnibar_model::parse_reminder(&text, local_now_utc()))
                        .flatten();
                    if let Some(r) = reminder {
                        Some(bridge::OmnibarEvent::Remind { title: r.title, due: r.due, due_time: r.due_time })
                    } else {
                        Some(bridge::OmnibarEvent::Submit {
                            prompt: text,
                            engine: Some(engine_str(engine)),
                            project,
                        })
                    }
                }
                OmnibarEvent::EngineChanged(e) => Some(bridge::OmnibarEvent::SetEngine(engine_str(e))),
                OmnibarEvent::ModelChanged { engine, model } => {
                    Some(bridge::OmnibarEvent::SetModel { engine: engine_str(engine), model })
                }
                OmnibarEvent::ReloadProjects => Some(bridge::OmnibarEvent::Refresh),
                OmnibarEvent::NeedLinkFiles(link) => Some(bridge::OmnibarEvent::NeedLinkFiles { link }),
                OmnibarEvent::DictationToggle => Some(bridge::OmnibarEvent::DictationToggle),
                OmnibarEvent::DictationStop => Some(bridge::OmnibarEvent::DictationStop),
                OmnibarEvent::DictationCancel => Some(bridge::OmnibarEvent::DictationCancel),
                OmnibarEvent::Jump(target) => {
                    if OPS_CMD.get().is_some() {
                        match target.kind {
                            view::JumpKind::Session => open_drawer(&app, DrawerTarget::Session(target.id)),
                            view::JumpKind::Goal => open_drawer(&app, DrawerTarget::Goal(target.id)),
                        }
                    } else {
                        // Raise Relie while the omnibar still owns the foreground (Windows refuses
                        // SetForegroundWindow once focus went back to another app), then hide the omnibar.
                        let existed = app.get_webview_window("main").is_some();
                        show(&app);
                        let kind = match target.kind {
                            view::JumpKind::Goal => "goal",
                            view::JumpKind::Session => "session",
                        };
                        let token = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_millis())
                            .unwrap_or_default();
                        let detail = serde_json::json!({ "kind": kind, "id": target.id, "token": token.to_string() });
                        let script = format!("window.dispatchEvent(new CustomEvent('relie:jump', {{ detail: {detail} }}))");
                        if let Some(w) = app.get_webview_window("main") {
                            let _ = w.eval(&script);
                        }
                        if !existed {
                            // A freshly created window is still loading: repeat until the page listens (it ignores
                            // a token it already handled).
                            let app2 = app.clone();
                            tauri::async_runtime::spawn(async move {
                                for _ in 0..16 {
                                    tokio::time::sleep(Duration::from_millis(500)).await;
                                    if let Some(w) = app2.get_webview_window("main") {
                                        let _ = w.eval(&script);
                                    }
                                }
                            });
                        }
                    }
                    if let Some(tx) = OMNIBAR_CMD.get() {
                        let _ = tx.try_send(OmnibarCommand::Hide);
                    }
                    None
                }
            };
            if let Some(out) = mapped {
                if bridge_ev_tx.send(out).await.is_err() {
                    break;
                }
            }
        }
    });
}

fn start_ops(app: AppHandle, port: u16, token: String, handle: island_gpui::OpsHandle) -> bool {
    use island_gpui::{OpsCommand, OpsEvent};
    use ops_bridge as bridge;

    let hwnd = match handle.events.recv_blocking() {
        Ok(OpsEvent::Ready { hwnd }) => hwnd,
        Ok(OpsEvent::Failed(err)) => {
            log_island(&format!("ops init failed: {err}"));
            return false;
        }
        Ok(ev) => {
            log_island(&format!("ops unexpected startup event {ev:?}"));
            return false;
        }
        Err(e) => {
            log_island(&format!("ops event channel closed ({e})"));
            return false;
        }
    };

    log_island(&format!("ops ready hwnd=0x{hwnd:x}"));
    GPUI_OPS_HWND.store(hwnd, Ordering::Release);
    let host_cmd_tx = handle.sender();
    let _ = OPS_CMD.set(host_cmd_tx.clone());

    let (bridge_cmd_tx, bridge_cmd_rx) = async_channel::unbounded();
    let (bridge_ev_tx, bridge_ev_rx) = async_channel::unbounded();
    bridge::start_bridge(port, token, bridge_cmd_tx, bridge_ev_rx);

    tauri::async_runtime::spawn(async move {
        let mut radar = bridge::OpsRadarState::default();
        while let Ok(cmd) = bridge_cmd_rx.recv().await {
            if radar.apply(cmd) {
                let data = radar.build_ops_data();
                if host_cmd_tx
                    .send(OpsCommand::SetData {
                        bodies: data.bodies,
                        sectors: data.sectors,
                        unsorted_count: data.unsorted_count,
                        any_running: data.any_running,
                    })
                    .await
                    .is_err()
                {
                    break;
                }
            }
        }
    });

    let host_events = handle.events;
    tauri::async_runtime::spawn(async move {
        while let Ok(ev) = host_events.recv().await {
            match ev {
                OpsEvent::VisibilityChanged(visible) => {
                    let mapped = if visible {
                        bridge::OpsEvent::Opened
                    } else {
                        bridge::OpsEvent::Closed
                    };
                    if bridge_ev_tx.send(mapped).await.is_err() {
                        break;
                    }
                }
                OpsEvent::OpenSession(id) => {
                    open_drawer(&app, DrawerTarget::Session(id));
                }
                OpsEvent::SelectGoal(id) => {
                    open_drawer(&app, DrawerTarget::from_ops_selection(id));
                }
                OpsEvent::ClickIntake => {
                    open_drawer(&app, DrawerTarget::Tab("projects".into()));
                }
                OpsEvent::OpenDrawer => {
                    open_drawer(&app, DrawerTarget::Default);
                }
                OpsEvent::Ready { .. }
                | OpsEvent::Failed(_)
                | OpsEvent::Exited
                | OpsEvent::FocusSector(_)
                | OpsEvent::HoverChanged { .. } => {}
            }
        }
    });

    true
}

fn main() {
    tauri::Builder::default()
        // a second launch just brings the window back: one server per workspace
        .plugin(tauri_plugin_single_instance::init(|app, _, _| show(app)))
        .plugin(tauri_plugin_autostart::init(tauri_plugin_autostart::MacosLauncher::LaunchAgent, None))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .invoke_handler(tauri::generate_handler![open_omnibar])
        .setup(|app| {
            point_at_bundle(app.handle())?;
            let (port, token, server) = tauri::async_runtime::block_on(relie_server::start());
            let _ = SERVER_INFO.set((port, token.clone()));
            tauri::async_runtime::spawn(server);

            // Floating Robot Face overlay + Omnibar + 2D Ops main window: prefer native GPUI windows
            // (DX11) on a shared loop, fall back to WebView2 if GPUI fails.
            let mut use_webview_island = true;
            let mut use_webview_main = true;
            match island_gpui::spawn_shared(
                island_gpui::IslandOptions { start_visible: true },
                island_gpui::OmnibarOptions::default(),
                island_gpui::OpsOptions {
                    start_visible: true,
                    width: 1440.0,
                    height: 900.0,
                },
            ) {
                Ok((handle, omnibar_handle, ops_handle)) => {
                    match handle.events.recv_blocking() {
                        Ok(island_gpui::IslandEvent::Ready { hwnd }) => {
                            log_island(&format!("ready hwnd=0x{hwnd:x}"));
                            GPUI_ISLAND_HWND.store(hwnd, Ordering::Release);
                            let cmd_tx = handle.sender();
                            let _ = ISLAND_CMD.set(cmd_tx.clone());
                            let (ptt_tx, ptt_rx) = async_channel::unbounded();
                            let _ = ISLAND_PTT.set(ptt_tx);
                            island_bridge::start_bridge(
                                port,
                                token.clone(),
                                cmd_tx,
                                handle.events,
                                ptt_rx,
                                &GPUI_ISLAND_HWND,
                            );
                            use_webview_island = false;
                        }
                        Ok(island_gpui::IslandEvent::Failed(err)) => {
                            log_island(&format!("init failed, falling back to WebView2: {err}"));
                        }
                        Ok(ev) => {
                            log_island(&format!("unexpected startup event {ev:?}, falling back to WebView2"));
                        }
                        Err(e) => {
                            log_island(&format!("event channel closed ({e}), falling back to WebView2"));
                        }
                    }
                    start_omnibar(app.handle().clone(), port, token.clone(), omnibar_handle);
                    if start_ops(app.handle().clone(), port, token.clone(), ops_handle) {
                        use_webview_main = false;
                    }
                }
                Err(e) => {
                    log_island(&format!("spawn failed, falling back to WebView2: {e}"));
                }
            }

            if use_webview_main {
                create_main_window(app.handle())?;
            }

            if use_webview_island {
                let island_url = format!("http://127.0.0.1:{port}/api/auth?t={token}&next=/island").parse().expect("island url");
                const ISLAND_W: f64 = 84.0;
                const ISLAND_H: f64 = 80.0;
                let island_w = WebviewWindowBuilder::new(app, "island", WebviewUrl::External(island_url))
                    .title("Relie Island")
                    .additional_browser_args(BROWSER_ARGS)
                    .decorations(false)
                    .transparent(true)
                    .shadow(false)
                    .background_color(tauri::window::Color(0, 0, 0, 0))
                    .always_on_top(true)
                    .skip_taskbar(true)
                    .resizable(false)
                    .focused(false)
                    .inner_size(ISLAND_W, ISLAND_H)
                    .on_document_title_changed(|window, title| {
                        let Some(dims) = title.strip_prefix("Relie Island|") else { return; };
                        let Some((ws, hs)) = dims.split_once('x') else { return; };
                        let (Ok(w), Ok(h)) = (ws.parse::<f64>(), hs.parse::<f64>()) else { return; };
                        let w = w.clamp(72.0, 360.0);
                        let h = h.clamp(72.0, 520.0);
                        resize_island_anchored(&window, w, h);
                    })
                    .build()?;
                if let Ok(Some(mon)) = island_w.primary_monitor() {
                    let scale = mon.scale_factor();
                    let wa = mon.work_area();
                    let work_right = (wa.position.x + wa.size.width as i32) as f64 / scale;
                    let work_bottom = (wa.position.y + wa.size.height as i32) as f64 / scale;
                    let x = (work_right - ISLAND_W).max(12.0);
                    let y = (work_bottom - ISLAND_H).max(12.0);
                    let _ = island_w.set_position(tauri::LogicalPosition::new(x, y));
                }
                exclude_from_capture(&island_w);
            }

            sync_overlays_topmost(app.handle(), true);
            spawn_topmost_monitor(app.handle().clone());

            tray(app.handle())?;
            // Another app may already own the combo: Relie still runs, and the in-page handler covers Ctrl+Alt+S
            // while Relie is focused.
            if let Err(e) = app.global_shortcut().on_shortcut(PTT_SHORTCUT, |app, _, e| ptt(app, e.state)) {
                eprintln!("push-to-talk hotkey {PTT_SHORTCUT} not registered: {e}");
            }
            if let Err(e) = app.global_shortcut().on_shortcut(OMNIBAR_SHORTCUT, |_, _, e| {
                if e.state == ShortcutState::Pressed {
                    toggle_omnibar();
                }
            }) {
                eprintln!("omnibar hotkey {OMNIBAR_SHORTCUT} not registered: {e}");
            }
            Ok(())
        })
        // Closing `main` unloads its WebView2 process while Relie (server, island, omnibar, tray) stays running;
        // Quit is in the tray menu.
        .on_window_event(|w, e| {
            let label = w.label();
            if label != "main" && label != "drawer" {
                return;
            }
            match e {
                WindowEvent::CloseRequested { api, .. } if label == "drawer" => {
                    api.prevent_close();
                    let _ = w.hide();
                    if let Some(wv) = w.app_handle().get_webview_window(label) {
                        set_idle(&wv, true);
                    }
                }
                // Minimized, or restored from the taskbar (which doesn't go through show()).
                WindowEvent::Resized(_) => {
                    if let Some(wv) = w.app_handle().get_webview_window(label) {
                        let minimized = wv.is_minimized().unwrap_or(false);
                        let visible = wv.is_visible().unwrap_or(true);
                        set_idle(&wv, minimized || !visible);
                    }
                    sync_overlays_topmost(w.app_handle(), false);
                }
                WindowEvent::Focused(true) => {
                    sync_overlays_topmost(w.app_handle(), false);
                }
                _ => {}
            }
        })
        .build(tauri::generate_context!())
        .expect("build Relie")
        .run(|_app_handle, event| {
            if let tauri::RunEvent::ExitRequested { api, code, .. } = event {
                if code.is_none() {
                    api.prevent_exit();
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::DrawerTarget;

    #[test]
    fn drawer_target_routes_goals_sessions_and_tabs() {
        assert_eq!(DrawerTarget::Default.path(), "/drawer");
        assert_eq!(DrawerTarget::Tab("projects".into()).path(), "/drawer?tab=projects");
        assert_eq!(DrawerTarget::Session("sess-123".into()).path(), "/drawer?session=sess-123");
        assert_eq!(DrawerTarget::Goal("58".into()).path(), "/drawer?goal=58");
    }

    #[test]
    fn ops_selection_routes_goal_ids_to_goal_view() {
        assert_eq!(
            DrawerTarget::from_ops_selection("goal-58".into()),
            DrawerTarget::Goal("58".into())
        );
        assert_eq!(
            DrawerTarget::from_ops_selection("sess-42".into()),
            DrawerTarget::Session("sess-42".into())
        );
    }
}
