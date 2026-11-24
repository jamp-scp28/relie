//! Learning: spaced-repetition cards made from your own material, studied in short sessions (inside the work
//! clock's pauses, or /study any time), on Telegram or in the UI.
//!
//! Files are the source of truth:
//!   library/Learn/<Subject>/sources/<name>.*   what you add (PDF, notes, pasted text) or an agent wrote for you
//!   library/Learn/<Subject>/cards/<name>.md    the cards an agent made from that source (the study-cards skill)
//! A source without its cards file is "pending" (the Ingest button hires an agent for those). The `cards` table is
//! rebuilt from the cards files; `card_state` (seen / when due) and `reviews` persist, keyed by "<Subject>/<card id>",
//! so editing or re-ordering a cards file keeps your progress as long as the ids stay.
use super::{clock, e500, emit, AppState, Error, Result};
use crate::domain::cards::{masked, next_unit, parse, same, schedule, valid_subject};
use crate::domain::paths::{safe_name, slug};
use crate::domain::settings::Settings;
use crate::infra::db::{self, CardRow};
use chrono::Local;
use rusqlite::Connection;
use serde_json::{json, Value};
use std::{collections::VecDeque, path::Path as FsPath, sync::Mutex};


/// The study session in progress (one at a time; Telegram and the UI drive the same one).
struct Study {
    subject: String,
    queue: VecDeque<String>,
    done: i64,
    again: i64,
    revealed: bool,
    /// "telegram" or "ui": where it was started, so Telegram only gets cards for sessions it runs.
    via: String,
    /// The last typed answer's result, shown above the next card.
    feedback: Option<Value>,
}

static STUDY: Mutex<Option<Study>> = Mutex::new(None);

fn learn_dir(ws: &FsPath) -> std::path::PathBuf {
    ws.join("library").join("Learn")
}

fn sorted_dir(dir: &FsPath) -> Vec<std::path::PathBuf> {
    let mut v: Vec<_> = std::fs::read_dir(dir)
        .map(|r| r.flatten().filter(|e| !e.file_name().to_string_lossy().starts_with('.')).map(|e| e.path()).collect())
        .unwrap_or_default();
    v.sort();
    v
}

fn stem(p: &FsPath) -> String {
    p.file_stem().unwrap_or_default().to_string_lossy().to_string()
}

/// Rebuilds the cards table from the cards files. Returns problems worth showing (duplicate ids).
fn rescan(c: &Connection, ws: &FsPath) -> rusqlite::Result<Vec<String>> {
    let mut rows = Vec::new();
    for subject in sorted_dir(&learn_dir(ws)).into_iter().filter(|p| p.is_dir()) {
        let name = subject.file_name().unwrap().to_string_lossy().to_string();
        let files = sorted_dir(&subject.join("cards")).into_iter().filter(|p| p.extension().is_some_and(|e| e == "md"));
        for (fi, file) in files.enumerate() {
            let fname = file.file_name().unwrap().to_string_lossy().to_string();
            for (i, card) in parse(&std::fs::read_to_string(&file).unwrap_or_default()).into_iter().enumerate() {
                rows.push(CardRow {
                    id: format!("{name}/{}", card.id), subject: name.clone(), file: fname.clone(), ord: (fi * 10_000 + i) as i64,
                    kind: card.kind, q: card.q, a: card.a, note: card.note,
                });
            }
        }
    }
    let dupes = db::replace_cards(c, &rows)?;
    Ok(dupes.iter().map(|id| format!("card id '{id}' is used twice")).collect())
}

/// Sources of a subject that have no cards file yet, plus files dropped loose in the subject folder (ingest moves
/// them into sources/).
fn pending(subject: &FsPath) -> Vec<String> {
    let done: Vec<String> = sorted_dir(&subject.join("cards")).iter().map(|p| stem(p)).collect();
    let name = |p: &std::path::PathBuf| p.file_name().unwrap().to_string_lossy().to_string();
    let loose = sorted_dir(subject).into_iter().filter(|p| p.is_file() && !matches!(name(p).as_str(), "README.md" | "log.md")).map(|p| name(&p));
    let sources = sorted_dir(&subject.join("sources")).into_iter().filter(|p| p.is_file() && !done.contains(&stem(p))).map(|p| format!("sources/{}", name(&p)));
    loose.chain(sources).collect()
}

/// An existing subject's folder; the name must be one the hub lists.
fn subject_dir(s: &AppState, subject: &str) -> Result<std::path::PathBuf> {
    let dir = learn_dir(&s.ws).join(subject.trim());
    if !valid_subject(subject) || !dir.is_dir() {
        return Err(Error::NotFound(format!("No subject named {subject}")));
    }
    Ok(dir)
}

