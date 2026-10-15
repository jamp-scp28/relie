//! Who may call the API. It listens on 127.0.0.1 only, and on top of that:
//! - Host must be this server (127.0.0.1 / localhost on our port): a web page that rebinds its own domain to
//!   127.0.0.1 still sends its domain as Host, so DNS rebinding is refused.
//! - Origin, when a browser sends one, must be a local page: another website can't drive Relie from your browser.
//! - Every call carries the launch token (x-relie-token), random per start and written to
//!   workspace/secrets/api.json: the UI's proxy and agents' tools have it, other users' processes don't.
//!   Pages a browser opens directly (the Google sign-in callback, the Telegram setup page) are exempt from the token.
use crate::app::AppState;
use axum::{
    extract::{Request, State},
    http::{header, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};

pub const TOKEN_HEADER: &str = "x-relie-token";

/// Opened by a browser without the UI in between: no token, but Host/Origin still apply.
const PAGES: &[&str] = &["/drive/callback", "/telegram/setup"];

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
    if !PAGES.contains(&path) && token != Some(expected) {
        return Some("Missing or wrong x-relie-token (see workspace/secrets/api.json)");
    }
    None
}

pub async fn check(State(s): State<AppState>, req: Request, next: Next) -> Response {
    let why = {
        let h = |name: &str| req.headers().get(name).and_then(|v| v.to_str().ok());
        refusal(req.uri().path(), h(header::HOST.as_str()), h(header::ORIGIN.as_str()), h(TOKEN_HEADER), s.port, &s.token)
    };
    match why {
        Some(why) => (StatusCode::FORBIDDEN, why).into_response(),
        None => next.run(req).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_local_callers_with_the_token() {
        let r = |path, host, origin, token| refusal(path, host, origin, token, 7777, "t0k");
        assert_eq!(r("/tasks", Some("127.0.0.1:7777"), None, Some("t0k")), None);
        assert_eq!(r("/tasks", Some("localhost:7777"), Some("http://127.0.0.1:3001"), Some("t0k")), None); // the UI via its proxy
        assert!(r("/tasks", Some("127.0.0.1:7777"), None, None).is_some()); // no token
        assert!(r("/tasks", Some("127.0.0.1:7777"), None, Some("guess")).is_some());
        assert!(r("/tasks", Some("evil.example:7777"), None, Some("t0k")).is_some()); // DNS rebinding
        assert!(r("/tasks", Some("127.0.0.1:7777"), Some("https://evil.example"), Some("t0k")).is_some());
        assert!(r("/tasks", Some("127.0.0.1:7777"), Some("http://127.0.0.1.evil.example"), Some("t0k")).is_some());
        assert!(r("/tasks", None, None, Some("t0k")).is_some());
        // pages a browser opens directly: no token, still local only
        assert_eq!(r("/drive/callback", Some("127.0.0.1:7777"), None, None), None);
        assert!(r("/telegram/setup", Some("127.0.0.1:7777"), Some("https://evil.example"), None).is_some());
    }
}
