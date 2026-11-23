//! Usage limits: the plan quotas each agent engine runs against, and whether a turn on a given model may start.
//!
//! - claude: one 5-hour and one weekly window for every model, plus weekly Opus/Sonnet windows. Known only from the
//!   `rate_limit_event`s the SDK sends during turns (claude-agent-acp forwards them as `usage_update._meta["_claude/rateLimit"]`).
//! - agy: model groups (pools), each with its own 5-hour and/or weekly bucket. Read on demand from
//!   `agy -p /usage --output-format json` (`command.data.groups[].buckets[]`).
use serde_json::Value;

/// One quota window of one pool.
#[derive(Debug, Clone, PartialEq)]
pub struct Pool {
    /// "claude" or "agy".
    pub engine: String,
    /// claude: "all" | "opus" | "sonnet" | "overage"; agy: the group's name ("Gemini 4 Argon").
    pub pool: String,
    /// "5h" | "weekly" | "monthly" | "credits" (agy out of AI credits) | "unknown".
    pub window: String,
    /// 0..1 of the window left, when the engine says.
    pub remaining: Option<f64>,
    /// "ok" | "warning" | "overage" (claude: over the window but paying from extra usage) | "exhausted" | "rejected".
    pub status: String,
    /// Unix seconds when the window refills.
    pub resets_at: Option<i64>,
    /// Display names of the models that draw from this pool (agy).
    pub models: Vec<String>,
}

/// A blocked pool with no known reset time holds turns this long after it was seen, then lets one try again.
pub const UNKNOWN_RESET_HOLD_SECS: i64 = 15 * 60;
/// agy buckets at or below this fraction count as empty.
const EMPTY: f64 = 0.001;
/// ...and below this one as running low.
const LOW: f64 = 0.10;

impl Pool {
    /// True when turns drawing from this pool can't run now. `seen` is when the row was recorded.
    pub fn blocks(&self, now: i64, seen: i64) -> bool {
        if self.status != "exhausted" && self.status != "rejected" {
            return false;
        }
        match self.resets_at {
            Some(t) => t > now,
            None => now - seen < UNKNOWN_RESET_HOLD_SECS,
        }
    }

    /// When a blocked pool should let turns through again.
    pub fn free_at(&self, seen: i64) -> i64 {
        self.resets_at.unwrap_or(seen + UNKNOWN_RESET_HOLD_SECS)
    }

    /// Whether a turn on `model` (None = the CLI's default) draws from this pool.
    pub fn applies_to(&self, model: Option<&str>) -> bool {
        match self.engine.as_str() {
            "claude" => match self.pool.as_str() {
                "all" => true,
                "opus" | "sonnet" => model.is_some_and(|m| m.to_ascii_lowercase().contains(&self.pool)),
                _ => false, // overage: paid extra usage, a fallback rather than a limit of its own
            },
            "agy" => {
                let Some(m) = model.map(model_key).filter(|k| !k.is_empty()) else {
                    return false; // the CLI's default model: its group is unknown, so nothing is held for it
                };
                norm(&self.pool) == m || self.models.iter().any(|d| norm(d) == m)
            }
            _ => false,
        }
    }
}

/// Lowercase alphanumerics only: "Claude Opus 5.5" and "claude-opus-5-5" both become "claudeopus55".
fn norm(s: &str) -> String {
    s.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase()).collect()
}

/// An agy model id without its effort suffix, normalized: "claude-opus-5-5-high" → "claudeopus55".
pub fn model_key(id: &str) -> String {
    let id = id.trim();
    let base = ["-xhigh", "-high", "-medium", "-low"]
        .iter()
        .find_map(|sfx| id.strip_suffix(sfx))
        .unwrap_or(id);
    norm(base)
}

