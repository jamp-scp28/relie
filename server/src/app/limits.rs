//! Usage limits: what's left of each engine's plan quota, and holding turns whose model's pool is empty
//! (instead of starting agents that just fail with a 429).
//!
//! - claude: recorded from the rate-limit events in every turn's ACP stream (`record_claude`), plus failed turns.
//! - agy: polled with `agy -p /usage --output-format json` every 10 min (`start_limits`) and before an agy turn
//!   when the last read is older than 5 min (`gate`).
//!
//! Rules (which window applies to which model, when it blocks) live in domain::limits.
use super::{e502, emit, AppState, Result};
use crate::domain::limits::{self, Pool};
use crate::domain::models::Model;
use crate::infra::{cli, db};
use serde_json::{json, Value};
use std::time::Duration;

/// How often agy's /usage is read in the background.
const POLL_EVERY: Duration = Duration::from_secs(10 * 60);
/// Before an agy turn, a read older than this is refreshed first.
const FRESH_SECS: i64 = 5 * 60;

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn iso(t: i64) -> Option<String> {
    chrono::DateTime::from_timestamp(t, 0).map(|d| d.to_rfc3339())
}

/// A turn that can't start yet: which window is empty and when it refills.
#[derive(Debug, Clone)]
pub struct Block {
    pub engine: String,
    pub pool: String,
    pub window: String,
    /// Unix seconds when turns may run again.
    pub until: i64,
}

impl Block {
    /// One line for the session log, e.g. "agy · Gemini 4 Argon weekly quota is used up; resumes 2026-11-21 15:24".
    pub fn message(&self) -> String {
        let pool = if self.pool == "all" { String::new() } else { format!(" {}", self.pool) };
        let when = chrono::DateTime::from_timestamp(self.until, 0)
            .map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string())
            .unwrap_or_default();
        format!("{}{pool} {} limit is used up; resumes {when}", self.engine, self.window)
    }

    pub fn to_json(&self) -> Value {
        json!({ "engine": self.engine, "pool": self.pool, "window": self.window, "until": iso(self.until), "message": self.message() })
    }
}

/// Records a claude `rate_limit_info` seen in a turn's stream. Emits `limits` when the window's status changed.
pub fn record_claude(s: &AppState, info: &Value) {
    let Some(p) = limits::parse_claude(info) else { return };
    let changed = {
        let c = s.db.lock().unwrap();
        let before = db::list_limits(&c).unwrap_or_default().into_iter().find(|(o, _)| o.engine == p.engine && o.pool == p.pool && o.window == p.window);
        if let Err(e) = db::upsert_limit(&c, &p, now()) {
            eprintln!("[relie] limits: {e}");
            return;
        }
        before.map_or(true, |(o, _)| o.status != p.status || o.resets_at != p.resets_at)
    };
    if changed {
        emit(s, json!({ "type": "limits" }));
    }
}

/// Reads agy's quota now and stores it. Concurrent callers share one run.
pub async fn poll_agy(s: &AppState) -> Result<()> {
    static RUNNING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let started = now();
    let _one = RUNNING.lock().await;
    // Someone else polled while this call waited: their read is as fresh as ours would be.
    if db::limits_checked_at(&s.db.lock().unwrap(), "agy").ok().flatten().is_some_and(|t| t >= started) {
        return Ok(());
    }
    let run = tokio::process::Command::new(cli::agy_bin())
        .args(["-p", "/usage", "--output-format", "json"])
        .envs(cli::NO_SELF_UPDATE)
        .creation_flags(crate::infra::os::NO_WINDOW)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .output();
    let out = tokio::time::timeout(Duration::from_secs(45), run)
        .await
        .map_err(|_| e502("agy /usage timed out"))?
        .map_err(|e| e502(format!("agy /usage: {e}")))?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    // The JSON is the last thing agy prints; anything before it is progress noise.
    let parsed = stdout.find('{').and_then(|i| serde_json::from_str::<Value>(&stdout[i..]).ok());
    let pools = parsed.as_ref().and_then(limits::parse_agy).ok_or_else(|| {
        let err = String::from_utf8_lossy(&out.stderr);
        e502(format!("agy /usage gave no quota data: {}", err.trim().chars().take(200).collect::<String>()))
    })?;
    db::replace_limits(&mut s.db.lock().unwrap(), "agy", &pools, now()).map_err(super::e500)?;
    emit(s, json!({ "type": "limits" }));
    Ok(())
}

