//! The local HTTP API (127.0.0.1 only): the UI and plugin tools talk to Relie through it. Handlers are thin:
//! read the request, call a use case in app/, turn its answer or Error into a response.
mod agents;
mod approvals;
mod batches;
mod guard;
pub use guard::TOKEN_HEADER;
mod integrations;
mod jobs;
mod library;
mod mcp;
mod memories;
mod relie_mcp;
mod plugins;
mod planning;
mod settings;
mod surfaces;
mod telegram_setup;

use crate::app::{AppState, Error};
use crate::infra::sse_ring::{parse_last_event_id, Replay};
use axum::{
    extract::{DefaultBodyLimit, State},
    http::{header, HeaderMap, StatusCode},
    response::{
        sse::{Event as SseEvent, KeepAlive, Sse},
        IntoResponse, Response,
    },
    routing::{delete, get, post},
    Json, Router,
};
use serde_json::Value;
use std::convert::Infallible;
use tokio_stream::{wrappers::BroadcastStream, StreamExt};

/// Largest file the UI can upload in one request (the UI's proxy buffers up to the same size: ui/next.config.ts).
const UPLOAD_MAX: usize = 200 * 1024 * 1024;

/// What most handlers answer: JSON, or an Error mapped to its status code.
type Answer = Result<Json<Value>, Error>;

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let code = match self {
            Error::Bad(_) => StatusCode::BAD_REQUEST,
            Error::NotFound(_) => StatusCode::NOT_FOUND,
            Error::Conflict(_) => StatusCode::CONFLICT,
            Error::Unauthorized(_) => StatusCode::UNAUTHORIZED,
            Error::Timeout(_) => StatusCode::REQUEST_TIMEOUT,
            Error::Unprocessable(_) => StatusCode::UNPROCESSABLE_ENTITY,
            Error::Upstream(_) => StatusCode::BAD_GATEWAY,
            Error::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        };
        (code, self.to_string()).into_response()
    }
}

/// 204 when it happened, 404 when there was nothing to act on.
fn done(found: bool) -> StatusCode {
    if found { StatusCode::NO_CONTENT } else { StatusCode::NOT_FOUND }
}

