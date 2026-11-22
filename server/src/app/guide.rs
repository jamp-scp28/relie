//! Guided walkthrough overlay state and NŪS-style 3-stage fading guidance (full -> ring -> solo).
use super::{emit, screen::Rect, AppState};
use crate::infra::db;
use serde::Serialize;
use serde_json::{json, Value};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Mutex, OnceLock,
};
use std::time::Duration;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveGuide {
    pub step_key: String,
    pub caption: String,
    pub detail: String,
    pub rect: Rect,
    pub step: usize,
    pub total: usize,
    /// 0 = full click beacon + bubble + Keep/Skip, 1 = subtle ripple hint, 2 = solo (suppressed unless forced)
    pub level: i64,
    pub force: bool,
}

static ACTIVE: OnceLock<Mutex<Option<ActiveGuide>>> = OnceLock::new();
static GUIDE_GEN: AtomicU64 = AtomicU64::new(0);

fn slot() -> &'static Mutex<Option<ActiveGuide>> {
    ACTIVE.get_or_init(|| Mutex::new(None))
}

pub fn current() -> Option<ActiveGuide> {
    slot().lock().unwrap().clone()
}

fn spawn_dismiss_watcher(state: AppState, gen: u64, rect: Rect) {
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        return;
    };
    handle.spawn(async move {
        #[cfg(windows)]
        let (mut prev_esc, mut prev_lbtn) = {
            use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
            unsafe {
                (
                    (GetAsyncKeyState(0x1B) as u16 & 0x8000) != 0,
                    (GetAsyncKeyState(0x01) as u16 & 0x8000) != 0,
                )
            }
        };

        // Auto-dismiss after 25s if untouched so an overlay never stays stuck on screen.
        const MAX_TICKS: u32 = 416;
        for _ in 0..MAX_TICKS {
            tokio::time::sleep(Duration::from_millis(60)).await;
            if GUIDE_GEN.load(Ordering::Acquire) != gen || current().is_none() {
                return;
            }
            #[cfg(windows)]
            {
                use windows_sys::Win32::Foundation::POINT;
                use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
                use windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos;

                let esc_down = unsafe { (GetAsyncKeyState(0x1B) as u16 & 0x8000) != 0 };
                let lbtn_down = unsafe { (GetAsyncKeyState(0x01) as u16 & 0x8000) != 0 };

                if esc_down && !prev_esc {
                    if GUIDE_GEN.load(Ordering::Acquire) == gen {
                        clear(&state);
                    }
                    return;
                }

                if lbtn_down && !prev_lbtn {
                    let mut pt = POINT { x: 0, y: 0 };
                    let got_pos = unsafe { GetCursorPos(&mut pt) != 0 };
                    if got_pos {
                        let pad = 32;
                        let in_rect = pt.x >= rect.x - pad
                            && pt.x <= rect.x + rect.width + pad
                            && pt.y >= rect.y - pad
                            && pt.y <= rect.y + rect.height + pad;
                        let cx = rect.x + rect.width / 2;
                        let cy = rect.y + rect.height / 2;
                        let near_center = (pt.x - cx).abs() <= 48 && (pt.y - cy).abs() <= 48;
                        if in_rect || near_center {
                            tokio::time::sleep(Duration::from_millis(180)).await;
                            if GUIDE_GEN.load(Ordering::Acquire) == gen {
                                clear(&state);
                            }
                            return;
                        }
                    }
                }
                prev_esc = esc_down;
                prev_lbtn = lbtn_down;
            }
        }
        if GUIDE_GEN.load(Ordering::Acquire) == gen && current().is_some() {
            clear(&state);
        }
    });
}

pub fn show(
    s: &AppState,
    step_key: &str,
    caption: &str,
    detail: &str,
    rect: Rect,
    step: usize,
    total: usize,
    force: bool,
) -> ActiveGuide {
    let level = {
        let c = s.db.lock().unwrap();
        db::get_guide_level(&c, step_key).unwrap_or(0)
    };
    let guide = ActiveGuide {
        step_key: step_key.to_string(),
        caption: caption.to_string(),
        detail: detail.to_string(),
        rect: rect.clone(),
        step: step.max(1),
        total: total.max(1),
        level,
        force,
    };
    let gen = GUIDE_GEN.fetch_add(1, Ordering::AcqRel) + 1;
    *slot().lock().unwrap() = Some(guide.clone());
    emit(s, json!({ "type": "guide", "guide": guide }));
    if guide.level < 2 || guide.force {
        spawn_dismiss_watcher(s.clone(), gen, rect);
    }
    guide
}

pub fn clear(s: &AppState) {
    GUIDE_GEN.fetch_add(1, Ordering::AcqRel);
    *slot().lock().unwrap() = None;
    emit(s, json!({ "type": "guide", "guide": Value::Null }));
}

pub fn feedback(s: &AppState, keep: bool) -> Option<i64> {
    GUIDE_GEN.fetch_add(1, Ordering::AcqRel);
    let active = slot().lock().unwrap().take()?;
    let now = chrono::Utc::now().to_rfc3339();
    let next_level = {
        let c = s.db.lock().unwrap();
        db::record_guide_feedback(&c, &active.step_key, keep, &now).unwrap_or(0)
    };
    emit(
        s,
        json!({
            "type": "guide",
            "guide": Value::Null,
            "lastStepKey": active.step_key,
            "nextLevel": next_level,
            "kept": keep,
        }),
    );
    Some(next_level)
}
