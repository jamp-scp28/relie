//! Work clock blocks (work_blocks): the open one is the clock's state, closed ones are the day's log.
use crate::domain::clock::Block;
use rusqlite::{params, Connection, OptionalExtension};

pub fn open_block(c: &Connection) -> rusqlite::Result<Option<Block>> {
    c.query_row(
        "SELECT id, kind, note, planned_min, base_min, started_at, prompted_at FROM work_blocks
         WHERE ended_at IS NULL ORDER BY id DESC LIMIT 1",
        [],
        |r| {
            Ok(Block {
                id: r.get(0)?, kind: r.get(1)?, note: r.get(2)?, planned_min: r.get(3)?,
                base_min: r.get(4)?, started_at: r.get(5)?, prompted_at: r.get(6)?,
            })
        },
    )
    .optional()
}

pub fn end_block(c: &Connection, id: i64, now: i64, outcome: &str) -> rusqlite::Result<()> {
    c.execute("UPDATE work_blocks SET ended_at = ?2, outcome = ?3 WHERE id = ?1", params![id, now, outcome])?;
    Ok(())
}

pub fn begin_block(c: &Connection, kind: &str, note: &str, planned: i64, base: i64, now: i64) -> rusqlite::Result<()> {
    c.execute(
        "INSERT INTO work_blocks (kind, note, planned_min, base_min, started_at) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![kind, note, planned, base, now],
    )?;
    Ok(())
}

/// A pause that didn't happen (skipped / missed): logged as a zero-length pause, and the next work block starts.
pub fn no_pause(c: &Connection, b: &Block, now: i64, outcome: &str) -> rusqlite::Result<()> {
    end_block(c, b.id, now, "done")?;
    c.execute(
        "INSERT INTO work_blocks (kind, note, planned_min, base_min, started_at, ended_at, outcome) VALUES ('pause', ?1, 0, ?2, ?3, ?3, ?4)",
        params![b.note, b.base_min, now, outcome],
    )?;
    begin_block(c, "work", &b.note, b.base_min, b.base_min, now)
}

pub fn set_prompted(c: &Connection, id: i64, at: Option<i64>) -> rusqlite::Result<()> {
    c.execute("UPDATE work_blocks SET prompted_at = ?2 WHERE id = ?1", params![id, at])?;
    Ok(())
}

pub fn set_planned(c: &Connection, id: i64, minutes: i64) -> rusqlite::Result<()> {
    c.execute("UPDATE work_blocks SET planned_min = ?2 WHERE id = ?1", params![id, minutes])?;
    Ok(())
}

/// Since `from`: (seconds worked, pauses taken, skipped, missed).
pub fn totals_since(c: &Connection, from: i64, now: i64) -> rusqlite::Result<(i64, i64, i64, i64)> {
    c.query_row(
        "SELECT COALESCE(SUM(CASE WHEN kind = 'work' THEN COALESCE(ended_at, ?2) - started_at END), 0),
                COUNT(CASE WHEN kind = 'pause' AND COALESCE(outcome, '') NOT IN ('skipped', 'missed') THEN 1 END),
                COUNT(CASE WHEN outcome = 'skipped' THEN 1 END), COUNT(CASE WHEN outcome = 'missed' THEN 1 END)
         FROM work_blocks WHERE started_at >= ?1",
        params![from, now],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )
}
