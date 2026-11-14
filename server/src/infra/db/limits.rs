//! Usage limits (app::limits): the last known state of each engine's quota windows, one row per (engine, pool, window).
use crate::domain::limits::Pool;
use rusqlite::{params, Connection};

/// Records one window, replacing what was known about it. `now` is unix seconds.
pub fn upsert_limit(c: &Connection, p: &Pool, now: i64) -> rusqlite::Result<()> {
    c.execute(
        "INSERT INTO usage_limits (engine, pool, win, remaining, status, resets_at, models, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(engine, pool, win) DO UPDATE SET remaining = ?4, status = ?5, resets_at = ?6, models = ?7, updated_at = ?8",
        params![p.engine, p.pool, p.window, p.remaining, p.status, p.resets_at, serde_json::to_string(&p.models).unwrap_or_default(), now],
    )?;
    Ok(())
}

/// Replaces an engine's polled windows with a fresh read (agy's /usage). Rows the poll doesn't report, like a
/// "credits" hold recorded from a turn error, are kept so they run out on their own.
pub fn replace_limits(c: &mut Connection, engine: &str, pools: &[Pool], now: i64) -> rusqlite::Result<()> {
    let tx = c.transaction()?;
    tx.execute("DELETE FROM usage_limits WHERE engine = ?1 AND win <> 'credits'", [engine])?;
    for p in pools {
        upsert_limit(&tx, p, now)?;
    }
    tx.commit()
}

/// Every known window with when it was recorded, by engine then pool.
pub fn list_limits(c: &Connection) -> rusqlite::Result<Vec<(Pool, i64)>> {
    let mut st = c.prepare("SELECT engine, pool, win, remaining, status, resets_at, models, updated_at FROM usage_limits ORDER BY engine, pool, win")?;
    let rows = st.query_map([], |r| {
        let models: String = r.get(6)?;
        Ok((
            Pool {
                engine: r.get(0)?,
                pool: r.get(1)?,
                window: r.get(2)?,
                remaining: r.get(3)?,
                status: r.get(4)?,
                resets_at: r.get(5)?,
                models: serde_json::from_str(&models).unwrap_or_default(),
            },
            r.get(7)?,
        ))
    })?;
    rows.collect()
}

/// When an engine's windows were last read (the newest row), if ever.
pub fn limits_checked_at(c: &Connection, engine: &str) -> rusqlite::Result<Option<i64>> {
    c.query_row("SELECT MAX(updated_at) FROM usage_limits WHERE engine = ?1 AND win <> 'credits'", [engine], |r| r.get(0))
}
