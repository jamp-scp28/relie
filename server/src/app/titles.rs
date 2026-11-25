//! Short, scannable titles for Ops items (goals, tasks, sessions, batches).
//!
//! Batches up to [`MAX_BATCH`] items into a single LLM call using the Talking Agent's cheap provider
//! chain (Haiku -> Groq -> Gemini Flash) with a deterministic [`heuristic_title`] fallback.
//! Manual rows (`manual = true`) never regenerate; minor edits (`!changed_a_lot`) keep their cached title.
use super::{AppState, Result};
use crate::infra::{
    db::{self, TitleRow},
    voice as infra_voice,
};
use ring::digest::{digest, SHA256};
use rusqlite::Connection;
use std::{
    collections::{HashMap, HashSet},
    future::Future,
    path::Path,
    sync::Mutex,
};

pub const MAX_BATCH: usize = 40;
const HEURISTIC_MAX_CHARS: usize = 60;
const STORED_WORDS_CAP: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TitleInput {
    pub kind: String,
    pub ref_id: String,
    pub text: String,
}

/// Computes a stable SHA-256 hex digest for source change detection.
pub fn src_hash(raw: &str) -> String {
    let d = digest(&SHA256, raw.trim().as_bytes());
    let mut out = String::with_capacity(d.as_ref().len() * 2);
    for b in d.as_ref() {
        use std::fmt::Write;
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn tokenize(raw: &str) -> Vec<String> {
    raw.split(|c: char| !c.is_alphanumeric())
        .map(str::to_lowercase)
        .filter(|w| !w.is_empty())
        .collect()
}

/// Normalizes source text into bounded space-separated tokens for `titles.src_words`.
pub fn normalize_words(raw: &str) -> String {
    tokenize(raw)
        .into_iter()
        .take(STORED_WORDS_CAP)
        .collect::<Vec<_>>()
        .join(" ")
}

/// Returns `true` when `new_src` diverges enough from `prev_words` to warrant regenerating its title:
/// Jaccard similarity < 0.5 or word length changed by more than 2x.
pub fn changed_a_lot(prev_words: &str, new_src: &str) -> bool {
    let a_tokens = tokenize(prev_words);
    let b_tokens = tokenize(new_src);
    let len_a = a_tokens.len();
    let len_b = b_tokens.len();

    if len_a == 0 && len_b == 0 {
        return false;
    }
    if len_a == 0 || len_b == 0 {
        return true;
    }
    if len_b > len_a * 2 || len_a > len_b * 2 {
        return true;
    }

    let set_a: HashSet<&str> = a_tokens.iter().map(String::as_str).collect();
    let set_b: HashSet<&str> = b_tokens.iter().map(String::as_str).collect();
    let intersection = set_a.intersection(&set_b).count();
    let union = set_a.union(&set_b).count();
    if union == 0 {
        return false;
    }
    (intersection as f64) / (union as f64) < 0.5
}

/// Produces a clean, single-line fallback title from raw source text.
pub fn heuristic_title(raw: &str) -> String {
    let first_line = raw
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    if first_line.is_empty() {
        return String::new();
    }

    let mut s = first_line;
    loop {
        let before = s;
        s = s.trim_start_matches(|c: char| c == '#' || c == '*' || c == '-' || c == '>' || c.is_whitespace());
        if let Some(rest) = s.strip_prefix('[') {
            if let Some(end) = rest.find(']') {
                s = rest[end + 1..].trim_start();
            }
        }
        if s == before {
            break;
        }
    }

    let collapsed = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = collapsed.trim_matches(|c| c == '"' || c == '\'' || c == '`').trim();
    if trimmed.chars().count() <= HEURISTIC_MAX_CHARS {
        return trimmed.to_string();
    }

    let mut cut = String::new();
    for word in trimmed.split_whitespace() {
        let next_len = if cut.is_empty() {
            word.chars().count()
        } else {
            cut.chars().count() + 1 + word.chars().count()
        };
        if next_len + 1 > HEURISTIC_MAX_CHARS {
            break;
        }
        if !cut.is_empty() {
            cut.push(' ');
        }
        cut.push_str(word);
    }
    if cut.is_empty() {
        cut = trimmed.chars().take(HEURISTIC_MAX_CHARS - 1).collect();
    }
    cut.push('…');
    cut
}

fn build_batch_prompt(items: &[&TitleInput]) -> (&'static str, String) {
    let sys = "You generate short, scannable UI titles (3 to 7 words, plain text, no quotes, no markdown, same language as each item). \
               Return ONLY a JSON array of strings with one title per input item in the exact same order.";
    let payload: Vec<serde_json::Value> = items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let clip: String = item.text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(240).collect();
            serde_json::json!({ "i": i, "kind": item.kind, "text": clip })
        })
        .collect();
    let user = format!("Items:\n{}", serde_json::to_string(&payload).unwrap_or_else(|_| "[]".into()));
    (sys, user)
}

