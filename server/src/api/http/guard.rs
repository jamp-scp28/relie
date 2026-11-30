//! Who may call the API. It listens on 127.0.0.1 only, and on top of that:
//! - Host must be this server (127.0.0.1 / localhost on our port): a web page that rebinds its own domain to
//!   127.0.0.1 still sends its domain as Host, so DNS rebinding is refused.
//! - Origin, when a browser sends one, must be a local page: another website can't drive Relie from your browser.
//! - Every /api call carries the launch token, random per start and written to workspace/secrets/api.json:
//!   tools send it as x-relie-token; a browser gets it as a cookie by opening /api/auth?t=<token> once (start.ps1
//!   and the desktop app open that link). Other users' processes can't read the file, so they don't have it.
//!   Outside /api (the UI's files, the Google sign-in callback, the Telegram setup page) there is no token.
//! - Two tokens, two roles ([`CallerRole`]): the master token (api.json, the UI's cookie) may call everything; the
//!   agent token (handed to agent CLIs and the plugin tools they run as RELIE_TOKEN, never written to disk) only
//!   reaches /api/mcp/* and the non-privileged routes plugins call ([`agent_may`]). A prompt-injected agent can't
//!   change settings, install plugins, approve its own jobs or proposals, or open sessions with wider grants.
use crate::app::AppState;
use axum::{
    extract::{Request, State},
    http::{header, Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};

pub const TOKEN_HEADER: &str = "x-relie-token";

/// The browser's copy of the token. Cookies ignore ports, so the name carries ours (dev server and app don't clash).
fn cookie_name(port: u16) -> String {
    format!("relie_{port}")
}

fn cookie_token<'a>(cookies: &'a str, port: u16) -> Option<&'a str> {
    let name = cookie_name(port);
    cookies.split(';').filter_map(|c| c.trim().split_once('=')).find(|(k, _)| *k == name).map(|(_, v)| v)
}

fn local(host: &str) -> bool {
    let name = host.rsplit_once(':').map_or(host, |(h, _)| h);
    matches!(name, "127.0.0.1" | "localhost")
}

/// Who is calling: the user (UI, Telegram, tools run by hand with api.json) or an agent and its tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallerRole {
    Master,
    Agent,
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

/// Byte compare that doesn't stop at the first difference.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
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
) -> Result<CallerRole, &'static str> {
    let ours = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
    if !host.is_some_and(|h| ours.iter().any(|o| o == h)) {
        return Err("Wrong Host: Relie only answers requests addressed to itself");
    }
    if let Some(o) = origin {
        let host = o.strip_prefix("http://").unwrap_or("");
        if !local(host) {
            return Err("Requests from other websites are refused");
        }
    }
    if !path.starts_with("/api/") || path == "/api/auth" {
        return Ok(CallerRole::Master);
    }
    match token {
        Some(t) if !master.is_empty() && same(t, master) => Ok(CallerRole::Master),
        Some(t) if !agent.is_empty() && same(t, agent) => {
            if agent_may(method, path) {
                Ok(CallerRole::Agent)
            } else {
                Err("The agent token can't call this route (agents reach /api/mcp/* and plugin routes only)")
            }
        }
        _ => Err("Missing or wrong x-relie-token (see workspace/secrets/api.json)"),
    }
}

/// Why a request is refused, or None (the master-token-only view of [`authorize`]).
#[cfg(test)]
pub fn refusal(path: &str, host: Option<&str>, origin: Option<&str>, token: Option<&str>, port: u16, expected: &str) -> Option<&'static str> {
    authorize(&Method::GET, path, host, origin, token, port, expected, "").err()
}

pub async fn check(State(s): State<AppState>, mut req: Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    let who = {
        let h = |name: &str| req.headers().get(name).and_then(|v| v.to_str().ok());
        let token = h(TOKEN_HEADER).or_else(|| h(header::COOKIE.as_str()).and_then(|c| cookie_token(c, s.port)));
        authorize(req.method(), &path, h(header::HOST.as_str()), h(header::ORIGIN.as_str()), token, s.port, &s.token, &s.agent_token)
    };
    match who {
        Err(why) => (StatusCode::FORBIDDEN, why).into_response(),
        Ok(role) => {
            req.extensions_mut().insert(role);
            let mut res = next.run(req).await;
            if !path.starts_with("/_next/static/") && !res.headers().contains_key(header::CACHE_CONTROL) {
                res.headers_mut().insert(header::CACHE_CONTROL, header::HeaderValue::from_static("no-cache"));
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
    if !same(&q.t, &s.token) {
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
        assert_eq!(r("/api/tasks", Some("localhost:7777"), Some("http://127.0.0.1:3001"), Some("t0k")), None); // the UI via its proxy
        assert!(r("/api/tasks", Some("127.0.0.1:7777"), None, None).is_some()); // no token
        assert!(r("/api/tasks", Some("127.0.0.1:7777"), None, Some("guess")).is_some());
        assert!(r("/api/tasks", Some("evil.example:7777"), None, Some("t0k")).is_some()); // DNS rebinding
        assert!(r("/api/tasks", Some("127.0.0.1:7777"), Some("https://evil.example"), Some("t0k")).is_some());
        assert!(r("/api/tasks", Some("127.0.0.1:7777"), Some("http://127.0.0.1.evil.example"), Some("t0k")).is_some());
        assert!(r("/api/tasks", None, None, Some("t0k")).is_some());
        // pages a browser opens directly: no token, still local only
        assert_eq!(r("/drive/callback", Some("127.0.0.1:7777"), None, None), None);
        assert!(r("/telegram/setup", Some("127.0.0.1:7777"), Some("https://evil.example"), None).is_some());
        // the UI's files and the login link: no token
        assert_eq!(r("/", Some("127.0.0.1:7777"), None, None), None);
        assert_eq!(r("/api/auth", Some("127.0.0.1:7777"), None, None), None);
        assert!(r("/api/telegram/status", Some("127.0.0.1:7777"), None, None).is_some());
    }

    #[test]
    fn agent_token_reaches_mcp_and_plugin_routes_only() {
        let a = |m: Method, path| authorize(&m, path, Some("127.0.0.1:7777"), None, Some("ag3nt"), 7777, "t0k", "ag3nt");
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
        assert_eq!(authorize(&Method::PATCH, "/api/settings", Some("127.0.0.1:7777"), None, Some("t0k"), 7777, "t0k", "ag3nt"), Ok(CallerRole::Master));
        assert!(authorize(&Method::GET, "/api/brief", Some("127.0.0.1:7777"), None, Some(""), 7777, "t0k", "").is_err());
    }

    #[test]
    fn token_from_the_cookie_for_this_port_only() {
        assert_eq!(cookie_token("a=1; relie_7777=t0k; b=2", 7777), Some("t0k"));
        assert_eq!(cookie_token("relie_3001=t0k", 7777), None);
        assert_eq!(cookie_token("xrelie_7777=t0k", 7777), None);
    }
}