/// GET /events: every app event as one SSE line ({"type":"session"|"log"|"clock"|"study"|...}).
/// Replays missed events when `Last-Event-ID` is present (or emits `{"type":"gap"}` if evicted).
/// `no-transform` stops the Next proxy from gzipping the stream; gzip buffers it and the UI never sees events.
async fn events(State(s): State<AppState>, headers: HeaderMap) -> impl IntoResponse {
    let last_id = headers.get("last-event-id").and_then(|v| v.to_str().ok()).and_then(parse_last_event_id);
    let (replay, newest, rx) = s.sse.subscribe(last_id);
    let initial: Vec<SseEvent> = match replay {
        Replay::Gap => {
            let ev = SseEvent::default().data(r#"{"type":"gap"}"#);
            vec![if newest > 0 { ev.id(newest.to_string()) } else { ev }]
        }
        Replay::Events(evts) => evts.into_iter().map(|(id, data)| SseEvent::default().id(id.to_string()).data(data)).collect(),
    };
    let live = BroadcastStream::new(rx)
        .filter_map(|m| m.ok()) // a lagging client just skips lines
        .map(|(id, data)| Ok::<_, Infallible>(SseEvent::default().id(id.to_string()).data(data)));
    let stream = tokio_stream::iter(initial.into_iter().map(Ok::<_, Infallible>)).chain(live);
    ([(header::CACHE_CONTROL, "no-cache, no-transform")], Sse::new(stream).keep_alive(KeepAlive::default()))
}

/// Where the built UI is (`next build` → ui/out): RELIE_UI, else the one in this source tree.
fn ui_dir() -> std::path::PathBuf {
    std::env::var("RELIE_UI").map(Into::into).unwrap_or_else(|_| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ui/out"))
}

/// The API under /api; pages a browser opens directly at the root; everything else is the UI's files.
pub fn router(state: AppState) -> Router {
    router_with_ui(state, ui_dir())
}

fn router_with_ui(state: AppState, ui: std::path::PathBuf) -> Router {
    Router::new()
        .nest("/api", api())
        .route("/drive/callback", get(integrations::drive_callback))
        .route("/telegram/setup", get(telegram_setup::setup_page).post(telegram_setup::setup_save))
        .route_service("/drawer", tower_http::services::ServeFile::new(ui.join("drawer.html")))
        .route_service("/drawer/", tower_http::services::ServeFile::new(ui.join("drawer.html")))
        .route_service("/island", tower_http::services::ServeFile::new(ui.join("island.html")))
        .route_service("/overlay", tower_http::services::ServeFile::new(ui.join("overlay.html")))
        .fallback_service(tower_http::services::ServeDir::new(ui))
        .layer(axum::middleware::from_fn_with_state(state.clone(), guard::check))
        .with_state(state)
}

fn api() -> Router<AppState> {
    Router::new()
        .route("/auth", get(guard::auth))
        .route("/events", get(events))
        // agents
        .route("/sessions", get(agents::list).post(agents::create))
        .route("/sessions/{id}", get(agents::get))
        .route("/sessions/{id}/messages", post(agents::send))
        .route("/sessions/{id}/stop", post(agents::stop))
        .route("/sessions/{id}/close", post(agents::close))
        .route("/sessions/{id}/queue", get(agents::get_queue))
        .route("/sessions/{id}/queue/{index}", delete(agents::remove_queue_item))
        .route("/sessions/{id}/permissions", get(agents::get_permissions).post(agents::update_permissions))
        .route("/sessions/{id}/goal", post(agents::set_session_goal))
        .route("/skills", get(agents::skills))
        .route("/services", get(agents::services))
        .route("/mcp/relie", post(relie_mcp::mcp))
        .route("/mcp/{session}", post(approvals::mcp))
        .route("/proposals", get(agents::proposals))
        .route("/proposals/{id}", delete(agents::dismiss_proposal))
        .route("/proposals/{id}/approve", post(agents::approve_proposal))
        .route("/proposals/{id}/goal", post(agents::promote_proposal))
        .route("/gates/{id}/diff", get(agents::gate_diff))
        .route("/gates/{id}/commit", post(agents::gate_commit))
        .route("/autopilot/tick", post(agents::autopilot_tick))
        .route("/batches", get(batches::list).post(batches::create))
        .route("/batches/{id}", get(batches::get))
        .route("/batches/{id}/merge", post(batches::merge))
        .route("/batches/{id}/cancel", post(batches::cancel))
        .route("/batches/{id}/resolve", post(batches::resolve))
        .route("/goals", get(agents::goals).post(agents::create_goal))
        .route("/goals/{id}", axum::routing::patch(agents::update_goal))
        .route("/goals/{id}/start", post(agents::start_for_goal))
        .route("/goals/{id}/events", get(agents::goal_events))
        .route("/goals/{id}/reopen", post(agents::reopen_goal))
        .route("/goals/{id}/items", post(agents::move_into_goal))
        .route("/brief", get(agents::brief))
        .route("/limits", get(agents::limits))
        .route("/limits/refresh", post(agents::refresh_limits))
        .route("/parked/{id}", delete(agents::dismiss_parked))
        .route("/approvals", get(approvals::list))
        .route("/approvals/{id}", post(approvals::answer))
        // A2UI surfaces (agent-driven cards/forms)
        .route("/surfaces", get(surfaces::list).post(surfaces::push))
        .route("/surfaces/actions/take", post(surfaces::take_actions))
        .route("/surfaces/{id}", get(surfaces::get).delete(surfaces::delete))
        .route("/surfaces/{id}/action", post(surfaces::action))
        .route("/projects", get(agents::projects).post(agents::update_project))
        .route("/projects/{name}", delete(agents::delete_project))
        .route("/projects/{name}/rename", post(agents::rename_project))
        .route("/projects/{name}/context", post(agents::update_project_context))
        .route("/projects/tag", post(agents::tag_project))

        // plugins hub
        .route("/plugins", get(plugins::list))
        .route("/plugins/inspect", post(plugins::inspect))
        .route("/plugins/install", post(plugins::install))
        .route("/plugins/{name}", axum::routing::patch(plugins::toggle).delete(plugins::delete_plugin))
        .route("/plugins/{name}/config", get(plugins::get_config).post(plugins::save_config).delete(plugins::delete_config))

        // mcps hub
        .route("/mcps", get(mcp::list).post(mcp::add))
        .route("/mcps/{name}", delete(mcp::delete_mcp))

        // background jobs
        .route("/jobs", get(jobs::list).post(jobs::create))
        .route("/jobs/{key}", axum::routing::patch(jobs::update).delete(jobs::delete_job))
        .route("/jobs/{key}/run", post(jobs::run_now))

        // persistent memories
        .route("/memories", get(memories::list).post(memories::create))
        .route("/memories/{id}", axum::routing::patch(memories::update).delete(memories::delete_memory))

        // library and linked folders
        .route("/library", get(library::documents))
        .route("/search", get(library::search))
        .route("/stats", get(library::stats))
        .route("/library/file", get(library::library_file))
        .route("/file", get(library::any_file))
        .route("/library/gaps", get(library::gaps))
        .route("/library/move", post(library::move_doc))
        .route("/library/trash", post(library::trash_doc))
        .route("/library/upload", post(library::upload).layer(DefaultBodyLimit::max(UPLOAD_MAX)))
        .route("/attachments", post(library::attach).layer(DefaultBodyLimit::max(UPLOAD_MAX)))
        .route("/library/folder", post(library::new_folder))
        .route("/library/reveal", post(library::reveal))
        .route("/links", get(library::links).post(library::add_link))
        .route("/links/each", post(library::add_each_link))
        .route("/links/{name}", delete(library::delete_link))
        .route("/links/{name}/files", get(library::link_files))
        .route("/links/{name}/map", get(library::link_map).post(library::build_link_map))
        .route("/links/{name}/file", get(library::link_file))
        .route("/links/{name}/move", post(library::move_link_file))
        .route("/links/{name}/trash", post(library::trash_link_file))
        // planning: priorities, launchpad, work clock, study
        .route("/tasks", get(planning::tasks).post(planning::add_task))
        .route("/tasks/{id}", axum::routing::patch(planning::update_task).delete(planning::delete_task))
        .route("/shortcuts", get(planning::shortcuts).post(planning::add_shortcut))
        .route("/shortcuts/{id}", delete(planning::delete_shortcut))
        .route("/shortcuts/{id}/open", post(planning::open_shortcut))
        .route("/open", post(planning::open_target))
        .route("/notes", get(planning::list_notes).post(planning::create_note))
        .route("/notes/{id}", axum::routing::patch(planning::edit_note).delete(planning::remove_note))
        .route("/clock", get(planning::clock))
        .route("/clock/{action}", post(planning::clock_action))
        .route("/learn", get(planning::learn))
        .route("/learn/subjects", post(planning::new_subject))
        .route("/learn/{subject}/upload", post(planning::add_source).layer(DefaultBodyLimit::max(UPLOAD_MAX)))
        .route("/learn/{subject}/note", post(planning::add_note))
        .route("/learn/{subject}/reveal", post(planning::reveal_subject))
        .route("/study", get(planning::study))
        .route("/study/{action}", post(planning::study_action))
        // integrations
        .route("/drive/status", get(integrations::drive_status))
        .route("/drive/login", post(integrations::drive_login))
        .route("/drive/upload", post(integrations::drive_upload))
        .route("/convert", post(integrations::convert))
        // up to 5 minutes of 16 kHz 16-bit audio (9.6 MB); axum's default limit is 2 MB
        .route("/transcribe", post(integrations::transcribe).layer(DefaultBodyLimit::max(10_000_000)))
        .route("/voice/status", get(integrations::voice_status))
        .route("/voice/voices", get(integrations::voice_voices))
        .route("/voice/ask", post(integrations::voice_ask))
        .route("/voice/ask/stream", post(integrations::voice_ask_stream))
        .route("/voice/speak", post(integrations::voice_speak))
        .route("/voice/kokoro/status", get(integrations::voice_kokoro_status))
        .route("/voice/kokoro/install", post(integrations::voice_kokoro_install))
        .route("/voice/parakeet/status", get(integrations::voice_parakeet_status))
        .route("/voice/parakeet/install", post(integrations::voice_parakeet_install))
        .route("/voice/warm", post(integrations::voice_warm))
        .route("/voice/dnd", post(integrations::voice_dnd))
        .route("/voice/duck", post(integrations::voice_duck))
        .route("/voice/state", post(integrations::voice_state))
        .route("/screen/context", get(integrations::screen_context))
        .route("/guide", get(integrations::guide_get))
        .route("/guide/feedback", post(integrations::guide_feedback))
        .route("/guide/clear", post(integrations::guide_clear))
        .route("/routines", get(integrations::routines_list))
        .route("/routines/{name}/run", post(integrations::routines_run))
        .route("/routines/{name}", delete(integrations::routines_delete))
        // settings and setup
        .route("/settings", get(settings::get).patch(settings::update))
        .route("/settings/workspace", post(settings::choose_workspace))
        .route("/models", get(settings::models))
        .route("/models/refresh", post(settings::refresh_models))
        .route("/settings/checks", get(settings::checks))
        .route("/settings/checks/claude", post(settings::test_claude))
        .route("/settings/telegram", get(settings::telegram).delete(settings::telegram_forget))
        .route("/settings/telegram/token", post(settings::telegram_token))
        .route("/settings/drive/client", post(settings::drive_client))
        .route("/settings/drive/token", delete(settings::drive_sign_out))
        .route("/settings/voice-keys", get(settings::voice_keys).post(settings::voice_key_save))
        .route("/settings/voice-keys/{provider}", delete(settings::voice_key_delete))
        .route("/telegram/status", get(telegram_setup::status))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[tokio::test]
    async fn drawer_route_serves_html_even_when_drawer_rsc_dir_exists() {
        let dir = std::env::temp_dir().join(format!("relie-http-drawer-test-{}", std::process::id()));
        let rsc_dir = dir.join("drawer").join("__next.drawer");
        std::fs::create_dir_all(&rsc_dir).unwrap();
        std::fs::write(dir.join("drawer.html"), "<!doctype html><div>drawer-page</div>").unwrap();
        std::fs::write(rsc_dir.join("__PAGE__.txt"), "rsc-page").unwrap();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        let state = AppState {
            ws: dir.clone(),
            db: Arc::new(Mutex::new(conn)),
            procs: Default::default(),
            queues: Default::default(),
            events: tokio::sync::broadcast::channel(8).0,
            sse: Default::default(),
            mcp: Default::default(),
            port,
            token: "test-token".into(),
            settings: Default::default(),
            approvals: Default::default(),
        };
        let app = router_with_ui(state, dir.clone());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        let base = format!("http://127.0.0.1:{port}");

        for path in ["/drawer", "/drawer?tab=projects", "/drawer/"] {
            let resp = client.get(format!("{base}{path}")).send().await.unwrap();
            assert_eq!(resp.status(), reqwest::StatusCode::OK, "path {path} should return 200");
            assert!(resp.text().await.unwrap().contains("drawer-page"));
        }

        let rsc = client.get(format!("{base}/drawer/__next.drawer/__PAGE__.txt")).send().await.unwrap();
        assert_eq!(rsc.status(), reqwest::StatusCode::OK);
        assert_eq!(rsc.text().await.unwrap(), "rsc-page");

        server.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