/// Polls agy's quota every 10 minutes while Relie runs. Quietly does nothing if agy isn't installed.
pub fn start_limits(s: AppState) {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(POLL_EVERY);
        let mut warned = false;
        loop {
            every.tick().await;
            match poll_agy(&s).await {
                Ok(()) => warned = false,
                Err(e) if !warned => {
                    eprintln!("[relie] limits: {e}");
                    warned = true;
                }
                Err(_) => {}
            }
        }
    });
}

/// The empty window (if any) that keeps a turn on `engine`/`model` from starting now; the one refilling last wins.
pub fn blocking(rows: &[(Pool, i64)], engine: &str, model: Option<&str>, at: i64) -> Option<Block> {
    rows.iter()
        .filter(|(p, seen)| p.engine == engine && p.applies_to(model) && p.blocks(at, *seen))
        .max_by_key(|(p, seen)| p.free_at(*seen))
        .map(|(p, seen)| Block { engine: p.engine.clone(), pool: p.pool.clone(), window: p.window.clone(), until: p.free_at(*seen) })
}

async fn ensure_fresh(s: &AppState, engine: &str, model: Option<&str>) {
    if engine == "agy" && model.is_some() {
        let checked = db::limits_checked_at(&s.db.lock().unwrap(), "agy").ok().flatten();
        if checked.map_or(true, |t| now() - t > FRESH_SECS) {
            if let Err(e) = poll_agy(s).await {
                eprintln!("[relie] limits: {e}"); // no fresh data: decide on what's known
            }
        }
    }
}

/// Whether a turn on `engine` with `model` must wait. For agy, a stale read is refreshed first.
pub async fn gate(s: &AppState, engine: &str, model: Option<&str>) -> Option<Block> {
    ensure_fresh(s, engine, model).await;
    let rows = db::list_limits(&s.db.lock().unwrap()).unwrap_or_default();
    blocking(&rows, engine, model, now())
}

fn split_effort(id: &str) -> (&str, Option<&str>) {
    for sfx in ["-xhigh", "-high", "-medium", "-low"] {
        if let Some(base) = id.strip_suffix(sfx) {
            return (base, Some(sfx));
        }
    }
    (id, None)
}

/// Picks an unblocked fallback model from `models` when `preferred` is currently blocked by quota.
/// Returns `None` if `preferred` is not blocked or if no unblocked alternative exists.
/// Prefers healthy ("ok") pools over "warning" pools, preserves model-list family order, and matches
/// `preferred`'s effort suffix (or `-high`) when available.
pub fn fallback_for(rows: &[(Pool, i64)], models: &[Model], engine: &str, preferred: Option<&str>, at: i64) -> Option<String> {
    blocking(rows, engine, preferred, at)?;
    let want_effort = preferred.and_then(|p| split_effort(p).1);
    models
        .iter()
        .enumerate()
        .filter(|(_, m)| blocking(rows, engine, Some(&m.id), at).is_none())
        .min_by_key(|(idx, m)| {
            let warn = rows
                .iter()
                .any(|(p, _)| p.engine == engine && p.applies_to(Some(&m.id)) && p.status == "warning");
            let (fam, eff) = split_effort(&m.id);
            let fam_idx = models.iter().position(|x| split_effort(&x.id).0 == fam).unwrap_or(*idx);
            let eff_rank = match (want_effort, eff) {
                (Some(w), Some(e)) if w == e => 0,
                (_, Some("-high")) => 1,
                _ => 2,
            };
            (u8::from(warn), fam_idx, eff_rank, *idx)
        })
        .map(|(_, m)| m.id.clone())
}

/// Quota-aware model fallback for `engine` when `model` is blocked; refreshes stale agy limits first.
pub async fn fallback(s: &AppState, engine: &str, model: Option<&str>) -> Option<String> {
    ensure_fresh(s, engine, model).await;
    let rows = db::list_limits(&s.db.lock().unwrap()).unwrap_or_default();
    let models = super::models::for_engine(s, engine);
    fallback_for(&rows, &models, engine, model, now())
}

