//! Persistent memories API: list (with search + project scope), save, edit, delete.
//! Every change emits `{"type":"memories_changed"}` so open UIs refresh.
use super::{done, Answer};
use crate::app::{bad, e500, emit, AppState, Error};
use crate::infra::db::{self, Memory, MEMORY_PROMPT_CAP};
use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    Json,
};
use serde::{Deserialize, Deserializer};
use serde_json::json;

#[derive(Deserialize, Default)]
pub struct ListQ {
    /// Case-insensitive substring over key, content, kind and project.
    q: Option<String>,
    /// Project scope: that project's memories plus global ones (what an agent in it would see).
    project: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateReq {
    key: String,
    content: String,
    #[serde(default)]
    kind: String,
    project: Option<String>,
    source_session: Option<String>,
}

#[derive(Deserialize)]
pub struct PatchReq {
    key: Option<String>,
    content: Option<String>,
    kind: Option<String>,
    /// Absent: keep. `null` or `""`: make global. A string: move to that project.
    #[serde(default, deserialize_with = "present")]
    project: Option<Option<String>>,
}

/// Distinguishes a field that is present-but-null from one that is absent.
fn present<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Option<String>>, D::Error> {
    Option::<String>::deserialize(d).map(Some)
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339()
}

/// Maps db errors: our validation errors → 400, unique (scope, key) collisions → 409.
fn db_err(e: rusqlite::Error) -> Error {
    match &e {
        rusqlite::Error::InvalidParameterName(m) => bad(m.clone()),
        rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::ConstraintViolation => {
            Error::Conflict("A memory with that key already exists in that scope".into())
        }
        _ => e500(e),
    }
}

fn matches(m: &Memory, needle: &str) -> bool {
    m.key.to_lowercase().contains(needle)
        || m.content.to_lowercase().contains(needle)
        || m.kind.to_lowercase().contains(needle)
        || m.project.as_deref().is_some_and(|p| p.to_lowercase().contains(needle))
}

/// Filters by `q` and measures the briefing block for the (unfiltered) scope.
fn shape(all: Vec<Memory>, q: Option<&str>) -> serde_json::Value {
    let prompt_chars = db::format_memories_block(&all, MEMORY_PROMPT_CAP).chars().count();
    let total = all.len();
    let needle = q.map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty());
    let memories: Vec<Memory> = match needle {
        Some(n) => all.into_iter().filter(|m| matches(m, &n)).collect(),
        None => all,
    };
    json!({ "memories": memories, "total": total, "promptChars": prompt_chars, "promptCap": MEMORY_PROMPT_CAP })
}

/// GET /memories?q=&project=
pub async fn list(State(s): State<AppState>, Query(q): Query<ListQ>) -> Answer {
    let all = db::list_memories(&s.db.lock().unwrap(), q.project.as_deref()).map_err(e500)?;
    Ok(Json(shape(all, q.q.as_deref())))
}

/// POST /memories: upsert by (project, key).
pub async fn create(State(s): State<AppState>, Json(r): Json<CreateReq>) -> Answer {
    let m = db::upsert_memory(
        &s.db.lock().unwrap(),
        &r.key,
        &r.content,
        &r.kind,
        r.project.as_deref(),
        r.source_session.as_deref(),
        &now(),
    )
    .map_err(db_err)?;
    emit(&s, json!({ "type": "memories_changed" }));
    Ok(Json(json!({ "memory": m })))
}

/// PATCH /memories/{id}
pub async fn update(State(s): State<AppState>, Path(id): Path<i64>, Json(r): Json<PatchReq>) -> Answer {
    let m = db::update_memory_by_id(
        &s.db.lock().unwrap(),
        id,
        r.key.as_deref(),
        r.content.as_deref(),
        r.kind.as_deref(),
        r.project.as_ref().map(|p| p.as_deref()),
        &now(),
    )
    .map_err(db_err)?
    .ok_or_else(|| Error::NotFound("No such memory".into()))?;
    emit(&s, json!({ "type": "memories_changed" }));
    Ok(Json(json!({ "memory": m })))
}

/// DELETE /memories/{id}: 204, or 404 when there was no such memory.
pub async fn delete_memory(State(s): State<AppState>, Path(id): Path<i64>) -> Result<StatusCode, Error> {
    let found = db::delete_memory(&s.db.lock().unwrap(), id).map_err(e500)?;
    if found {
        emit(&s, json!({ "type": "memories_changed" }));
    }
    Ok(done(found))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mem(id: i64, key: &str, content: &str, project: Option<&str>) -> Memory {
        Memory {
            id,
            key: key.into(),
            content: content.into(),
            kind: "fact".into(),
            project: project.map(Into::into),
            source_session: None,
            created_at: "t".into(),
            updated_at: "t".into(),
        }
    }

    #[test]
    fn memories_list_filters_by_q_and_reports_prompt_budget() {
        let all = vec![mem(1, "editor", "Neovim", None), mem(2, "db", "SQLite WAL", Some("relie"))];
        let v = shape(all.clone(), Some("  sqlite "));
        assert_eq!(v["memories"].as_array().unwrap().len(), 1);
        assert_eq!(v["memories"][0]["key"], "db");
        assert_eq!(v["total"], 2);
        assert_eq!(v["promptCap"], 2400);
        let expected = db::format_memories_block(&all, MEMORY_PROMPT_CAP).chars().count();
        assert_eq!(v["promptChars"], expected);
        assert!(expected > 0);

        // Project names match too; an empty q returns everything.
        assert_eq!(shape(all.clone(), Some("RELIE"))["memories"].as_array().unwrap().len(), 1);
        assert_eq!(shape(all, Some(""))["memories"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn memories_patch_distinguishes_null_from_absent_project() {
        let absent: PatchReq = serde_json::from_str(r#"{"content":"x"}"#).unwrap();
        assert_eq!(absent.project, None);
        let null: PatchReq = serde_json::from_str(r#"{"project":null}"#).unwrap();
        assert_eq!(null.project, Some(None));
        let set: PatchReq = serde_json::from_str(r#"{"project":"relie"}"#).unwrap();
        assert_eq!(set.project, Some(Some("relie".into())));
    }

    #[test]
    fn memories_db_errors_map_to_status() {
        let c = rusqlite::Connection::open_in_memory().unwrap();
        db::ensure_memories_table(&c).unwrap();
        db::upsert_memory(&c, "a", "1", "", None, None, "t").unwrap();
        let b = db::upsert_memory(&c, "b", "2", "", None, None, "t").unwrap();
        let clash = db::update_memory_by_id(&c, b.id, Some("A"), None, None, None, "t").unwrap_err();
        assert!(matches!(db_err(clash), Error::Conflict(_)));
        let empty = db::upsert_memory(&c, " ", "x", "", None, None, "t").unwrap_err();
        assert!(matches!(db_err(empty), Error::Bad(_)));
    }
}
