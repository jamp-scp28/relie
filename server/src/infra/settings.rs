//! Where settings live: workspace/settings.json (missing = first run), and which folder is the workspace:
//! RELIE_WORKSPACE, else the pointer in %APPDATA%\Relie\config.json, else ../workspace (running from source).
use crate::domain::settings::Settings;
use std::path::{Path, PathBuf};

fn file(ws: &Path) -> PathBuf {
    ws.join("settings.json")
}

/// The settings, and whether the file existed (no file = the setup wizard hasn't run yet).
pub fn load(ws: &Path) -> (Settings, bool) {
    match std::fs::read(file(ws)) {
        Ok(bytes) => {
            let raw: serde_json::Value = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
            let has_chain = raw.get("ttsProviders").is_some();
            let mut s: Settings = serde_json::from_value(raw).unwrap_or_default();
            if s.stt_provider == "whisper" || s.stt_provider == "browser" {
                s.stt_provider = "auto".into(); // local Whisper & WebView STT were removed
            }
            if s.tts_provider == "browser" {
                s.tts_provider = "windows".into(); // WebView TTS offloaded to Rust server
            }
            if (!has_chain || s.tts_providers.is_empty()) && s.tts_provider != "off" {
                s.tts_providers = vec![s.tts_provider.clone()];
            }
            (s, true)
        }
        Err(_) => (Settings::default(), false),
    }
}

pub fn save(ws: &Path, s: &Settings) -> std::io::Result<()> {
    std::fs::write(file(ws), serde_json::to_vec_pretty(s)?)
}

fn pointer() -> Option<PathBuf> {
    std::env::var("APPDATA").ok().map(|a| Path::new(&a).join("Relie").join("config.json"))
}

/// The workspace folder chosen in Settings, if any.
pub fn chosen_workspace() -> Option<PathBuf> {
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(pointer()?).ok()?).ok()?;
    v["workspace"].as_str().map(PathBuf::from)
}

pub fn choose_workspace(ws: &Path) -> std::io::Result<()> {
    let p = pointer().ok_or_else(|| std::io::Error::other("APPDATA isn't set"))?;
    std::fs::create_dir_all(p.parent().unwrap())?;
    std::fs::write(p, serde_json::json!({ "workspace": ws }).to_string())
}

/// The folder a new workspace starts from (relie/workspace.example).
pub fn template_dir() -> PathBuf {
    std::env::var("RELIE_TEMPLATE").map(Into::into).unwrap_or_else(|_| Path::new(env!("CARGO_MANIFEST_DIR")).join("../workspace.example"))
}

/// Copies a folder tree (a new workspace from the template). Never overwrites a file that's there.
pub fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)?.flatten() {
        let dest = to.join(e.file_name());
        if e.path().is_dir() {
            copy_tree(&e.path(), &dest)?;
        } else if !dest.exists() {
            std::fs::copy(e.path(), dest)?;
        }
    }
    Ok(())
}

/// The model menus (workspace/models.json); missing or unreadable = the built-in seed.
pub fn load_models(ws: &Path) -> crate::domain::models::ModelList {
    std::fs::read(ws.join("models.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn save_models(ws: &Path, m: &crate::domain::models::ModelList) -> std::io::Result<()> {
    std::fs::write(ws.join("models.json"), serde_json::to_vec_pretty(m)?)
}