/// A turn failed: if it was a quota failure, remember it so the next turns wait instead of failing the same way.
pub async fn on_turn_error(s: &AppState, engine: &str, model: Option<&str>, err: &str) {
    let Some(window) = limits::limit_error(engine, err) else { return };
    if engine == "agy" {
        let _ = poll_agy(s).await; // the real numbers, if agy reports the pool empty
        let rows = db::list_limits(&s.db.lock().unwrap()).unwrap_or_default();
        if blocking(&rows, engine, model, now()).is_some() {
            return;
        }
        // Not empty per /usage (e.g. out of AI credits): hold the model's pool for a while.
        let Some(pool) = rows.iter().find(|(p, _)| p.engine == "agy" && p.applies_to(model)).map(|(p, _)| p.clone()) else { return };
        let hold = Pool { window: window.into(), remaining: None, status: "rejected".into(), resets_at: None, ..pool };
        let _ = db::upsert_limit(&s.db.lock().unwrap(), &hold, now());
    } else {
        let rows = db::list_limits(&s.db.lock().unwrap()).unwrap_or_default();
        if blocking(&rows, engine, model, now()).is_some() {
            return; // the stream's rate-limit event already said when it resets
        }
        let p = Pool { engine: engine.into(), pool: "all".into(), window: window.into(), remaining: Some(0.0), status: "rejected".into(), resets_at: None, models: vec![] };
        let _ = db::upsert_limit(&s.db.lock().unwrap(), &p, now());
    }
    emit(s, json!({ "type": "limits" }));
}

fn pool_json(p: &Pool, seen: i64, at: i64) -> Value {
    json!({
        "pool": p.pool,
        "window": p.window,
        "remaining": p.remaining,
        "status": p.status,
        "resetsAt": p.resets_at.and_then(iso),
        "models": p.models,
        "blocked": p.blocks(at, seen),
        "updatedAt": iso(seen),
    })
}

/// GET /api/limits: per engine, its windows, the configured model, whether that model is held now, and the lowest
/// window (for a one-chip badge).
pub fn status(s: &AppState) -> Result<Value> {
    let rows = db::list_limits(&s.db.lock().unwrap()).map_err(super::e500)?;
    let at = now();
    let mut engines = serde_json::Map::new();
    for engine in ["claude", "agy"] {
        let model = s.settings.read().unwrap().model_for(engine).map(String::from);
        let mine: Vec<&(Pool, i64)> = rows.iter().filter(|(p, _)| p.engine == engine).collect();
        let lowest = mine
            .iter()
            .filter(|(p, _)| p.remaining.is_some())
            .min_by(|a, b| a.0.remaining.partial_cmp(&b.0.remaining).unwrap_or(std::cmp::Ordering::Equal))
            .map(|(p, seen)| pool_json(p, *seen, at));
        let checked = if engine == "agy" {
            db::limits_checked_at(&s.db.lock().unwrap(), engine).ok().flatten()
        } else {
            mine.iter().map(|(_, seen)| *seen).max()
        };
        engines.insert(
            engine.into(),
            json!({
                "model": model,
                "blocked": blocking(&rows, engine, model.as_deref(), at).map(|b| b.to_json()),
                "lowest": lowest,
                "checkedAt": checked.and_then(iso),
                "pools": mine.iter().map(|(p, seen)| pool_json(p, *seen, at)).collect::<Vec<_>>(),
            }),
        );
    }
    Ok(json!({ "engines": engines }))
}

