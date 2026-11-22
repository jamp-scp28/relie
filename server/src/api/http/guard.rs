//! Who may call the API. It listens on 127.0.0.1 only, and on top of that:
//! - Host must be this server (127.0.0.1 / localhost on our port): a web page that rebinds its own domain to
//!   127.0.0.1 still sends its domain as Host, so DNS rebinding is refused.
//! - Origin, when a browser sends one, must be a local page: another website can't drive Relie from your browser.
//! - Every /api call carries the launch token, random per start and written to workspace/secrets/api.json:
//!   tools send it as x-relie-token; a browser gets it as a cookie by opening /api/auth?t=<token> once (start.ps1
//!   and the desktop app open that link). Other users' processes can't read the file, so they don't have it.
//!   Outside /api (the UI's files, the Google sign-in callback, the Telegram setup page) there is no token.
use crate::app::AppState;
use axum::{
    extract::{Request, State},
    http::{header, StatusCode},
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

/// Why a request is refused, or None.
pub fn refusal(path: &str, host: Option<&str>, origin: Option<&str>, token: Option<&str>, port: u16, expected: &str) -> Option<&'static str> {
    let ours = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
    if !host.is_some_and(|h| ours.iter().any(|o| o == h)) {
        return Some("Wrong Host: Relie only answers requests addressed to itself");
    }
    if let Some(o) = origin {
        let host = o.strip_prefix("http://").unwrap_or("");
        if !local(host) {
            return Some("Requests from other websites are refused");
        }
    }
    if path.starts_with("/api/") && path != "/api/auth" && token != Some(expected) {
        return Some("Missing or wrong x-relie-token (see workspace/secrets/api.json)");
    }
    None
}

pub async fn check(State(s): State<AppState>, req: Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    let why = {
        let h = |name: &str| req.headers().get(name).and_then(|v| v.to_str().ok());
        let token = h(TOKEN_HEADER).or_else(|| h(header::COOKIE.as_str()).and_then(|c| cookie_token(c, s.port)));
        refusal(&path, h(header::HOST.as_str()), h(header::ORIGIN.as_str()), token, s.port, &s.token)
    };
    match why {
        Some(why) => (StatusCode::FORBIDDEN, why).into_response(),
        None => {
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
    if q.t != *s.token {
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
    fn token_from_the_cookie_for_this_port_only() {
        assert_eq!(cookie_token("a=1; relie_7777=t0k; b=2", 7777), Some("t0k"));
        assert_eq!(cookie_token("relie_3001=t0k", 7777), None);
        assert_eq!(cookie_token("xrelie_7777=t0k", 7777), None);
    }
}
