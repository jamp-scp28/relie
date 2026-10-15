//! Work clock: clock in, work in blocks (50 min by default) and take an active pause (7 min) between them.
//! The server owns the timer (state is the open row of work_blocks), so the UI and Telegram stay in sync and a
//! restart doesn't lose it. When a block ends: pause prompt → Start / +10 min / Skip. A prompt ignored for 10 min
//! counts as a missed pause and the next block starts quietly; a pause ends by itself when its time is up.
use super::{emit, AppState, Error, Result};
use crate::domain::clock::{tick_for, Tick};
use crate::domain::settings::Settings;
use crate::infra::{db, telegram_bot};
use chrono::{Local, TimeZone};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::time::Duration;

/// Applies the automatic step; returns the event name for the UI when something happened.
fn tick(c: &Connection, now: i64, cfg: &Settings) -> rusqlite::Result<Option<&'static str>> {
    let b = db::open_block(c)?;
    Ok(match (tick_for(b.as_ref(), now, cfg.grace_min), b) {
        (Tick::PromptPause, Some(b)) => {
            db::set_prompted(c, b.id, Some(now))?;
            Some("pause_due")
        }
        (Tick::Missed, Some(b)) => {
            db::no_pause(c, &b, now, "missed")?;
            Some("missed")
        }
        (Tick::PauseOver, Some(b)) => {
            db::end_block(c, b.id, now, "done")?;
            db::begin_block(c, "work", &b.note, b.base_min, b.base_min, now)?;
            Some("pause_over")
        }
        _ => None,
    })
}

/// A user action: in (note, minutes), out, pause (start it now), snooze (+10 min), skip, back (pause is over).
fn act(c: &Connection, action: &str, note: &str, minutes: Option<i64>, now: i64, cfg: &Settings) -> Result<()> {
    let b = db::open_block(c).map_err(super::e500)?;
    let r = match (action, &b) {
        ("in", _) => {
            let min = minutes.unwrap_or(cfg.work_min);
            if !(5..=240).contains(&min) {
                return Err(Error::Bad("A work block is 5 to 240 minutes".into()));
            }
            if let Some(b) = &b {
                db::end_block(c, b.id, now, "out").map_err(super::e500)?;
            }
            db::begin_block(c, "work", note.trim(), min, min, now)
        }
        ("out", Some(b)) => db::end_block(c, b.id, now, "out"),
        ("pause", Some(b)) if b.kind == "work" => {
            db::end_block(c, b.id, now, "done").and_then(|_| db::begin_block(c, "pause", &b.note, cfg.pause_min, b.base_min, now))
        }
        // 10 more minutes from now (never shortens a block that isn't due yet)
        ("snooze", Some(b)) if b.kind == "work" => db::set_planned(c, b.id, b.planned_min.max((now - b.started_at + 59) / 60 + cfg.snooze_min))
            .and_then(|_| db::set_prompted(c, b.id, None)),
        ("skip", Some(b)) if b.kind == "work" => db::no_pause(c, b, now, "skipped"),
        ("back", Some(b)) if b.kind == "pause" => {
            db::end_block(c, b.id, now, "done").and_then(|_| db::begin_block(c, "work", &b.note, b.base_min, b.base_min, now))
        }
        ("pause" | "snooze" | "skip", Some(_)) => return Err(Error::Conflict("You're already on a pause".into())),
        ("back", Some(_)) => return Err(Error::Conflict("You're not on a pause".into())),
        ("out" | "pause" | "snooze" | "skip" | "back", None) => return Err(Error::Conflict("You're not clocked in".into())),
        _ => return Err(Error::Bad(format!("Unknown clock action '{action}'"))),
    };
    r.map_err(super::e500)
}

fn hhmm(t: i64) -> String {
    Local.timestamp_opt(t, 0).single().map(|d| d.format("%H:%M").to_string()).unwrap_or_default()
}

/// Today's local midnight, unix seconds.
pub fn midnight() -> i64 {
    Local::now().date_naive().and_hms_opt(0, 0, 0).and_then(|d| d.and_local_timezone(Local).earliest()).map_or(0, |d| d.timestamp())
}

/// Current block + today's totals, for GET /clock and the "clock" event.
fn state(c: &Connection, now: i64, cfg: &Settings) -> rusqlite::Result<Value> {
    let (worked, pauses, skipped, missed) = db::totals_since(c, midnight(), now)?;
    let today = json!({ "workedMin": worked / 60, "pauses": pauses, "skipped": skipped, "missed": missed });
    Ok(match db::open_block(c)? {
        None => json!({ "status": "off", "today": today }),
        Some(b) => json!({
            "status": b.kind, "note": b.note, "startedAt": b.started_at, "endsAt": b.ends_at(),
            "prompted": b.prompted_at.is_some(), "baseMin": b.base_min, "pauseMin": cfg.pause_min, "today": today,
        }),
    })
}

/// One line for Telegram.
pub fn describe(v: &Value) -> String {
    let t = &v["today"];
    let (worked, pauses) = (t["workedMin"].as_i64().unwrap_or(0), t["pauses"].as_i64().unwrap_or(0));
    let today = format!("today {}h {:02}m, {pauses} pause{}", worked / 60, worked % 60, if pauses == 1 { "" } else { "s" });
    let note = v["note"].as_str().filter(|n| !n.is_empty()).map(|n| format!(" on {n}")).unwrap_or_default();
    let ends = hhmm(v["endsAt"].as_i64().unwrap_or(0));
    match v["status"].as_str() {
        Some("work") if v["prompted"] == true => format!("☕ Pause due{note} · {today}"),
        Some("work") => format!("⏱ Working{note} · pause at {ends} · {today}"),
        Some("pause") => format!("🚶 On a pause until {ends} · {today}"),
        _ => format!("Not clocked in · {today}"),
    }
}