/// POST /api/limits/refresh: re-reads agy now, then answers like GET.
pub async fn refresh(s: &AppState) -> Result<Value> {
    poll_agy(s).await?;
    status(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pool(engine: &str, name: &str, status: &str, resets_at: Option<i64>, models: &[&str]) -> Pool {
        Pool {
            engine: engine.into(),
            pool: name.into(),
            window: "5h".into(),
            remaining: Some(0.0),
            status: status.into(),
            resets_at,
            models: models.iter().map(|m| m.to_string()).collect(),
        }
    }

    #[test]
    fn blocking_picks_the_matching_pool_that_refills_last() {
        let rows = vec![
            (pool("agy", "Gemini Models", "exhausted", Some(500), &["Gemini 4 Hydrogen"]), 100),
            (pool("agy", "Claude and GPT models", "ok", Some(900), &["Claude Opus 5.5"]), 100),
            (pool("claude", "all", "rejected", Some(300), &[]), 100),
            (pool("claude", "all", "rejected", Some(700), &[]), 100),
        ];
        let b = blocking(&rows, "agy", Some("gemini-4-hydrogen-high"), 200).unwrap();
        assert_eq!((b.pool.as_str(), b.until), ("Gemini Models", 500));
        assert!(blocking(&rows, "agy", Some("claude-opus-5-5-high"), 200).is_none(), "other groups still run");
        assert!(blocking(&rows, "agy", Some("gemini-4-hydrogen-high"), 600).is_none(), "refilled");
        assert_eq!(blocking(&rows, "claude", None, 200).unwrap().until, 700);
        assert!(b.message().starts_with("agy Gemini Models 5h limit is used up; resumes "));
    }

    fn model_list(ids: &[&str]) -> Vec<Model> {
        ids.iter().map(|id| Model { id: (*id).into(), label: (*id).into() }).collect()
    }

    #[test]
    fn fallback_for_returns_none_when_preferred_is_unblocked() {
        let rows = vec![(pool("agy", "Gemini Models", "ok", Some(500), &["Gemini 4 Hydrogen"]), 100)];
        let models = model_list(&["gemini-4-hydrogen-high", "claude-opus-5-5-high"]);
        assert_eq!(fallback_for(&rows, &models, "agy", Some("gemini-4-hydrogen-high"), 200), None);
    }

    #[test]
    fn fallback_for_agy_picks_healthy_pool_and_matches_effort() {
        let models = model_list(&[
            "gemini-4-hydrogen-xhigh",
            "gemini-4-hydrogen-high",
            "gemini-4-hydrogen-medium",
            "gemini-4-argon-high",
            "gemini-4-argon-medium",
            "claude-opus-5-5-high",
            "claude-opus-5-5-medium",
        ]);
        let rows = vec![
            (pool("agy", "Gemini Models", "exhausted", Some(500), &["Gemini 4 Hydrogen"]), 100),
            (pool("agy", "Gemini 4 Argon", "warning", Some(500), &["Gemini 4 Argon"]), 100),
            (pool("agy", "Claude and GPT models", "ok", Some(500), &["Claude Opus 5.5"]), 100),
        ];
        // Skips exhausted Gemini Models and warning Argon; picks Claude Opus matching -medium effort.
        assert_eq!(
            fallback_for(&rows, &models, "agy", Some("gemini-4-hydrogen-medium"), 200).as_deref(),
            Some("claude-opus-5-5-medium")
        );

        // When Claude is also exhausted, falls back to the warning-tier Argon pool.
        let rows_warn_only = vec![
            (pool("agy", "Gemini Models", "exhausted", Some(500), &["Gemini 4 Hydrogen"]), 100),
            (pool("agy", "Gemini 4 Argon", "warning", Some(500), &["Gemini 4 Argon"]), 100),
            (pool("agy", "Claude and GPT models", "exhausted", Some(500), &["Claude Opus 5.5"]), 100),
        ];
        assert_eq!(
            fallback_for(&rows_warn_only, &models, "agy", Some("gemini-4-hydrogen-medium"), 200).as_deref(),
            Some("gemini-4-argon-medium")
        );

        // When every pool is exhausted, returns None.
        let rows_all_empty = vec![
            (pool("agy", "Gemini Models", "exhausted", Some(500), &["Gemini 4 Hydrogen"]), 100),
            (pool("agy", "Gemini 4 Argon", "exhausted", Some(500), &["Gemini 4 Argon"]), 100),
            (pool("agy", "Claude and GPT models", "exhausted", Some(500), &["Claude Opus 5.5"]), 100),
        ];
        assert_eq!(fallback_for(&rows_all_empty, &models, "agy", Some("gemini-4-hydrogen-medium"), 200), None);
    }

    #[test]
    fn fallback_for_claude_respects_per_model_and_global_limits() {
        let models = model_list(&["opus", "sonnet", "haiku"]);
        let opus_blocked = vec![
            (pool("claude", "all", "ok", Some(500), &[]), 100),
            (pool("claude", "opus", "rejected", Some(500), &[]), 100),
            (pool("claude", "sonnet", "ok", Some(500), &[]), 100),
        ];
        assert_eq!(fallback_for(&opus_blocked, &models, "claude", Some("opus"), 200).as_deref(), Some("sonnet"));

        let all_blocked = vec![
            (pool("claude", "all", "rejected", Some(500), &[]), 100),
            (pool("claude", "sonnet", "ok", Some(500), &[]), 100),
        ];
        assert_eq!(fallback_for(&all_blocked, &models, "claude", Some("opus"), 200), None);
    }
}
