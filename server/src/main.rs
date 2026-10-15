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
    let ws = std::env::var("RELIE_WORKSPACE").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from("../workspace"));
    // absolute, not canonicalize: avoids Windows \\?\ paths leaking into agent prompts.
    let ws = std::path::absolute(&ws).expect("bad RELIE_WORKSPACE");
    assert!(ws.is_dir(), "workspace folder not found: {}", ws.display());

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
