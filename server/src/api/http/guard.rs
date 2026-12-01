//! Who may call the API. It listens on 127.0.0.1 only, and on top of that:
//! - Host must be this server (127.0.0.1 / localhost on our port): a web page that rebinds its own domain to
//!   127.0.0.1 still sends its domain as Host, so DNS rebinding is refused.
//! - Origin, when a browser sends one, must be this server's own origin (`http://127.0.0.1:<port>` or
//!   `http://localhost:<port>`), and `Sec-Fetch-Site` must be `same-origin` or `none`: neither another website nor a
//!   page on another local port (a dev server, another app) can drive Relie from your browser.
//! - Each agent session gets its own agent token ([`crate::app::session_token`]); the guard adds the session it is
//!   bound to ([`BoundSession`]), and the MCP handlers use that instead of the caller's `?session=` or path.
//! - Every /api call carries the launch token, random per start and written to workspace/secrets/api.json:
//!   tools send it as x-relie-token; a browser gets it as a cookie by opening /api/auth?t=<token> once (start.ps1
//!   and the desktop app open that link). Other users' processes can't read the file, so they don't have it.
//!   Outside /api (the UI's files, the Google sign-in OAuth callback) there is no token.
//! - Two tokens, two roles ([`CallerRole`]): the master token (api.json, the UI's cookie) may call everything; the
//!   agent token (handed to agent CLIs and the plugin tools they run as RELIE_TOKEN, never written to disk) only
//!   reaches /api/mcp/* and the non-privileged routes plugins call ([`agent_may`]). A prompt-injected agent can't
//!   change settings, install plugins, approve its own jobs or proposals, or open sessions with wider grants.
//! - A third token, the talk token ([`CallerRole::Talk`]), goes only to the Talking Agent. It reaches the same routes
//!   as the agent token, but only it (or the master token) gets the `?audience=talk` tool set on /api/mcp/relie,
//!   which can answer pending approvals, start and message sessions. With the agent token that query is ignored
//!   (api/http/relie_mcp.rs), so a coding agent can't approve its own (or another session's) permission prompts.
use crate::app::AppState;
use axum::{
    extract::{Request, State},
    http::{header, HeaderName, HeaderValue, Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};

pub const TOKEN_HEADER: &str = "x-relie-token";

/// Constant-time token comparison to avoid timing side-channels.
fn token_matches(provided: Option<&str>, expected: &str) -> bool {
    let Some(p) = provided else { return false };
    let (a, b) = (p.as_bytes(), expected.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut diff: u8 = 0;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    std::hint::black_box(diff) == 0
}

/// The browser's copy of the token. Cookies ignore ports, so the name carries ours (dev server and app don't clash).
fn cookie_name(port: u16) -> String {
    format!("relie_{port}")
}

fn cookie_token<'a>(cookies: &'a str, port: u16) -> Option<&'a str> {
    let name = cookie_name(port);
    cookies.split(';').filter_map(|c| c.trim().split_once('=')).find(|(k, _)| *k == name).map(|(_, v)| v)
}

/// Where the browser says a request comes from: only this server's own origin. The UI is native (no web page talks
/// to the API), and any other local port could be a dev server running untrusted packages.
fn own_origin(origin: &str, port: u16) -> bool {
    origin == format!("http://127.0.0.1:{port}") || origin == format!("http://localhost:{port}")
}

/// `Sec-Fetch-Site`, which browsers send on every request (also `<img>` and form GETs, which carry no Origin):
/// only same-origin requests and ones the user started (`none`: a link opened by start.ps1 or the app). A page on
/// another local port is `same-site` and gets the `SameSite=Strict` cookie, so it is refused here.
fn fetch_site_ok(site: Option<&str>) -> bool {
    matches!(site, None | Some("same-origin") | Some("none"))
}

/// The session a per-session agent token is bound to ([`crate::app::session_token`]), for handlers that act in a
/// session's name. Only set for those tokens; the shared agent token and the talk token have no session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoundSession(pub String);

/// Strict check that `authority` (after stripping `http://`) is `127.0.0.1` or `localhost`, optionally followed
/// by a valid numeric TCP port (no userinfo, path, or trailing domain suffix).
fn local(authority: &str) -> bool {
    match authority.split_once(':') {
        Some((host, port)) => {
            matches!(host, "127.0.0.1" | "localhost")
                && !port.is_empty()
                && port.bytes().all(|b| b.is_ascii_digit())
                && port.parse::<u16>().is_ok()
        }
        None => matches!(authority, "127.0.0.1" | "localhost"),
    }
}

/// Who is calling: the user (UI, tools run by hand with api.json) or an agent and its tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallerRole {
    Master,
    Agent,
    /// The Talking Agent: agent routes, plus the `?audience=talk` tool set on /api/mcp/relie.
    Talk,
}

