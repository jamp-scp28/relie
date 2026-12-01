//! Relie server. Onion layout, dependencies point inward:
//!   api/     ways in: the local HTTP API (UI, plugin tools)
//!   app/     use cases: what Relie does (sessions, library, clock, study, ...)
//!   infra/   the outside world: SQLite, agent CLIs, pandoc, Google Drive, plugins on disk
//!   domain/  rules: pure logic, no I/O
//!
//! A library so the dev binary (main.rs, run by start.ps1) and the desktop app run the same server.
//! Paths that default to this source tree are overridable by env: RELIE_PLUGINS, RELIE_TEMPLATE.
mod api;
mod app;
mod domain;
mod infra;

use app::AppState;
use parking_lot::Mutex;
use std::{
    future::Future,
    path::PathBuf,
    sync::Arc,
};

/// Opens the workspace, binds the port and starts the background jobs. Returns the port it listens on, the launch
/// token and the server future (await or spawn it). RELIE_PORT must be free if set; otherwise 7777, else any free port.
pub fn open_url(url: &str) -> std::io::Result<()> {
    infra::os::open_url(url)
}

/// Captures the active Windows screen context (foreground window, cursor, controls) for Point & Ask.
pub fn capture_screen_context() -> serde_json::Value {
    serde_json::to_value(app::screen::capture_context()).unwrap_or_default()
}

pub async fn start() -> (u16, String, impl Future<Output = ()>) {
    // RELIE_WORKSPACE, else the folder chosen in Settings, else ../workspace (running from source)
    let ws = std::env::var("RELIE_WORKSPACE").map(PathBuf::from).ok().or_else(infra::settings::chosen_workspace).unwrap_or_else(|| PathBuf::from("../workspace"));
    // absolute, not canonicalize: avoids Windows \\?\ paths leaking into agent prompts.
    let ws = std::path::absolute(&ws).expect("bad workspace path");
    if !ws.is_dir() {
        infra::settings::copy_tree(&infra::settings::template_dir(), &ws).expect("create the workspace from workspace.example");
        println!("[relie] created a new workspace at {}", ws.display());
    }
    infra::plugins::migrate_from_packs(&ws);
    let (settings, _) = infra::settings::load(&ws);

    let listener = match std::env::var("RELIE_PORT").ok().and_then(|p| p.parse::<u16>().ok()) {
        Some(p) => tokio::net::TcpListener::bind(("127.0.0.1", p)).await.expect("bind RELIE_PORT"),
        None => match tokio::net::TcpListener::bind(("127.0.0.1", 7777)).await {
            Ok(l) => l,
            Err(_) => tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.expect("bind a free port"),
        },
    };
    let port = listener.local_addr().expect("local addr").port();
    // ponytail: the Drive OAuth redirect reads RELIE_PORT; set it once here, before anything else reads it.
    std::env::set_var("RELIE_PORT", port.to_string());

    let token = infra::secrets::write_api_access(&ws, port).expect("write secrets/api.json");
    let mut conn = infra::db::open(&ws).expect("open relie.db");
    let docs = infra::db::rescan_library(&mut conn, &ws).expect("index library");
    let swept = app::files::sweep_scratch(&ws, std::time::Duration::from_secs(app::files::SCRATCH_DAYS * 86_400));
    if swept > 0 {
        println!("[relie] removed {swept} stale scratch folder(s)");
    }
    let state = AppState {
        ws: ws.clone(),
        db: Arc::new(Mutex::new(conn)),
        procs: Default::default(),
        events: tokio::sync::broadcast::channel(1024).0,
        sse: Default::default(),
        mcp: Default::default(),
        port,
        token: token.clone().into(),
        agent_token: infra::secrets::random_token().into(),
        talk_token: infra::secrets::random_token().into(), session_tokens: Default::default(),
        settings: Arc::new(std::sync::RwLock::new(settings)),
        approvals: Default::default(),
        queues: Default::default(),
        activity: Default::default(),
    };
    app::sessions::watch_mcp(state.clone());
    app::tasks::start_reminder_clock(state.clone());
    app::clock::start_clock(state.clone());
    app::jobs::start_jobs(state.clone());
    app::limits::start_limits(state.clone());
    app::autopilot::spawn(state.clone());
    app::models::watch(state.clone());
    app::talking::start(state.clone());
    tokio::spawn(infra::voice::remove_stale_agy_relie_mcp());
    // Local voice models (Parakeet/Kokoro) load lazily via /voice/warm, /voice/duck, and narration hooks.
    app::voice::start_gpu_model_unloader();

    let plugins: Vec<String> = infra::plugins::scan(&ws).into_iter().map(|p| if p.private { format!("{} (private)", p.name) } else { p.name }).collect();
    println!("[relie] http://127.0.0.1:{port} · workspace {} · {docs} documents · plugins: {}", ws.display(), plugins.join(", "));
    (port, token, async move { axum::serve(listener, api::http::router(state)).await.unwrap() })
}