/// A claude `rate_limit_info` (SDKRateLimitInfo) as the pool window it describes.
pub fn parse_claude(info: &Value) -> Option<Pool> {
    let status = info["status"].as_str()?;
    let (pool, window) = match info["rateLimitType"].as_str().unwrap_or("") {
        "five_hour" => ("all", "5h"),
        "seven_day" | "seven_day_overage_included" => ("all", "weekly"),
        "seven_day_opus" => ("opus", "weekly"),
        "seven_day_sonnet" => ("sonnet", "weekly"),
        "overage" => ("overage", "monthly"),
        _ => ("all", "unknown"),
    };
    let overage_ok = info["isUsingOverage"].as_bool() == Some(true)
        || matches!(info["overageStatus"].as_str(), Some("allowed" | "allowed_warning"));
    let status = match status {
        "allowed" => "ok",
        "allowed_warning" => "warning",
        "rejected" if overage_ok && pool != "overage" => "overage",
        "rejected" => "rejected",
        _ => return None,
    };
    // utilization: a fraction in the SDK, a percent in /usage; accept both.
    let remaining = info["utilization"].as_f64().map(|u| if u > 1.0 { u / 100.0 } else { u }).map(|u| (1.0 - u).clamp(0.0, 1.0));
    Some(Pool {
        engine: "claude".into(),
        pool: pool.into(),
        window: window.into(),
        remaining,
        status: status.into(),
        resets_at: info["resetsAt"].as_i64(),
        models: Vec::new(),
    })
}

/// `agy -p /usage --output-format json` → one Pool per bucket. None when the output isn't that shape.
pub fn parse_agy(out: &Value) -> Option<Vec<Pool>> {
    let groups = out["command"]["data"]["groups"].as_array()?;
    let mut pools = Vec::new();
    for g in groups {
        let Some(name) = g["name"].as_str() else { continue };
        let models: Vec<String> = g["description"]
            .as_str()
            .and_then(|d| d.split_once("Models within this group:"))
            .map(|(_, list)| list.trim().trim_end_matches('.').split(',').map(|m| m.trim().to_string()).filter(|m| !m.is_empty()).collect())
            .unwrap_or_else(|| vec![name.to_string()]);
        for b in g["buckets"].as_array().into_iter().flatten() {
            let remaining = b["remaining_fraction"].as_f64().map(|r| r.clamp(0.0, 1.0));
            let status = match remaining {
                Some(r) if r <= EMPTY => "exhausted",
                Some(r) if r < LOW => "warning",
                _ => "ok",
            };
            pools.push(Pool {
                engine: "agy".into(),
                pool: name.into(),
                window: b["window"].as_str().unwrap_or("unknown").into(),
                remaining,
                status: status.into(),
                resets_at: b["reset_time"].as_str().and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()).map(|t| t.timestamp()),
                models: models.clone(),
            });
        }
    }
    Some(pools)
}

