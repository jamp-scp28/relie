//! Relie server. Onion layout, dependencies point inward:
//!   api/     ways in: the local HTTP API (UI, pack tools) and the Telegram bot
//!   app/     use cases: what Relie does (sessions, library, clock, study, ...)
//!   infra/   the outside world: SQLite, agent CLIs, Whisper, pandoc, Google Drive, Telegram, packs on disk
//!   domain/  rules: pure logic, no I/O
mod api;
mod app;
mod domain;
mod infra;

use app::AppState;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

#[tokio::main]
async fn main() {
    // RELIE_WORKSPACE, else the folder chosen in Settings, else ../workspace (running from source)
    let ws = std::env::var("RELIE_WORKSPACE").map(PathBuf::from).ok().or_else(infra::settings::chosen_workspace).unwrap_or_else(|| PathBuf::from("../workspace"));
    // absolute, not canonicalize: avoids Windows \\?\ paths leaking into agent prompts.
    let ws = std::path::absolute(&ws).expect("bad workspace path");
    if !ws.is_dir() {
        infra::settings::copy_tree(&infra::settings::template_dir(), &ws).expect("create the workspace from workspace.example");
        println!("[relie] created a new workspace at {}", ws.display());
    }
    let (settings, _) = infra::settings::load(&ws);

    let port: u16 = std::env::var("RELIE_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(7777);
    let token = infra::secrets::write_api_access(&ws, port).expect("write secrets/api.json");
    let mut conn = infra::db::open(&ws).expect("open relie.db");
    let docs = infra::db::rescan_library(&mut conn, &ws).expect("index library");
    let state = AppState {
        ws: ws.clone(),
        db: Arc::new(Mutex::new(conn)),
        procs: Default::default(),
        events: tokio::sync::broadcast::channel(1024).0,
        mcp: Default::default(),
        port,
        token: token.into(),
        settings: Arc::new(std::sync::RwLock::new(settings)),
    };
    app::sessions::watch_mcp(state.clone());
    app::tasks::start_reminder_clock(state.clone());
    app::clock::start_clock(state.clone());
    api::telegram::start(state.clone());

    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.expect("bind port");
    let packs: Vec<String> = infra::packs::scan(&ws).into_iter().map(|p| if p.private { format!("{} (private)", p.name) } else { p.name }).collect();
    println!("[relie] http://127.0.0.1:{port} · workspace {} · {docs} documents · packs: {}", ws.display(), packs.join(", "));
    axum::serve(listener, api::http::router(state)).await.unwrap();
}