fn notify(s: &AppState, event: Option<&str>) -> Value {
    let st = get(s);
    emit(s, json!({ "type": "clock", "clock": st, "event": event }));
    st
}

/// Runs a user action from the UI or Telegram; returns the new state.
pub fn apply(s: &AppState, action: &str, note: &str, minutes: Option<i64>) -> Result<Value> {
    let cfg = s.settings.read().unwrap().clone();
    act(&s.db.lock().unwrap(), action, note, minutes, Local::now().timestamp(), &cfg)?;
    Ok(notify(s, Some(action)))
}

pub fn get(s: &AppState) -> Value {
    let cfg = s.settings.read().unwrap().clone();
    state(&s.db.lock().unwrap(), Local::now().timestamp(), &cfg).unwrap_or_else(|e| json!({ "status": "off", "error": e.to_string() }))
}

/// Every 20 s: prompt pauses, count ignored ones as missed, end pauses. Telegram gets the prompt with buttons.
pub fn start_clock(s: AppState) {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(Duration::from_secs(20));
        loop {
            every.tick().await;
            let cfg = s.settings.read().unwrap().clone();
            let event = tick(&s.db.lock().unwrap(), Local::now().timestamp(), &cfg);
            let Ok(Some(event)) = event else { continue };
            let st = notify(&s, Some(event));
            println!("[relie] clock: {event}");
            let ws = s.ws.clone();
            match event {
                "pause_due" => {
                    let text = format!(
                        "☕ Pause time{}. Stand up, drink water, look away from the screen for a few minutes.",
                        st["note"].as_str().filter(|n| !n.is_empty()).map(|n| format!(" ({n})")).unwrap_or_default()
                    );
                    let buttons = [("Start pause", "clock:pause"), ("+10 min", "clock:snooze"), ("Skip", "clock:skip")];
                    tokio::spawn(async move { telegram_bot::push(&ws, &text, &buttons, false).await });
                }
                "pause_over" => {
                    let text = format!("💪 Back to work · next pause at {}", hhmm(st["endsAt"].as_i64().unwrap_or(0)));
                    tokio::spawn(async move { telegram_bot::push(&ws, &text, &[], true).await });
                }
                _ => {} // a missed pause stays quiet
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Connection {
        let ws = std::env::temp_dir().join(format!("relie-clock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(&ws).unwrap();
        crate::infra::db::open(&ws).unwrap()
    }

    fn status(c: &Connection) -> (String, bool) {
        let b = db::open_block(c).unwrap().unwrap();
        (b.kind, b.prompted_at.is_some())
    }

    #[test]
    fn work_pause_cycle() {
        let c = db();
        let d = Settings::default();
        let t0 = 1_000_000;
        assert!(act(&c, "pause", "", None, t0, &d).is_err()); // not clocked in
        act(&c, "in", "ads audit", Some(50), t0, &d).unwrap();
        act(&c, "snooze", "", None, t0 + 60, &d).unwrap();
        assert_eq!(db::open_block(&c).unwrap().unwrap().planned_min, 50);
        assert_eq!(tick(&c, t0 + 49 * 60, &d).unwrap(), None);
        assert_eq!(tick(&c, t0 + 50 * 60, &d).unwrap(), Some("pause_due"));
        assert_eq!(tick(&c, t0 + 51 * 60, &d).unwrap(), None); // prompted once
        // +10 min re-arms the prompt 10 min from now
        act(&c, "snooze", "", None, t0 + 52 * 60, &d).unwrap();
        assert_eq!(status(&c), ("work".into(), false));
        assert_eq!(tick(&c, t0 + 61 * 60, &d).unwrap(), None);
        assert_eq!(tick(&c, t0 + 62 * 60, &d).unwrap(), Some("pause_due"));
        act(&c, "pause", "", None, t0 + 63 * 60, &d).unwrap();
        assert!(act(&c, "skip", "", None, t0 + 63 * 60, &d).is_err());
        assert_eq!(tick(&c, t0 + 70 * 60, &d).unwrap(), Some("pause_over")); // 7 min
        let b = db::open_block(&c).unwrap().unwrap();
        assert_eq!((b.kind.as_str(), b.note.as_str(), b.planned_min), ("work", "ads audit", 50)); // base length, not the snoozed one
        // an ignored prompt becomes a missed pause after 10 min and work goes on
        assert_eq!(tick(&c, t0 + 120 * 60, &d).unwrap(), Some("pause_due"));
        assert_eq!(tick(&c, t0 + 130 * 60, &d).unwrap(), Some("missed"));
        assert_eq!(status(&c), ("work".into(), false));
        act(&c, "skip", "", None, t0 + 140 * 60, &d).unwrap();
        act(&c, "out", "", None, t0 + 150 * 60, &d).unwrap();
        assert_eq!(state(&c, t0 + 150 * 60, &d).unwrap()["status"], "off");
        assert!(db::open_block(&c).unwrap().is_none());
        let n = |sql: &str| c.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(n("SELECT COUNT(*) FROM work_blocks WHERE outcome = 'missed'"), 1);
        assert_eq!(n("SELECT COUNT(*) FROM work_blocks WHERE outcome = 'skipped'"), 1);
        assert_eq!(n("SELECT SUM(ended_at - started_at) / 60 FROM work_blocks WHERE kind = 'work'"), 150 - 7);
    }
}