fn parse_titles_json(raw: &str, expected: usize) -> Option<Vec<String>> {
    let trimmed = raw.trim();
    let candidate = if let (Some(start), Some(end)) = (trimmed.find('['), trimmed.rfind(']')) {
        &trimmed[start..=end]
    } else {
        trimmed
    };
    let parsed: Vec<String> = serde_json::from_str(candidate).ok()?;
    if parsed.len() != expected {
        return None;
    }
    Some(
        parsed
            .into_iter()
            .map(|t| t.split_whitespace().collect::<Vec<_>>().join(" ").trim_matches('"').trim().to_string())
            .collect(),
    )
}

async fn call_provider_chain(ws: &Path, items: &[&TitleInput]) -> Option<(&'static str, Vec<String>)> {
    let (sys, user) = build_batch_prompt(items);
    let max_tokens = (items.len() as u32 * 24).clamp(256, 1536);

    // 1. Anthropic Haiku
    if let Some((key, _)) = infra_voice::resolve_api_key(ws, "anthropic") {
        if let Ok(reply) = infra_voice::talk_anthropic_with_max_tokens(&key, "claude-haiku-4-5-20251001", sys, &user, max_tokens).await {
            if let Some(titles) = parse_titles_json(&reply.text, items.len()) {
                return Some(("anthropic", titles));
            }
        }
    }

    // 2. Groq
    if let Some((key, _)) = infra_voice::resolve_api_key(ws, "groq") {
        if let Ok(reply) = infra_voice::talk_openai_compat_with_max_tokens(
            infra_voice::GROQ_CHAT_URL,
            "Groq",
            &key,
            "llama-3.1-8b-instant",
            sys,
            &user,
            max_tokens,
        )
        .await
        {
            if let Some(titles) = parse_titles_json(&reply.text, items.len()) {
                return Some(("groq", titles));
            }
        }
    }

    // 3. Gemini Flash
    if let Some((key, _)) = infra_voice::resolve_api_key(ws, "gemini") {
        if let Ok(reply) = infra_voice::talk_gemini_with_max_tokens(&key, "gemini-3.8-flash", sys, &user, max_tokens).await {
            if let Some(titles) = parse_titles_json(&reply.text, items.len()) {
                return Some(("gemini", titles));
            }
        }
    }

    None
}

/// Refreshes cached short titles for `items`, batching <= 40 items per LLM call.
pub async fn refresh(s: &AppState, items: &[TitleInput]) -> Result<Vec<TitleRow>> {
    let ws = s.ws.clone();
    refresh_with(&s.db, items, move |chunk| {
        let ws = ws.clone();
        let owned: Vec<TitleInput> = chunk.iter().map(|i| (*i).clone()).collect();
        async move {
            let refs: Vec<&TitleInput> = owned.iter().collect();
            call_provider_chain(&ws, &refs).await
        }
    })
    .await
}