impl CallerRole {
    /// The user (UI, hand-run tools). Agents and the Talking Agent are not: what they create stays unapproved.
    pub fn is_user(self) -> bool {
        self == CallerRole::Master
    }
}

/// The routes the agent token may reach: the relie-backend MCP endpoints and what the bundled plugins call
/// (brief, convert, drive, jira → tasks, jobs, projects, codemap). Jobs an agent creates or edits stay unapproved
/// (api/http/jobs.rs), so `/jobs` here doesn't let an agent run anything the user hasn't approved.
pub fn agent_may(method: &Method, path: &str) -> bool {
    let Some(rest) = path.strip_prefix("/api/") else { return false };
    let seg: Vec<&str> = rest.split('/').collect();
    let (get, post) = (method == Method::GET, method == Method::POST);
    match seg.as_slice() {
        ["mcp", s] => !s.is_empty(),
        ["brief"] | ["library"] | ["links"] | ["sessions"] | ["projects"] | ["drive", "status"] => get,
        ["convert"] | ["tasks"] | ["projects", "tag"] | ["drive", "upload"] | ["drive", "login"] => post,
        ["links", _, "map"] => get || post,
        ["jobs"] => get || post,
        ["jobs", _] => method == Method::PATCH || method == Method::DELETE,
        ["jobs", _, "run"] => post,
        _ => false,
    }
}

/// Who may make this request, or why it is refused. Paths outside /api (and /api/auth) need no token and count as
/// Master: no handler there looks at the role.
#[allow(clippy::too_many_arguments)]
pub fn authorize(
    method: &Method,
    path: &str,
    host: Option<&str>,
    origin: Option<&str>,
    token: Option<&str>,
    port: u16,
    master: &str,
    agent: &str,
    talk: &str,
) -> Result<CallerRole, &'static str> {
    let ours = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
    if !host.is_some_and(|h| ours.iter().any(|o| o == h)) {
        return Err("Wrong Host: Relie only answers requests addressed to itself");
    }
    if let Some(o) = origin {
        let host = o.strip_prefix("http://").unwrap_or("");
        if !local(host) || !own_origin(o, port) {
            return Err("Requests from other websites are refused");
        }
    }
    if !path.starts_with("/api/") || path == "/api/auth" {
        return Ok(CallerRole::Master);
    }
    match token {
        Some(t) if !master.is_empty() && token_matches(Some(t), master) => Ok(CallerRole::Master),
        Some(t) if !agent.is_empty() && token_matches(Some(t), agent) => {
            if agent_may(method, path) {
                Ok(CallerRole::Agent)
            } else {
                Err("The agent token can't call this route (agents reach /api/mcp/* and plugin routes only)")
            }
        }
        Some(t) if !talk.is_empty() && token_matches(Some(t), talk) => {
            if agent_may(method, path) {
                Ok(CallerRole::Talk)
            } else {
                Err("The talk token can't call this route (it reaches /api/mcp/* and plugin routes only)")
            }
        }
        _ => Err("Missing or wrong x-relie-token (see workspace/secrets/api.json)"),
    }
}

/// Why a request is refused, or None (the master-token-only view of [`authorize`]).
#[cfg(test)]
pub fn refusal(path: &str, host: Option<&str>, origin: Option<&str>, token: Option<&str>, port: u16, expected: &str) -> Option<&'static str> {
    authorize(&Method::GET, path, host, origin, token, port, expected, "", "").err()
}

pub async fn check(State(s): State<AppState>, mut req: Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    let who = {
        let h = |name: &str| req.headers().get(name).and_then(|v| v.to_str().ok());
        let token = h(TOKEN_HEADER).or_else(|| h(header::COOKIE.as_str()).and_then(|c| cookie_token(c, s.port)));
        // A per-session token is the agent token for that session: same routes, plus the session it is bound to.
        let bound = token.and_then(|t| s.session_tokens.lock().get(t).cloned());
        let agent = match (&bound, token) {
            (Some(_), Some(t)) => t,
            _ => &*s.agent_token,
        };
        // Only /api carries the cookie; the Drive OAuth callback is a cross-site redirect from Google by design.
        if path.starts_with("/api/") && !fetch_site_ok(h("sec-fetch-site")) {
            Err("Requests from other websites are refused")
        } else {
            authorize(req.method(), &path, h(header::HOST.as_str()), h(header::ORIGIN.as_str()), token, s.port, &s.token, agent, &s.talk_token)
                .map(|role| (role, bound.filter(|_| role == CallerRole::Agent)))
        }
    };
    match who {
        Err(why) => (StatusCode::FORBIDDEN, why).into_response(),
        Ok((role, bound)) => {
            req.extensions_mut().insert(role);
            if let Some(sid) = bound {
                req.extensions_mut().insert(BoundSession(sid));
            }
            let mut res = next.run(req).await;
            let headers = res.headers_mut();
            if !path.starts_with("/_next/static/") && !headers.contains_key(header::CACHE_CONTROL) {
                headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
            }
            if !headers.contains_key(header::X_CONTENT_TYPE_OPTIONS) {
                headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
            }
            if !headers.contains_key(header::X_FRAME_OPTIONS) {
                headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
            }
            let referrer_policy = HeaderName::from_static("referrer-policy");
            if !headers.contains_key(&referrer_policy) {
                headers.insert(referrer_policy, HeaderValue::from_static("no-referrer"));
            }
            res
        }
    }
}

