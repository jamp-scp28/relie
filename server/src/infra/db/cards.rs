//! Study cards: `cards` (rebuilt from the cards files), `card_state` (seen / when due) and `reviews` (history).
use rusqlite::{params, Connection, OptionalExtension};

/// One card as stored: id is "<Subject>/<card id>", ord is its place in the subject's learning order.
pub struct CardRow {
    pub id: String,
    pub subject: String,
    pub file: String,
    pub ord: i64,
    pub kind: String,
    pub q: String,
    pub a: String,
    pub note: String,
}

/// Replaces every card. Returns the ids that were already taken (the first one wins).
pub fn replace_cards(c: &Connection, cards: &[CardRow]) -> rusqlite::Result<Vec<String>> {
    c.execute("DELETE FROM cards", [])?;
    let mut dupes = Vec::new();
    for r in cards {
        let added = c.execute(
            "INSERT OR IGNORE INTO cards (id, subject, file, ord, kind, q, a, note) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![r.id, r.subject, r.file, r.ord, r.kind, r.q, r.a, r.note],
        )?;
        if added == 0 {
            dupes.push(r.id.clone());
        }
    }
    Ok(dupes)
}

pub fn one(c: &Connection, sql: &str, p: impl rusqlite::Params) -> i64 {
    c.query_row(sql, p, |r| r.get::<_, Option<i64>>(0)).ok().flatten().unwrap_or(0)
}

/// Cards of `subject` seen for the first time since `since`.
pub fn introduced_since(c: &Connection, subject: &str, since: i64) -> i64 {
    one(c, "SELECT COUNT(*) FROM card_state st JOIN cards c ON c.id = st.id WHERE c.subject = ?1 AND st.introduced >= ?2", params![subject, since])
}

/// Seen cards due by `now`, oldest due first.
pub fn due_ids(c: &Connection, subject: &str, now: i64, limit: i64) -> rusqlite::Result<Vec<String>> {
    c.prepare("SELECT c.id FROM cards c JOIN card_state st ON st.id = c.id WHERE c.subject = ?1 AND st.due <= ?2 ORDER BY st.due LIMIT ?3")?
        .query_map(params![subject, now, limit], |r| r.get(0))?
        .collect()
}

/// Never-seen cards in learning order.
pub fn new_ids(c: &Connection, subject: &str, limit: i64) -> rusqlite::Result<Vec<String>> {
    c.prepare("SELECT c.id FROM cards c LEFT JOIN card_state st ON st.id = c.id WHERE c.subject = ?1 AND st.id IS NULL ORDER BY c.ord LIMIT ?2")?
        .query_map(params![subject, limit], |r| r.get(0))?
        .collect()
}

/// (cards, never seen, due by `now`, learned at least once)
pub fn card_counts(c: &Connection, subject: &str, now: i64) -> rusqlite::Result<(i64, i64, i64, i64)> {
    c.query_row(
        "SELECT COUNT(*), COALESCE(SUM(st.id IS NULL), 0), COALESCE(SUM(st.due <= ?2), 0), COALESCE(SUM(st.reps > 0), 0)
         FROM cards c LEFT JOIN card_state st ON st.id = c.id WHERE c.subject = ?1",
        params![subject, now],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )
}

pub fn last_review(c: &Connection, subject: &str) -> Option<i64> {
    Some(one(c, "SELECT MAX(r.at) FROM reviews r JOIN cards c ON c.id = r.card_id WHERE c.subject = ?1", [subject])).filter(|t| *t > 0)
}

/// (kind, question, answer, note)
pub fn card(c: &Connection, id: &str) -> rusqlite::Result<(String, String, String, String)> {
    c.query_row("SELECT kind, q, a, note FROM cards WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
}

/// The card's schedule: (interval days, ease, reps, lapses); None if never seen.
pub fn schedule_of(c: &Connection, id: &str) -> rusqlite::Result<Option<(f64, f64, i64, i64)>> {
    c.query_row("SELECT interval_days, ease, reps, lapses FROM card_state WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .optional()
}

/// Saves the new schedule and logs the review.
pub fn save_review(c: &Connection, id: &str, grade: i64, now: i64, due: i64, sched: (f64, f64, i64, i64)) -> rusqlite::Result<()> {
    let (iv, ease, reps, lapses) = sched;
    c.execute(
        "INSERT INTO card_state (id, due, interval_days, ease, reps, lapses, introduced, last_review) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)
         ON CONFLICT(id) DO UPDATE SET due = ?2, interval_days = ?3, ease = ?4, reps = ?5, lapses = ?6, last_review = ?7",
        params![id, due, iv, ease, reps, lapses, now],
    )?;
    c.execute("INSERT INTO reviews (card_id, at, grade) VALUES (?1, ?2, ?3)", params![id, now, grade])?;
    Ok(())
}
