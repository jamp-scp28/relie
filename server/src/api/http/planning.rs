//! Planning: Priorities, the Launchpad, the work clock and study cards.
use super::{done, Answer};
use crate::app::{clock, e500, files, launchpad, notes, study, tasks, AppState, Error};
use axum::{
    body::Bytes,
    extract::{Path, Query, State},
    http::StatusCode,
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;

pub async fn tasks(State(s): State<AppState>, Query(params): Query<HashMap<String, String>>) -> Answer {
    let include_archived = params.get("all").or_else(|| params.get("archived")).map(|v| v == "true" || v == "1").unwrap_or(false);
    tasks::list(&s, include_archived).map(Json)
}

pub async fn add_task(State(s): State<AppState>, Json(v): Json<Value>) -> Answer {
    tasks::add(&s, &v).map(Json)
}

pub async fn update_task(State(s): State<AppState>, Path(id): Path<i64>, Json(v): Json<Value>) -> Answer {
    tasks::update(&s, id, &v).map(Json)
}

pub async fn delete_task(State(s): State<AppState>, Path(id): Path<i64>) -> StatusCode {
    done(tasks::delete(&s, id))
}

pub async fn shortcuts(State(s): State<AppState>) -> Answer {
    launchpad::list(&s).map(Json)
}

#[derive(Deserialize)]
pub struct NewShortcut {
    label: String,
    kind: String,
    value: String,
}

pub async fn add_shortcut(State(s): State<AppState>, Json(r): Json<NewShortcut>) -> Answer {
    launchpad::add(&s, &r.label, &r.kind, &r.value).map(Json)
}

pub async fn delete_shortcut(State(s): State<AppState>, Path(id): Path<i64>) -> StatusCode {
    done(launchpad::delete(&s, id))
}

#[derive(Deserialize)]
pub struct OpenReq {
    /// {blank name: value}
    #[serde(default)]
    values: HashMap<String, String>,
}

pub async fn open_shortcut(State(s): State<AppState>, Path(id): Path<i64>, Json(r): Json<OpenReq>) -> Answer {
    launchpad::open(&s, id, &r.values).map(Json)
}

pub async fn list_notes(State(s): State<AppState>) -> Answer {
    notes::list(&s).map(Json)
}

#[derive(Deserialize)]
pub struct NoteReq {
    text: String,
}

pub async fn create_note(State(s): State<AppState>, Json(r): Json<NoteReq>) -> Answer {
    notes::add(&s, &r.text).map(Json)
}

pub async fn edit_note(State(s): State<AppState>, Path(id): Path<i64>, Json(r): Json<NoteReq>) -> Answer {
    notes::update(&s, id, &r.text).map(Json)
}

pub async fn remove_note(State(s): State<AppState>, Path(id): Path<i64>) -> StatusCode {
    done(notes::delete(&s, id))
}

pub async fn clock(State(s): State<AppState>) -> Answer {
    Ok(Json(clock::get(&s)))
}

/// POST /clock/{in|out|pause|snooze|skip|back}, body {note?, minutes?} (used by "in").
pub async fn clock_action(State(s): State<AppState>, Path(action): Path<String>, Json(b): Json<Value>) -> Answer {
    clock::apply(&s, &action, b["note"].as_str().unwrap_or(""), b["minutes"].as_i64()).map(Json)
}

pub async fn learn(State(s): State<AppState>) -> Answer {
    study::list(&s).map(Json)
}

#[derive(Deserialize)]
pub struct NewSubject {
    name: String,
}

pub async fn new_subject(State(s): State<AppState>, Json(r): Json<NewSubject>) -> Answer {
    study::new_subject(&s, &r.name).map(Json)
}

#[derive(Deserialize)]
pub struct SourceQ {
    name: String,
}

/// POST /learn/{subject}/upload?name=notes.pdf with the file as the raw body: becomes the next unit.
pub async fn add_source(State(s): State<AppState>, Path(subject): Path<String>, Query(q): Query<SourceQ>, body: Bytes) -> Answer {
    study::add_source(&s, &subject, &q.name, &body).map(Json)
}

#[derive(Deserialize)]
pub struct Note {
    title: String,
    text: String,
}

pub async fn add_note(State(s): State<AppState>, Path(subject): Path<String>, Json(r): Json<Note>) -> Answer {
    study::add_note(&s, &subject, &r.title, &r.text).map(Json)
}

pub async fn reveal_subject(State(s): State<AppState>, Path(subject): Path<String>) -> Answer {
    study::reveal(&s, &subject).map(Json)
}

pub async fn study(State(s): State<AppState>) -> Answer {
    Ok(Json(study::current(&s)))
}

/// POST /study/{start|reveal|answer|grade|stop}, body {subject?, text?, grade?}.
pub async fn study_action(State(s): State<AppState>, Path(action): Path<String>, Json(b): Json<Value>) -> Answer {
    study::act(&s, &action, &b, "ui").map(Json)
}

#[derive(Deserialize)]
pub struct OpenTargetReq {
    pub target: String,
}

/// Extensions that Windows ShellExecuteW("open") would execute instead of opening in a viewer.
/// Files with these extensions are revealed in Explorer rather than launched.
const EXECUTABLE_EXTENSIONS: &[&str] = &[
    "exe", "bat", "cmd", "com", "msi", "msp", "mst", "scr", "pif", "cpl", "hta", "lnk", "url",
    "ps1", "ps2", "psc1", "psm1", "psd1", "vbs", "vbe", "js", "jse", "wsf", "wsh", "reg", "inf",
    "jar", "msc", "appref-ms", "application", "gadget", "dll", "sys", "drv", "ocx", "scf", "sh",
];

fn is_executable_file(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| {
            let ext = e.to_ascii_lowercase();
            EXECUTABLE_EXTENSIONS.contains(&ext.as_str())
        })
        .unwrap_or(false)
}

