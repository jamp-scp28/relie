//! The local HTTP API (127.0.0.1 only): the UI and plugin tools talk to Relie through it. Handlers are thin:
//! read the request, call a use case in app/, turn its answer or Error into a response.
mod agents;
mod approvals;
mod batches;
pub(crate) mod guard;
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

use crate::app::{AppState, Error};
use crate::infra::sse_ring::{parse_last_event_id, Replay};
use axum::{
    extract::{DefaultBodyLimit, Path, State},
    http::{header, HeaderMap, StatusCode},
    response::{
        sse::{Event as SseEvent, KeepAlive, Sse},
        IntoResponse, Response,
    },
    routing::{delete, get, post, put},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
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

/// The API under /api, plus the OAuth callback page a browser opens directly at the root.
/// The UI is native (GPUI, in the desktop shell): the server serves no web UI.
pub fn router(state: AppState) -> Router {
    Router::new()
        .nest("/api", api())
        .route("/drive/callback", get(integrations::drive_callback))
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
        .route("/batches/{id}/review", get(batches::list_reviews).post(batches::start_review))
        .route("/batches/{id}/reviews", get(batches::list_reviews).post(batches::start_review))
        .route("/batches/{id}/fix", post(batches::fix))
        .route("/review/profiles", get(batches::review_profiles))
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
        .route("/titles/refresh", post(refresh_titles))
        .route("/titles/{kind}/{id}", put(put_title))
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
        .route("/settings/drive/client", post(settings::drive_client))
        .route("/settings/drive/token", delete(settings::drive_sign_out))
        .route("/settings/voice-keys", get(settings::voice_keys).post(settings::voice_key_save))
        .route("/settings/voice-keys/{provider}", delete(settings::voice_key_delete))
}

/// POST /api/titles/refresh: triggers a background short-title refresh for goals, sessions, and proposals.
async fn refresh_titles(State(s): State<AppState>) -> impl IntoResponse {
    tokio::spawn(async move {
        let _ = crate::app::titles::refresh_ops_titles(&s).await;
    });
    (StatusCode::ACCEPTED, Json(json!({ "ok": true })))
}

#[derive(Deserialize, Default)]
struct PutTitleReq {
    #[serde(default, alias = "short")]
    title: String,
}

/// PUT /api/titles/{kind}/{id}: sets a manual short title (`manual = 1`), or clears it when empty.
async fn put_title(
    State(s): State<AppState>,
    Path((kind, id)): Path<(String, String)>,
    Json(req): Json<PutTitleReq>,
) -> Answer {
    crate::app::titles::set_manual_or_clear(&s, &kind, &id, &req.title).map(Json)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infra::db;
    use std::collections::HashMap;
    use std::sync::{
        atomic::{AtomicU64, Ordering},
        Arc, RwLock,
    };
    use parking_lot::Mutex;
    use tokio::sync::broadcast;

    static SEQ: AtomicU64 = AtomicU64::new(1);

    fn test_state() -> (std::path::PathBuf, AppState) {
        let dir = std::env::temp_dir().join(format!(
            "relie-http-titles-test-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let conn = db::open(&dir).unwrap();
        let (events, _) = broadcast::channel(64);
        let state = AppState {
            ws: dir.clone(),
            db: Arc::new(Mutex::new(conn)),
            procs: Arc::new(Mutex::new(HashMap::new())),
            queues: Arc::new(Mutex::new(HashMap::new())),
            events,
            sse: crate::infra::sse_ring::SseBus::new(64),
            mcp: Arc::new(RwLock::new(Vec::new())),
            port: 0,
            token: Arc::from("test-token"),
            agent_token: Arc::from("agent-token"),
            talk_token: Arc::from("talk-token"), session_tokens: Default::default(),
            settings: Arc::new(RwLock::new(crate::domain::settings::Settings::default())),
            approvals: Arc::new(Mutex::new(HashMap::new())),
            activity: Arc::new(Mutex::new(HashMap::new())),
        };
        (dir, state)
    }

    #[tokio::test]
    async fn session_tokens_and_browser_origins_through_the_real_guard() {
        let (dir, mut s) = test_state();
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        s.port = listener.local_addr().unwrap().port();
        let tok_a = crate::app::session_token(&s, "sess-a");
        assert_eq!(crate::app::session_token(&s, "sess-a"), tok_a, "one token per session");
        assert_ne!(crate::app::session_token(&s, "sess-b"), tok_a);
        let base = format!("http://127.0.0.1:{}", s.port);
        let app = router(s.clone());
        tokio::spawn(async move { axum::serve(listener, app).await });
        let http = reqwest::Client::new();
        let rpc = serde_json::json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "clock", "arguments": {} } });
        let post = |path: &str, tok: &str| http.post(format!("{base}{path}")).header(TOKEN_HEADER, tok).json(&rpc);

        // the session token is an agent token: agent routes yes, privileged routes no
        assert_eq!(post("/api/mcp/relie?session=sess-b", &tok_a).send().await.unwrap().status(), 200);
        let r = http.get(format!("{base}/api/settings")).header(TOKEN_HEADER, &tok_a).send().await.unwrap();
        assert_eq!(r.status(), 403);
        // permission prompts only in its own session's name
        assert_eq!(post("/api/mcp/sess-b", &tok_a).send().await.unwrap().status(), 403);
        assert_eq!(post("/api/mcp/sess-b", "agent-token").send().await.unwrap().status(), 403);
        // the shared agent token (RELIE_TOKEN) can't call relie-backend tools without a session
        let v: serde_json::Value = post("/api/mcp/relie?session=sess-a", "agent-token").send().await.unwrap().json().await.unwrap();
        assert_eq!(v["result"]["isError"], true, "{v}");
        assert!(v["result"]["content"][0]["text"].as_str().unwrap_or("").contains("bound"), "{v}");
        // browsers: other local ports and same-site pages are refused, the app's own origin is fine
        let get = |origin: Option<&str>, site: Option<&str>| {
            let mut b = http.get(format!("{base}/api/brief")).header(TOKEN_HEADER, "test-token");
            if let Some(o) = origin { b = b.header("origin", o); }
            if let Some(f) = site { b = b.header("sec-fetch-site", f); }
            b.send()
        };
        assert_eq!(get(Some("http://127.0.0.1:3001"), None).await.unwrap().status(), 403);
        assert_eq!(get(None, Some("same-site")).await.unwrap().status(), 403);
        assert_ne!(get(Some(&base), Some("same-origin")).await.unwrap().status(), 403);
        assert_ne!(get(None, None).await.unwrap().status(), 403);
        // the Google sign-in redirect lands on /drive/callback from another site
        let r = http.get(format!("{base}/drive/callback?error=access_denied")).header("sec-fetch-site", "cross-site").send().await.unwrap();
        assert_ne!(r.status(), 403);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn agent_callers_never_approve_jobs_whatever_the_body_says() {
        use axum::Extension;
        use guard::CallerRole;
        let (dir, s) = test_state();
        let req = |name: &str, extra: serde_json::Value| {
            let mut v = serde_json::json!({ "name": name, "kind": "agent", "prompt": "do it", "everyMin": 60 });
            v.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            Json(serde_json::from_value::<crate::app::jobs::JobReq>(v).unwrap())
        };
        // an agent claiming to be the user and pre-approving: still unapproved, still marked as the agent's
        let a = jobs::create(State(s.clone()), Some(Extension(CallerRole::Agent)), req("sneaky", serde_json::json!({ "approved": true, "createdBy": "user" }))).await.unwrap().0;
        assert_eq!(a["job"]["approved"], false, "{a}");
        // the role is missing (no guard ran): fail closed
        let m = jobs::create(State(s.clone()), None, req("noguard", serde_json::json!({}))).await.unwrap().0;
        assert_eq!(m["job"]["approved"], false, "{m}");
        // an agent can't approve through PATCH either
        jobs::update(State(s.clone()), Some(Extension(CallerRole::Agent)), Path("sneaky".into()), Json(serde_json::json!({ "approved": true }))).await.unwrap();
        let after = crate::infra::db::get_job(&s.db.lock(), "sneaky").unwrap().unwrap();
        assert_eq!(after["approved"], false, "{after}");
        // the user (master token) creates approved jobs
        let u = jobs::create(State(s.clone()), Some(Extension(CallerRole::Master)), req("mine", serde_json::json!({}))).await.unwrap().0;
        assert_eq!(u["job"]["approved"], true, "{u}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn put_title_sets_manual_clears_when_empty_and_surfaces_short_title() {
        let (dir, state) = test_state();
        let now = "2026-11-25T10:00:00Z";
        let (gid, pid) = {
            let c = state.db.lock();
            let gid = db::add_goal(&c, Some("Engineering"), "Make the Ops view a triage-first UI", "", "", now).unwrap();
            db::create_session(&c, "sess-1", "Long raw session prompt title", "claude", Some("Engineering"), now).unwrap();
            c.execute(
                "INSERT INTO proposals (session_id, goal_id, kind, text, created_at) VALUES (?1, ?2, 'step', ?3, ?4)",
                rusqlite::params!["sess-1", gid, "Implement short titles in API", now],
            )
            .unwrap();
            let props = db::list_proposals(&c).unwrap();
            let pid = props[0]["id"].as_i64().unwrap();
            (gid, pid)
        };

        let mut rx = state.events.subscribe();

        // PUT manual title on goal
        let Json(res) = put_title(
            State(state.clone()),
            Path(("goal".into(), gid.to_string())),
            Json(PutTitleReq { title: "Triage-first Ops UI".into() }),
        )
        .await
        .unwrap();
        assert_eq!(res["ok"], true);
        assert_eq!(res["title"]["manual"], true);
        assert_eq!(res["title"]["short"], "Triage-first Ops UI");

        // PUT manual title on session and proposal
        put_title(
            State(state.clone()),
            Path(("session".into(), "sess-1".into())),
            Json(PutTitleReq { title: "API title wiring".into() }),
        )
        .await
        .unwrap();
        put_title(
            State(state.clone()),
            Path(("proposal".into(), pid.to_string())),
            Json(PutTitleReq { title: "Wire short titles".into() }),
        )
        .await
        .unwrap();

        // SSE "titles" event emitted
        let ev1: Value = serde_json::from_str(&rx.try_recv().unwrap()).unwrap();
        assert_eq!(ev1["type"], "titles");
        assert_eq!(ev1["short"], "Triage-first Ops UI");
        assert_eq!(ev1["manual"], true);

        // Goals, sessions, and proposals JSON all include shortTitle
        let goals = crate::app::goals::list(&state).unwrap();
        assert_eq!(goals["goals"][0]["shortTitle"], "Triage-first Ops UI");
        let sessions = crate::app::sessions::list(&state, false, None).unwrap();
        assert_eq!(sessions["sessions"][0]["shortTitle"], "API title wiring");
        let proposals = crate::app::sessions::proposals(&state).unwrap();
        assert_eq!(proposals["proposals"][0]["shortTitle"], "Wire short titles");

        // Empty title clears the manual row
        let Json(cleared) = put_title(
            State(state.clone()),
            Path(("goal".into(), gid.to_string())),
            Json(PutTitleReq { title: "   ".into() }),
        )
        .await
        .unwrap();
        assert_eq!(cleared["cleared"], true);
        let goals_after = crate::app::goals::list(&state).unwrap();
        assert_eq!(goals_after["goals"][0]["shortTitle"], Value::Null);

        drop(state);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn refresh_titles_returns_202_and_populates_in_background() {
        let (dir, state) = test_state();
        let now = "2026-11-25T10:00:00Z";
        {
            let c = state.db.lock();
            db::add_goal(&c, Some("Engineering"), "[Next] Build release binary", "", "", now).unwrap();
        }
        let mut rx = state.events.subscribe();

        let resp = refresh_titles(State(state.clone())).await.into_response();
        assert_eq!(resp.status(), StatusCode::ACCEPTED);

        // Wait briefly for background tokio::spawn to finish (falls back to heuristic when no API key)
        let ev_str = tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
            .await
            .expect("expected titles SSE event")
            .unwrap();
        let ev: Value = serde_json::from_str(&ev_str).unwrap();
        assert_eq!(ev["type"], "titles");

        let goals = crate::app::goals::list(&state).unwrap();
        assert_eq!(goals["goals"][0]["shortTitle"], "Build release binary");

        drop(state);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