/// library/Learn/<name>/ with sources/, cards/, a README (the project wiki brief) and log.md.
pub fn new_subject(s: &AppState, name: &str) -> Result<Value> {
    let name = name.trim();
    if !valid_subject(name) {
        return Err(Error::Bad("A subject name is 1-40 letters, digits, spaces or dashes".into()));
    }
    let dir = learn_dir(&s.ws).join(name);
    if dir.exists() {
        return Err(Error::Conflict(format!("{name} already exists")));
    }
    for sub in ["sources", "cards"] {
        std::fs::create_dir_all(dir.join(sub)).map_err(e500)?;
    }
    let readme = format!(
        "# {name}

Study material for {name}. Sources in `sources/` are learned in their NN- order; each gets its cards in          `cards/<same name>.md` (the study-cards skill).

## Units

## Index
"
    );
    std::fs::write(dir.join("README.md"), readme).map_err(e500)?;
    let today = chrono::Local::now().format("%Y-%m-%d");
    std::fs::write(dir.join("log.md"), format!("# {name} log

## [{today}] create | {name}
Subject created from the Learn hub.
")).map_err(e500)?;
    emit(s, json!({ "type": "library" }));
    Ok(json!({ "name": name }))
}

/// Adds a source as the subject's next unit: sources/NN-<name>. It shows as pending until it's ingested.
pub fn add_source(s: &AppState, subject: &str, name: &str, bytes: &[u8]) -> Result<Value> {
    let sources = subject_dir(s, subject)?.join("sources");
    std::fs::create_dir_all(&sources).map_err(e500)?;
    let names: Vec<String> = sorted_dir(&sources).iter().map(|p| p.file_name().unwrap().to_string_lossy().to_string()).collect();
    let unit = next_unit(names.iter().map(String::as_str));
    // keep the extension; the rest becomes a slug so the cards file name is predictable
    let p = std::path::Path::new(name.trim());
    let ext = p.extension().map(|e| format!(".{}", e.to_string_lossy().to_lowercase())).unwrap_or_default();
    let base = slug(&p.file_stem().unwrap_or_default().to_string_lossy());
    let file = safe_name(&sources, &format!("{unit:02}-{}{ext}", if base.is_empty() { "source" } else { &base }));
    std::fs::write(&file, bytes).map_err(e500)?;
    emit(s, json!({ "type": "library" }));
    Ok(json!({ "path": format!("sources/{}", file.file_name().unwrap().to_string_lossy()) }))
}

/// Pasted notes become a Markdown source.
pub fn add_note(s: &AppState, subject: &str, title: &str, text: &str) -> Result<Value> {
    let (title, text) = (title.trim(), text.trim());
    if title.is_empty() || text.is_empty() {
        return Err(Error::Bad("Notes need a title and some text".into()));
    }
    add_source(s, subject, &format!("{title}.md"), format!("# {title}

{text}
").as_bytes())
}

/// Shows the subject's folder in Explorer.
pub fn reveal(s: &AppState, subject: &str) -> Result<Value> {
    crate::infra::os::reveal(&subject_dir(s, subject)?).map_err(e500)?;
    Ok(json!({ "ok": true }))
}

fn new_today(c: &Connection, subject: &str) -> i64 {
    db::introduced_since(c, subject, clock::midnight())
}

/// Card ids for one session of `subject`: due reviews first (oldest due first), then new cards in file order.
/// `cfg`: cards per session, new cards per session and per day.
fn queue(c: &Connection, subject: &str, now: i64, cfg: &Settings) -> rusqlite::Result<VecDeque<String>> {
    let mut q = db::due_ids(c, subject, now, cfg.session_cards)?;
    let new = cfg.new_per_session.min(cfg.new_per_day - new_today(c, subject)).min(cfg.session_cards - q.len() as i64).max(0);
    q.extend(db::new_ids(c, subject, new)?);
    Ok(q.into())
}

/// Every subject folder: card counts, what's pending ingest, when you last studied it.
fn subjects(c: &Connection, ws: &FsPath, now: i64, cfg: &Settings) -> rusqlite::Result<Vec<Value>> {
    let mut out = Vec::new();
    for dir in sorted_dir(&learn_dir(ws)).into_iter().filter(|p| p.is_dir()) {
        let name = dir.file_name().unwrap().to_string_lossy().to_string();
        let (cards, unseen, due, learned) = db::card_counts(c, &name, now)?;
        let last = db::last_review(c, &name);
        out.push(json!({
            "name": name, "cards": cards, "new": unseen, "due": due, "learned": learned,
            "newToday": new_today(c, &name), "newPerDay": cfg.new_per_day, "pending": pending(&dir),
            "lastStudied": last, "ready": queue(c, &name, now, cfg)?.len(),
        }));
    }
    Ok(out)
}

fn record(c: &Connection, id: &str, grade: i64, now: i64) -> rusqlite::Result<()> {
    let (iv, ease, reps, lapses, wait) = schedule(db::schedule_of(c, id)?, grade);
    db::save_review(c, id, grade, now, now + wait, (iv, ease, reps, lapses))
}

fn view(c: &Connection, st: &Study) -> Value {
    let card = st.queue.front().and_then(|id| {
        let (kind, q, a, note) = db::card(c, id).ok()?;
        Some(json!({
            "id": id, "kind": kind, "prompt": masked(&q),
            "answer": st.revealed.then_some(a), "note": (st.revealed && !note.is_empty()).then_some(note),
            "fresh": db::schedule_of(c, id).ok()?.is_none(),
        }))
    });
    json!({
        "active": true, "subject": st.subject, "via": st.via, "left": st.queue.len(), "done": st.done,
        "revealed": st.revealed, "card": card, "feedback": st.feedback,
    })
}

/// A study action: start {subject?}, reveal, answer {text}, grade {grade 1-4}, stop. Returns the session view
/// ({active: false, finished, done, again} once it's over).
pub fn act(s: &AppState, action: &str, b: &Value, via: &str) -> Result<Value> {
    let now = Local::now().timestamp();
    let cfg = s.settings.read().unwrap().clone();
    let mut guard = STUDY.lock().unwrap();
    let c = s.db.lock().unwrap();
    let err = e500;
    if action == "start" {
        let problems = rescan(&c, &s.ws).map_err(err)?;
        if !problems.is_empty() {
            eprintln!("[relie] learn: {}", problems.join("; "));
        }
        let subject = match b["subject"].as_str().filter(|x| !x.is_empty()) {
            Some(x) => x.to_string(),
            // the subject you studied longest ago that has something to do
            None => subjects(&c, &s.ws, now, &cfg).map_err(err)?.into_iter().filter(|v| v["ready"].as_u64() > Some(0)).min_by_key(|v| v["lastStudied"].as_i64().unwrap_or(0)).and_then(|v| v["name"].as_str().map(String::from)).ok_or_else(|| Error::Conflict("Nothing to study right now: no cards due and today's new cards are done 🎉".into()))?,
        };
        let queue = queue(&c, &subject, now, &cfg).map_err(err)?;
        if queue.is_empty() {
            return Err(Error::Conflict(format!("Nothing to study in {subject} right now")));
        }
        let st = Study { subject, queue, done: 0, again: 0, revealed: false, via: via.into(), feedback: None };
        let v = view(&c, &st);
        *guard = Some(st);
        drop(c);
        drop(guard);
        emit(s, json!({ "type": "study", "study": v }));
        return Ok(v);
    }
    let st = guard.as_mut().ok_or_else(|| Error::Conflict("No study session running".into()))?;
    let id = st.queue.front().cloned().ok_or_else(|| Error::Conflict("No card".into()))?;
    let grade = match action {
        "reveal" => None,
        "answer" => {
            let typed = b["text"].as_str().unwrap_or("");
            let (kind, _, answer, _) = db::card(&c, &id).map_err(err)?;
            if kind == "cloze" {
                let ok = same(typed, &answer) || same(typed, &answer.replace(" … ", " ")); // several gaps: type them in order
                st.feedback = Some(json!({ "typed": typed, "correct": ok, "answer": answer }));
                Some(if ok { 3 } else { 1 })
            } else {
                // free recall: show the answer next to what you wrote, you grade yourself
                st.feedback = Some(json!({ "typed": typed }));
                None
            }
        }
        "grade" => {
            st.feedback = None;
            Some(b["grade"].as_i64().filter(|g| (1..=4).contains(g)).ok_or_else(|| Error::Bad("grade is 1 (again) to 4 (easy)".into()))?)
        }
        "stop" => {
            st.queue.clear();
            None
        }
        _ => return Err(Error::Bad(format!("Unknown study action '{action}'"))),
    };
    st.revealed = action == "reveal" || (action == "answer" && grade.is_none());
    if let Some(g) = grade {
        record(&c, &id, g, now).map_err(err)?;
        st.queue.pop_front();
        st.done += 1;
        if g == 1 {
            st.again += 1;
            st.queue.push_back(id); // again: once more at the end of this session
        }
    }
    let finished = st.queue.is_empty();
    let v = if finished {
        let v = json!({ "active": false, "finished": true, "subject": st.subject, "done": st.done, "again": st.again, "via": st.via, "feedback": st.feedback });
        *guard = None;
        v
    } else {
        view(&c, st)
    };
    drop(c);
    drop(guard);
    emit(s, json!({ "type": "study", "study": v }));
    if finished && clock::get(s)["status"] == "pause" {
        let _ = clock::apply(s, "back", "", None); // the pause ends with the cards
    }
    Ok(v)
}

/// Whether a Telegram text should be taken as the answer to the current card.
pub fn awaiting_typed_answer() -> bool {
    STUDY.lock().unwrap().as_ref().is_some_and(|st| st.via == "telegram" && !st.revealed)
}

/// The session in progress, or {active: false}.
pub fn current(s: &AppState) -> Value {
    let guard = STUDY.lock().unwrap();
    let c = s.db.lock().unwrap();
    guard.as_ref().map_or(json!({ "active": false }), |st| view(&c, st))
}

/// Subjects with their counts and pending sources (the Learn hub).
pub fn list(s: &AppState) -> Result<Value> {
    let c = s.db.lock().unwrap();
    let problems = rescan(&c, &s.ws).map_err(e500)?;
    let cfg = s.settings.read().unwrap().clone();
    Ok(json!({ "subjects": subjects(&c, &s.ws, Local::now().timestamp(), &cfg).map_err(e500)?, "problems": problems }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_mixes_due_and_capped_new() {
        let ws = std::env::temp_dir().join(format!("relie-learn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        let dir = ws.join("library/Learn/Italian");
        std::fs::create_dir_all(dir.join("cards")).unwrap();
        std::fs::create_dir_all(dir.join("sources")).unwrap();
        std::fs::write(dir.join("sources/01-greetings.md"), "x").unwrap();
        std::fs::write(dir.join("sources/02-numbers.md"), "x").unwrap();
        std::fs::write(dir.join("README.md"), "x").unwrap();
        std::fs::write(dir.join("my notes.txt"), "x").unwrap();
        let cards: String = (1..=10).map(|i| format!("### g{i:02} · recall\nQ: q{i}\nA: a{i}\n\n")).collect();
        std::fs::write(dir.join("cards/01-greetings.md"), cards).unwrap();
        let c = crate::infra::db::open(&ws).unwrap();
        assert!(rescan(&c, &ws).unwrap().is_empty());
        assert_eq!(pending(&dir), vec!["my notes.txt", "sources/02-numbers.md"]); // loose files too, README isn't
        let now = Local::now().timestamp();
        let q = queue(&c, "Italian", now, &Settings::default()).unwrap();
        assert_eq!(q, ["Italian/g01", "Italian/g02", "Italian/g03"]); // new cards in file order, 3 per session
        for id in &q {
            record(&c, id, 3, now).unwrap();
        }
        assert_eq!(new_today(&c, "Italian"), 3);
        // tomorrow: the 3 are due again (reviews first), and new cards go on where they stopped
        let q = queue(&c, "Italian", now + 86_400, &Settings::default()).unwrap();
        assert_eq!(q, ["Italian/g01", "Italian/g02", "Italian/g03", "Italian/g04", "Italian/g05"]); // + 2 new: 5 a day
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[test]
    fn subjects_and_numbered_sources() {
        let ws = std::env::temp_dir().join(format!("relie-subject-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(&ws).unwrap();
        let s = AppState {
            ws: ws.clone(), db: std::sync::Arc::new(Mutex::new(crate::infra::db::open(&ws).unwrap())), procs: Default::default(),
            events: tokio::sync::broadcast::channel(8).0, sse: Default::default(), mcp: Default::default(), port: 0, token: "t".into(), settings: Default::default(),
            approvals: Default::default(), queues: Default::default(), activity: Default::default(),
        };
        new_subject(&s, "Italian A1").unwrap();
        assert!(new_subject(&s, "Italian A1").is_err() && new_subject(&s, "../x").is_err());
        assert_eq!(add_source(&s, "Italian A1", "Saludos y Presentación.PDF", b"%PDF").unwrap()["path"], "sources/01-saludos-y-presentación.pdf");
        assert_eq!(add_note(&s, "Italian A1", "Numbers 0-20", "uno, due").unwrap()["path"], "sources/02-numbers-0-20.md");
        assert!(add_source(&s, "Nope", "x.md", b"x").is_err());
        let dir = ws.join("library/Learn/Italian A1");
        assert_eq!(pending(&dir), vec!["sources/01-saludos-y-presentación.pdf", "sources/02-numbers-0-20.md"]);
        let _ = std::fs::remove_dir_all(&ws);
    }
}