/// POST /api/open: opens an external URL in the default browser, or reveals/opens a local file.
/// Executable/script files are never launched via ShellExecuteW — they are only revealed in Explorer.
pub async fn open_target(State(s): State<AppState>, Json(r): Json<OpenTargetReq>) -> Answer {
    let t = r.target.trim();
    if t.is_empty() {
        return Err(Error::Bad("Target is required".into()));
    }
    if t.starts_with("http://") || t.starts_with("https://") || t.starts_with("mailto:") {
        if !crate::domain::shortcuts::openable(t) {
            return Err(Error::Bad("Invalid or unsafe URL".into()));
        }
        crate::infra::os::open_url(t).map_err(e500)?;
        return Ok(Json(json!({ "opened": t })));
    }
    let links: Vec<std::path::PathBuf> = crate::infra::db::list_links(&s.db.lock())
        .map_err(e500)?
        .iter()
        .filter_map(|l| l["path"].as_str().map(std::path::PathBuf::from))
        .collect();

    let clean = if let Some(stripped) = t.strip_prefix("file:///") {
        stripped
    } else if let Some(stripped) = t.strip_prefix("file://") {
        stripped
    } else if let Some(stripped) = t.strip_prefix("file:/") {
        stripped
    } else {
        t
    };
    let clean = clean.split(['#', '?']).next().unwrap_or(clean).trim().replace("%20", " ");

    let full = if let Some(resolved) = files::resolve_path(&s, t, &links) {
        resolved
    } else {
        let p = std::path::PathBuf::from(&clean);
        if p.is_dir() {
            std::fs::canonicalize(&p).unwrap_or(p)
        } else if s.ws.join(&p).is_dir() {
            let jp = s.ws.join(&p);
            std::fs::canonicalize(&jp).unwrap_or(jp)
        } else {
            return Err(Error::NotFound(format!("File or directory not found: {clean}")));
        }
    };

    if full.is_dir() {
        crate::infra::os::reveal(&full).map_err(e500)?;
    } else if full.exists() {
        if !files::allowed(&full, &s.ws, &links) || is_executable_file(&full) {
            crate::infra::os::reveal(&full).map_err(e500)?;
        } else if crate::infra::os::open_url(&full.to_string_lossy()).is_err() {
            crate::infra::os::reveal(&full).map_err(e500)?;
        }
    } else {
        return Err(Error::NotFound(format!("File not found: {clean}")));
    }
    Ok(Json(json!({ "opened": t })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn executable_extensions_are_never_launched() {
        for bad in ["tool.exe", "run.BAT", "script.ps1", "evil.vbs", "shortcut.lnk", "drop.msi", "a.cmd"] {
            assert!(is_executable_file(Path::new(bad)), "should block {bad}");
        }
        for ok in ["notes.md", "report.pdf", "photo.png", "main.rs", "doc.docx"] {
            assert!(!is_executable_file(Path::new(ok)), "should allow {ok}");
        }
    }
}
