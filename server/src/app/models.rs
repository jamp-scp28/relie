//! The model menus (domain::models), stored in workspace/models.json. agy's list is read from `agy models` at
//! startup and every 6 h, and on demand (POST /models/refresh, Telegram `/models`), so a new agy model shows up
//! without a release. Users can also edit models.json by hand; a refresh only replaces the agy list.
use super::{e500, e502, emit, AppState, Result};
use crate::domain::models::{self, Model, ModelList};
use crate::infra::{cli, settings as store};
use serde_json::{json, Value};
use std::time::Duration;

const REFRESH_EVERY: Duration = Duration::from_secs(6 * 60 * 60);

/// The current lists ("Default (CLI)" isn't stored: each picker adds it).
pub fn list(s: &AppState) -> ModelList {
    store::load_models(&s.ws)
}

pub fn get(s: &AppState) -> Value {
    json!(list(s))
}

/// The models for `engine` ("claude" or "agy").
pub fn for_engine(s: &AppState, engine: &str) -> Vec<Model> {
    let l = list(s);
    if engine == "claude" { l.claude } else { l.agy }
}

/// Reads `agy models` and saves its list. An empty or failed read keeps the current list.
pub async fn refresh_agy(s: &AppState) -> Result<Value> {
    static RUNNING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _one = RUNNING.lock().await;
    let run = tokio::process::Command::new(cli::agy_bin())
        .arg("models")
        .envs(cli::NO_SELF_UPDATE)
        .creation_flags(crate::infra::os::NO_WINDOW)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .output();
    let out = tokio::time::timeout(Duration::from_secs(45), run)
        .await
        .map_err(|_| e502("agy models timed out"))?
        .map_err(|e| e502(format!("agy models: {e}")))?;
    let found = models::parse_agy_models(&String::from_utf8_lossy(&out.stdout));
    if found.is_empty() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(e502(format!("agy models listed nothing: {}", err.trim().chars().take(200).collect::<String>())));
    }
    let mut l = list(s);
    let changed = l.agy != found;
    l.agy = found;
    l.agy_refreshed_at = chrono::Utc::now().timestamp();
    store::save_models(&s.ws, &l).map_err(e500)?;
    if changed {
        emit(s, json!({ "type": "models" }));
    }
    Ok(json!(l))
}

/// Keeps agy's list current in the background (startup isn't blocked; no agy installed just logs once).
pub fn watch(s: AppState) {
    tokio::spawn(async move {
        let mut warned = false;
        loop {
            if let Err(e) = refresh_agy(&s).await {
                if !warned {
                    eprintln!("[relie] models: {e}");
                    warned = true;
                }
            }
            tokio::time::sleep(REFRESH_EVERY).await;
        }
    });
}