/// What a failed turn's error says about limits: Some(window) when it was a quota/rate-limit failure.
/// claude: "You've hit your 5-hour limit · resets 1pm ..." / `{"errorKind":"rate_limit"}`.
/// agy: out of plan quota, then "AI credits balance is too low".
pub fn limit_error(engine: &str, err: &str) -> Option<&'static str> {
    let e = err.to_ascii_lowercase();
    match engine {
        "claude" => {
            let hit = e.contains("\"errorkind\":\"rate_limit\"") || (e.contains("hit your") && e.contains("limit"));
            if !hit {
                None
            } else if e.contains("weekly") {
                Some("weekly")
            } else {
                Some("5h")
            }
        }
        "agy" => {
            if e.contains("credits balance") || e.contains("credit balance") {
                Some("credits")
            } else if e.contains("resource_exhausted") || (e.contains("quota") && (e.contains("exceed") || e.contains("exhaust"))) {
                Some("unknown")
            } else {
                None
            }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn claude_events_map_to_windows_and_block_only_without_overage() {
        let rejected = json!({"status":"rejected","resetsAt":1792455600,"rateLimitType":"five_hour","overageStatus":"rejected","overageDisabledReason":"out_of_credits","isUsingOverage":false});
        let p = parse_claude(&rejected).unwrap();
        assert_eq!((p.pool.as_str(), p.window.as_str(), p.status.as_str()), ("all", "5h", "rejected"));
        assert!(p.blocks(1792455000, 1792455000));
        assert!(!p.blocks(1792455601, 1792455000), "free again after the reset");
        assert!(p.applies_to(None) && p.applies_to(Some("claude-sonnet-5-5")));

        let paying = json!({"status":"rejected","resetsAt":1792455600,"rateLimitType":"five_hour","isUsingOverage":true});
        assert_eq!(parse_claude(&paying).unwrap().status, "overage");
        assert!(!parse_claude(&paying).unwrap().blocks(0, 0));

        let opus = parse_claude(&json!({"status":"allowed_warning","rateLimitType":"seven_day_opus","utilization":0.9})).unwrap();
        assert_eq!((opus.pool.as_str(), opus.status.as_str()), ("opus", "warning"));
        assert!((opus.remaining.unwrap() - 0.1).abs() < 1e-9);
        assert!(opus.applies_to(Some("claude-opus-5-5")) && !opus.applies_to(Some("claude-sonnet-5-5")) && !opus.applies_to(None));
    }

    #[test]
    fn agy_usage_parses_groups_and_matches_models() {
        let out = json!({"command":{"name":"usage","data":{"groups":[
            {"name":"Gemini Models","description":"Models within this group: Gemini 4 Hydrogen, Gemini 3.8 Flash","buckets":[
                {"id":"gemini-weekly","window":"weekly","remaining_fraction":0.98,"reset_time":"2026-11-21T20:52:10Z"},
                {"id":"gemini-5h","window":"5h","remaining_fraction":0.0,"reset_time":"2026-11-15T01:52:10Z"}]},
            {"name":"Claude and GPT models","description":"Models within this group: Claude Opus 5.5, Claude Sonnet 5.5, GPT-OSS 120B","buckets":[
                {"id":"3p-5h","window":"5h","remaining_fraction":1,"reset_time":"2026-11-15T02:05:30Z"}]},
            {"name":"Gemini 4 Argon","description":"For paid Pro plans, Argon quota is separate.","buckets":[
                {"id":"gemini-argon-wtu-weekly","window":"weekly","remaining_fraction":0.05,"reset_time":"2026-11-21T20:24:15Z"}]}]}}});
        let pools = parse_agy(&out).unwrap();
        assert_eq!(pools.len(), 4);
        let five = &pools[1];
        assert_eq!((five.window.as_str(), five.status.as_str()), ("5h", "exhausted"));
        assert_eq!(five.resets_at, Some(chrono::DateTime::parse_from_rfc3339("2026-11-15T01:52:10Z").unwrap().timestamp()));
        assert!(five.applies_to(Some("gemini-3.8-flash-high")) && five.applies_to(Some("gemini-4-hydrogen-xhigh")));
        assert!(!five.applies_to(Some("claude-opus-5-5-high")) && !five.applies_to(None));
        assert!(pools[2].applies_to(Some("claude-opus-5-5-low")) && pools[2].applies_to(Some("gpt-oss-120b-medium")));
        let argon = &pools[3];
        assert_eq!((argon.status.as_str(), argon.models.clone()), ("warning", vec!["Gemini 4 Argon".to_string()]));
        assert!(argon.applies_to(Some("gemini-4-argon-medium")) && !argon.applies_to(Some("gemini-4-hydrogen-high")));
        assert!(parse_agy(&json!({"response":"text only"})).is_none());
    }

    #[test]
    fn limit_errors_are_recognized() {
        assert_eq!(limit_error("claude", "Internal error: You've hit your 5-hour limit · resets 1:30pm (America/New_York): {\"errorKind\":\"rate_limit\"}"), Some("5h"));
        assert_eq!(limit_error("claude", "You've hit your weekly limit · resets Mon"), Some("weekly"));
        assert_eq!(limit_error("claude", "Stopped: the agent had no ACP activity for 10 min"), None);
        assert_eq!(limit_error("agy", "AI credits balance is too low"), Some("credits"));
        assert_eq!(limit_error("agy", "ACP stream closed unexpectedly"), None);
    }

    #[test]
    fn unknown_reset_holds_for_a_while() {
        let p = Pool { engine: "claude".into(), pool: "all".into(), window: "5h".into(), remaining: None, status: "rejected".into(), resets_at: None, models: vec![] };
        assert!(p.blocks(100, 100) && !p.blocks(100 + UNKNOWN_RESET_HOLD_SECS, 100));
        assert_eq!(p.free_at(100), 100 + UNKNOWN_RESET_HOLD_SECS);
    }
}