pub(crate) async fn refresh_with<F, Fut>(db: &Mutex<Connection>, items: &[TitleInput], mut caller: F) -> Result<Vec<TitleRow>>
where
    F: FnMut(&[&TitleInput]) -> Fut,
    Fut: Future<Output = Option<(&'static str, Vec<String>)>>,
{
    if items.is_empty() {
        return Ok(Vec::new());
    }

    let keys: Vec<(&str, &str)> = items.iter().map(|i| (i.kind.as_str(), i.ref_id.as_str())).collect();
    let existing: HashMap<(String, String), TitleRow> = {
        let c = db.lock().unwrap();
        db::get_titles_for(&c, &keys).map_err(super::e500)?
    };

    let mut pending: Vec<(&TitleInput, String, String)> = Vec::new();
    for item in items {
        let hash = src_hash(&item.text);
        let words = normalize_words(&item.text);
        match existing.get(&(item.kind.clone(), item.ref_id.clone())) {
            Some(row) if row.manual => continue,
            Some(row) if row.src_hash == hash => continue,
            Some(row) if !changed_a_lot(&row.src_words, &item.text) => continue,
            _ => pending.push((item, hash, words)),
        }
    }

    if !pending.is_empty() {
        let now = chrono::Utc::now().to_rfc3339();
        for chunk in pending.chunks(MAX_BATCH) {
            let refs: Vec<&TitleInput> = chunk.iter().map(|(item, _, _)| *item).collect();
            let generated = caller(&refs).await;

            let c = db.lock().unwrap();
            for (idx, (item, hash, words)) in chunk.iter().enumerate() {
                let (short, source) = match &generated {
                    Some((prov, titles)) => {
                        let candidate = titles.get(idx).map(String::as_str).unwrap_or("").trim();
                        if candidate.is_empty() {
                            (heuristic_title(&item.text), "heuristic")
                        } else {
                            (candidate.to_string(), *prov)
                        }
                    }
                    None => (heuristic_title(&item.text), "heuristic"),
                };
                db::upsert_auto_title(&c, &item.kind, &item.ref_id, &short, hash, words, source, &now)
                    .map_err(super::e500)?;
            }
        }
    }

    let final_map: HashMap<(String, String), TitleRow> = {
        let c = db.lock().unwrap();
        db::get_titles_for(&c, &keys).map_err(super::e500)?
    };
    Ok(items
        .iter()
        .filter_map(|i| final_map.get(&(i.kind.clone(), i.ref_id.clone())).cloned())
        .collect())
}

/// Collects current open/recent goals, open sessions, and open proposals and refreshes their short titles,
/// emitting `{"type":"titles"}` on SSE when done.
pub async fn refresh_ops_titles(s: &AppState) -> Result<Vec<TitleRow>> {
    let items = {
        let c = s.db.lock().unwrap();
        let mut out = Vec::new();
        for g in db::list_goals(&c).map_err(super::e500)? {
            if let (Some(id), Some(title)) = (g["id"].as_i64(), g["title"].as_str()) {
                out.push(TitleInput {
                    kind: "goal".into(),
                    ref_id: id.to_string(),
                    text: title.to_string(),
                });
            }
        }
        for sess in db::list_sessions(&c, true, None, 200).map_err(super::e500)? {
            if let (Some(id), Some(title)) = (sess["id"].as_str(), sess["title"].as_str()) {
                out.push(TitleInput {
                    kind: "session".into(),
                    ref_id: id.to_string(),
                    text: title.to_string(),
                });
            }
        }
        for p in db::list_proposals(&c).map_err(super::e500)? {
            if let (Some(id), Some(text)) = (p["id"].as_i64(), p["text"].as_str()) {
                out.push(TitleInput {
                    kind: "proposal".into(),
                    ref_id: id.to_string(),
                    text: text.to_string(),
                });
            }
        }
        out
    };
    let rows = refresh(s, &items).await?;
    super::emit(s, serde_json::json!({ "type": "titles" }));
    Ok(rows)
}

fn lookup_raw_source(c: &Connection, kind: &str, ref_id: &str) -> String {
    match kind {
        "goal" => ref_id
            .parse::<i64>()
            .ok()
            .and_then(|gid| c.query_row("SELECT title FROM goals WHERE id = ?1", [gid], |r| r.get::<_, String>(0)).ok())
            .unwrap_or_default(),
        "session" => c
            .query_row("SELECT title FROM sessions WHERE id = ?1", [ref_id], |r| r.get::<_, String>(0))
            .ok()
            .unwrap_or_default(),
        "proposal" => ref_id
            .parse::<i64>()
            .ok()
            .and_then(|pid| c.query_row("SELECT text FROM proposals WHERE id = ?1", [pid], |r| r.get::<_, String>(0)).ok())
            .unwrap_or_default(),
        _ => String::new(),
    }
}

/// Sets a manual short title (`manual = 1`), or clears the row when `title` is empty/whitespace.
pub fn set_manual_or_clear(s: &AppState, kind: &str, ref_id: &str, title: &str) -> Result<serde_json::Value> {
    let kind = kind.trim();
    let ref_id = ref_id.trim();
    if kind.is_empty() || ref_id.is_empty() {
        return Err(super::Error::Bad("kind and id are required".into()));
    }
    let trimmed = title.trim();
    let c = s.db.lock().unwrap();
    if trimmed.is_empty() {
        let cleared = db::delete_title(&c, kind, ref_id).map_err(super::e500)?;
        drop(c);
        super::emit(s, serde_json::json!({ "type": "titles", "kind": kind, "id": ref_id, "short": null }));
        return Ok(serde_json::json!({ "ok": true, "cleared": cleared }));
    }
    let raw = lookup_raw_source(&c, kind, ref_id);
    let now = chrono::Utc::now().to_rfc3339();
    let row = db::set_manual_title(&c, kind, ref_id, trimmed, &src_hash(&raw), &normalize_words(&raw), &now)
        .map_err(super::e500)?;
    drop(c);
    super::emit(s, serde_json::json!({ "type": "titles", "kind": kind, "id": ref_id, "short": row.short, "manual": true }));
    Ok(serde_json::json!({ "ok": true, "title": row }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(1);

    fn temp_db() -> (std::path::PathBuf, Mutex<Connection>) {
        let dir = std::env::temp_dir().join(format!(
            "relie-titles-app-test-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let c = db::open(&dir).unwrap();
        (dir, Mutex::new(c))
    }

    #[test]
    fn heuristic_title_cleans_and_truncates() {
        assert_eq!(heuristic_title("   "), "");
        assert_eq!(heuristic_title("## [Next] Fix the login bug\nmore details"), "Fix the login bug");
        assert_eq!(heuristic_title("- * \"Deploy release build\""), "Deploy release build");
        let long = "Implement a comprehensive distributed caching layer across all regional database replicas for low latency";
        let short = heuristic_title(long);
        assert!(short.chars().count() <= HEURISTIC_MAX_CHARS);
        assert!(short.ends_with('…'));
    }

    #[test]
    fn changed_a_lot_checks_jaccard_and_length_ratio() {
        let prev = normalize_words("Make the Ops view a triage-first UI with readable titles");
        assert!(!changed_a_lot(&prev, "Make the Ops view a triage-first UI with readable title"));
        assert!(changed_a_lot(&prev, "Refactor database migration runner for SQLite backups"));
        assert!(changed_a_lot(&normalize_words("Fix bug"), "Fix bug and also add a full telemetry pipeline with dashboards and alerts"));
        assert!(!changed_a_lot("", ""));
        assert!(changed_a_lot("", "New title"));
    }

    #[tokio::test]
    async fn refresh_batches_40_skips_manual_and_falls_back_to_heuristic() {
        let (dir, db_mtx) = temp_db();

        // Seed a manual row and a non-manual row with minor edit.
        {
            let c = db_mtx.lock().unwrap();
            db::set_manual_title(&c, "goal", "1", "Pinned Manual Title", &src_hash("old text"), &normalize_words("old text"), "t0").unwrap();
            db::upsert_auto_title(
                &c,
                "goal",
                "2",
                "Existing Auto Title",
                &src_hash("Fix the login bug in server"),
                &normalize_words("Fix the login bug in server"),
                "anthropic",
                "t0",
            )
            .unwrap();
        }

        let mut inputs = vec![
            TitleInput { kind: "goal".into(), ref_id: "1".into(), text: "Completely rewritten goal description about something else".into() },
            TitleInput { kind: "goal".into(), ref_id: "2".into(), text: "Fix the login bug in servers".into() },
        ];
        for i in 3..=87 {
            inputs.push(TitleInput {
                kind: "task".into(),
                ref_id: i.to_string(),
                text: format!("Task number {i} with enough words to test batching"),
            });
        }

        // 85 pending items -> 3 batches: 40, 40, 5.
        let mut batch_sizes = Vec::new();
        let rows = refresh_with(&db_mtx, &inputs, |chunk| {
            batch_sizes.push(chunk.len());
            let out: Vec<String> = chunk.iter().map(|i| format!("AI {}", i.ref_id)).collect();
            async move { Some(("groq", out)) }
        })
        .await
        .unwrap();

        assert_eq!(batch_sizes, vec![40, 40, 5]);
        assert_eq!(rows.len(), inputs.len());
        assert_eq!(rows[0].short, "Pinned Manual Title");
        assert!(rows[0].manual);
        assert_eq!(rows[1].short, "Existing Auto Title");
        assert_eq!(rows[2].short, "AI 3");
        assert_eq!(rows[2].source, "groq");

        // Fallback to heuristic when provider chain returns None.
        let fallback_inputs = vec![TitleInput {
            kind: "session".into(),
            ref_id: "s-99".into(),
            text: "[Verify] Check the release build output".into(),
        }];
        let fb_rows = refresh_with(&db_mtx, &fallback_inputs, |_| async { None }).await.unwrap();
        assert_eq!(fb_rows.len(), 1);
        assert_eq!(fb_rows[0].short, "Check the release build output");
        assert_eq!(fb_rows[0].source, "heuristic");

        drop(db_mtx);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