#[derive(serde::Deserialize)]
pub struct AuthQuery {
    t: String,
    next: Option<String>,
}

/// GET /api/auth?t=<token>: the token becomes an HttpOnly cookie, then on to the UI. A redirect to "/" stays on the
/// page's own origin, so it also works through the dev UI's /api rewrite.
pub async fn auth(State(s): State<AppState>, axum::extract::Query(q): axum::extract::Query<AuthQuery>) -> Response {
    if !token_matches(Some(&q.t), &s.token) {
        return (StatusCode::FORBIDDEN, "Wrong token: open the link start.ps1 or the app gives you").into_response();
    }
    let cookie = format!("{}={}; Path=/; HttpOnly; SameSite=Strict", cookie_name(s.port), q.t);
    let base = q
        .next
        .as_deref()
        .filter(|n| n.starts_with('/') && !n.starts_with("//"))
        .unwrap_or("/");
    let sep = if base.contains('?') { '&' } else { '?' };
    let loc = format!("{base}{sep}v={}", &q.t[..q.t.len().min(8)]);
    (StatusCode::SEE_OTHER, [(header::SET_COOKIE, cookie), (header::LOCATION, loc)]).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_local_callers_with_the_token() {
        let r = |path, host, origin, token| refusal(path, host, origin, token, 7777, "t0k");
        assert_eq!(r("/api/tasks", Some("127.0.0.1:7777"), None, Some("t0k")), None);
        assert_eq!(r("/api/tasks", Some("localhost:7777"), Some("http://localhost:7777"), Some("t0k")), None); // own origin
        assert_eq!(r("/api/tasks", Some("127.0.0.1:7777"), Some("http://127.0.0.1:7777"), Some("t0k")), None);
        // another local web server (any other port, or none) is another origin
        assert!(r("/api/tasks", Some("localhost:7777"), Some("http://127.0.0.1:3001"), Some("t0k")).is_some());
        assert!(r("/api/tasks", Some("127.0.0.1:7777"), Some("http://localhost"), Some("t0k")).is_some());
        assert!(r("/api/tasks", Some("127.0.0.1:7777"), Some("https://127.0.0.1:7777"), Some("t0k")).is_some());
        assert!(r("/api/tasks", Some("127.0.0.1:7777"), Some("null"), Some("t0k")).is_some());
        assert!(r("/api/tasks", Some("127.0.0.1:7777"), None, None).is_some()); // no token
        assert!(r("/api/tasks", Some("127.0.0.1:7777"), None, Some("guess")).is_some());
        assert!(r("/api/tasks", Some("evil.example:7777"), None, Some("t0k")).is_some()); // DNS rebinding
        assert!(r("/api/tasks", Some("127.0.0.1:7777"), Some("https://evil.example"), Some("t0k")).is_some());
        assert!(r("/api/tasks", Some("127.0.0.1:7777"), Some("http://127.0.0.1.evil.example"), Some("t0k")).is_some());
        // Origin parser bypass attempts (userinfo, non-numeric port, trailing host after colon)
        assert!(r("/api/tasks", Some("127.0.0.1:7777"), Some("http://127.0.0.1:80.evil.example"), Some("t0k")).is_some());
        assert!(r("/api/tasks", Some("127.0.0.1:7777"), Some("http://localhost:80@evil.example"), Some("t0k")).is_some());
        assert!(r("/api/tasks", Some("127.0.0.1:7777"), Some("http://127.0.0.1:99999"), Some("t0k")).is_some());
        assert!(r("/api/tasks", Some("127.0.0.1:7777"), Some("http://127.0.0.1:7777/path"), Some("t0k")).is_some());
        assert!(r("/api/tasks", None, None, Some("t0k")).is_some());
        // OAuth callback: no token, still local only
        assert_eq!(r("/drive/callback", Some("127.0.0.1:7777"), None, None), None);
        assert!(r("/drive/callback", Some("127.0.0.1:7777"), Some("https://evil.example"), None).is_some());
        // login link: no token
        assert_eq!(r("/api/auth", Some("127.0.0.1:7777"), None, None), None);
    }

    #[test]
    fn agent_token_reaches_mcp_and_plugin_routes_only() {
        let a = |m: Method, path| authorize(&m, path, Some("127.0.0.1:7777"), None, Some("ag3nt"), 7777, "t0k", "ag3nt", "t4lk");
        assert_eq!(a(Method::POST, "/api/mcp/relie"), Ok(CallerRole::Agent));
        assert_eq!(a(Method::POST, "/api/mcp/sess-1"), Ok(CallerRole::Agent));
        assert_eq!(a(Method::GET, "/api/brief"), Ok(CallerRole::Agent));
        assert_eq!(a(Method::POST, "/api/convert"), Ok(CallerRole::Agent));
        assert_eq!(a(Method::POST, "/api/jobs"), Ok(CallerRole::Agent));
        assert_eq!(a(Method::PATCH, "/api/jobs/nightly"), Ok(CallerRole::Agent));
        assert_eq!(a(Method::POST, "/api/jobs/nightly/run"), Ok(CallerRole::Agent));
        assert_eq!(a(Method::POST, "/api/links/relie/map"), Ok(CallerRole::Agent));
        // privileged: settings, plugins, approvals, proposals, sessions with new grants, secrets, arbitrary files
        for (m, p) in [
            (Method::PATCH, "/api/settings"),
            (Method::POST, "/api/plugins/install"),
            (Method::PATCH, "/api/plugins/x"),
            (Method::POST, "/api/approvals/1"),
            (Method::POST, "/api/proposals/1/approve"),
            (Method::POST, "/api/sessions"),
            (Method::POST, "/api/sessions/s/permissions"),
            (Method::POST, "/api/mcps"),
            (Method::POST, "/api/gates/1/commit"),
            (Method::POST, "/api/settings/telegram/token"),
            (Method::GET, "/api/file"),
            (Method::POST, "/api/mcp/"),
            (Method::POST, "/api/mcp/relie/extra"),
        ] {
            assert!(a(m.clone(), p).is_err(), "{m} {p} must be refused for the agent token");
        }
        // the master token reaches them; an empty agent token never matches
        assert_eq!(authorize(&Method::PATCH, "/api/settings", Some("127.0.0.1:7777"), None, Some("t0k"), 7777, "t0k", "ag3nt", "t4lk"), Ok(CallerRole::Master));
        assert!(authorize(&Method::GET, "/api/brief", Some("127.0.0.1:7777"), None, Some(""), 7777, "t0k", "", "").is_err());
    }

    #[test]
    fn talk_token_gets_its_own_role_on_agent_routes_only() {
        let t = |m: Method, path| authorize(&m, path, Some("127.0.0.1:7777"), None, Some("t4lk"), 7777, "t0k", "ag3nt", "t4lk");
        assert_eq!(t(Method::POST, "/api/mcp/relie"), Ok(CallerRole::Talk));
        assert_eq!(t(Method::GET, "/api/brief"), Ok(CallerRole::Talk));
        assert!(t(Method::PATCH, "/api/settings").is_err());
        assert!(t(Method::POST, "/api/approvals/1").is_err());
        // the agent token never becomes Talk, and an empty talk token never matches
        let a = authorize(&Method::POST, "/api/mcp/relie", Some("127.0.0.1:7777"), None, Some("ag3nt"), 7777, "t0k", "ag3nt", "t4lk");
        assert_eq!(a, Ok(CallerRole::Agent));
        assert!(authorize(&Method::POST, "/api/mcp/relie", Some("127.0.0.1:7777"), None, Some(""), 7777, "t0k", "", "").is_err());
        assert!(!CallerRole::Talk.is_user() && !CallerRole::Agent.is_user() && CallerRole::Master.is_user());
    }

    #[test]
    fn token_from_the_cookie_for_this_port_only() {
        assert_eq!(cookie_token("a=1; relie_7777=t0k; b=2", 7777), Some("t0k"));
    }

    #[test]
    fn fetch_site_refuses_other_local_pages() {
        assert!(fetch_site_ok(None)); // native clients and tools
        assert!(fetch_site_ok(Some("same-origin")));
        assert!(fetch_site_ok(Some("none"))); // the /api/auth link the user opens
        assert!(!fetch_site_ok(Some("same-site"))); // a page on another 127.0.0.1 port
        assert!(!fetch_site_ok(Some("cross-site")));
        assert_eq!(cookie_token("relie_3001=t0k", 7777), None);
        assert_eq!(cookie_token("xrelie_7777=t0k", 7777), None);
    }
}
