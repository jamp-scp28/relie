//! What the user can tune (workspace/settings.json). Every field has a default, so an old or partial file still loads.
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    /// Work clock: minutes of work before a pause, the pause, "+10", and how long a pause prompt waits.
    pub work_min: i64,
    pub pause_min: i64,
    pub snooze_min: i64,
    pub grace_min: i64,
    /// Learn: new cards a subject introduces per day / per session, and cards per session.
    pub new_per_day: i64,
    pub new_per_session: i64,
    pub session_cards: i64,
    /// Agents: "claude" or "agy", their chosen models ("" = CLI default), and how long one turn may run.
    pub engine: String,
    pub claude_model: String,
    pub agy_model: String,
    pub agent_timeout_min: i64,
    /// Permission mode for claude agents: "acceptEdits" (default) or "bypassPermissions"
    pub permission_mode: String,
    /// Speech-to-text language: "auto", "es", "en", ...
    pub voice_lang: String,
}

/// Curated (id, label) options for Claude Code (--model). "" means use the CLI's own default.
pub const CLAUDE_MODELS: &[(&str, &str)] = &[
    ("", "Default (CLI)"),
    ("opus", "Opus 5.5"),
    ("sonnet", "Sonnet 5.5"),
    ("haiku", "Haiku"),
];

/// Curated (id, label) options for Antigravity CLI (`agy models`). "" means use the CLI's own default.
pub const AGY_MODELS: &[(&str, &str)] = &[
    ("", "Default (CLI)"),
    ("gemini-4-argon-high", "Gemini 4 Argon (High)"),
    ("gemini-4-argon-medium", "Gemini 4 Argon (Med)"),
    ("gemini-4-argon-low", "Gemini 4 Argon (Low)"),
    ("gemini-3.8-flash-high", "Gemini 3.8 Flash (High)"),
    ("gemini-3.8-flash-medium", "Gemini 3.8 Flash (Med)"),
    ("gemini-3.8-flash-low", "Gemini 3.8 Flash (Low)"),
    ("claude-opus-5-5-high", "Claude Opus 5.5 (High)"),
    ("claude-opus-5-5-medium", "Claude Opus 5.5 (Med)"),
    ("claude-sonnet-5-5-high", "Claude Sonnet 5.5 (High)"),
    ("claude-sonnet-5-5-medium", "Claude Sonnet 5.5 (Med)"),
    ("gpt-oss-120b-medium", "GPT-OSS 120B (Med)"),
];

impl Default for Settings {
    fn default() -> Self {
        Settings {
            work_min: 50,
            pause_min: 7,
            snooze_min: 10,
            grace_min: 10,
            new_per_day: 5,
            new_per_session: 3,
            session_cards: 8,
            engine: "claude".into(),
            claude_model: String::new(),
            agy_model: String::new(),
            agent_timeout_min: 10,
            permission_mode: "acceptEdits".into(),
            voice_lang: "auto".into(),
        }
    }
}

fn valid_model(m: &str) -> bool {
    m.len() <= 80 && m.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

impl Settings {
    /// The configured model for `engine`, or None when using the CLI's default.
    pub fn model_for(&self, engine: &str) -> Option<&str> {
        let m = match engine {
            "claude" => self.claude_model.trim(),
            "agy" => self.agy_model.trim(),
            _ => "",
        };
        if m.is_empty() || m.eq_ignore_ascii_case("default") { None } else { Some(m) }
    }

    pub fn validate(&self) -> Result<(), String> {
        let range = |name: &str, v: i64, lo: i64, hi: i64| if (lo..=hi).contains(&v) { Ok(()) } else { Err(format!("{name} must be {lo} to {hi}")) };
        range("Work minutes", self.work_min, 5, 240)?;
        range("Pause minutes", self.pause_min, 1, 60)?;
        range("Snooze minutes", self.snooze_min, 1, 60)?;
        range("Pause prompt wait", self.grace_min, 1, 60)?;
        range("New cards per day", self.new_per_day, 0, 100)?;
        range("New cards per session", self.new_per_session, 0, 50)?;
        range("Cards per session", self.session_cards, 1, 100)?;
        range("Agent idle limit (minutes)", self.agent_timeout_min, 1, 240)?;
        if !matches!(self.engine.as_str(), "claude" | "agy") {
            return Err("Engine must be claude or agy".into());
        }
        if !valid_model(&self.claude_model) {
            return Err("Invalid claude model name".into());
        }
        if !valid_model(&self.agy_model) {
            return Err("Invalid agy model name".into());
        }
        if !matches!(self.permission_mode.as_str(), "acceptEdits" | "auto" | "bypassPermissions") {
            return Err("Permission mode must be acceptEdits, auto or bypassPermissions".into());
        }
        if !(self.voice_lang == "auto" || (self.voice_lang.len() == 2 && self.voice_lang.chars().all(|c| c.is_ascii_lowercase()))) {
            return Err("Voice language is auto or a 2-letter code (es, en, ...)".into());
        }
        Ok(())
    }

    /// These settings with `patch`'s fields applied; unknown fields and invalid values are refused.
    pub fn merged(&self, patch: &Value) -> Result<Settings, String> {
        let mut v = serde_json::to_value(self).map_err(|e| e.to_string())?;
        let (Some(obj), Some(p)) = (v.as_object_mut(), patch.as_object()) else { return Err("Settings must be an object".into()) };
        for (k, val) in p {
            if !obj.contains_key(k) {
                return Err(format!("Unknown setting {k}"));
            }
            obj.insert(k.clone(), val.clone());
        }
        let mut s: Settings = serde_json::from_value(v).map_err(|e| format!("Bad value: {e}"))?;
        if s.claude_model.trim().eq_ignore_ascii_case("default") {
            s.claude_model.clear();
        } else {
            s.claude_model = s.claude_model.trim().to_string();
        }
        if s.agy_model.trim().eq_ignore_ascii_case("default") {
            s.agy_model.clear();
        } else {
            s.agy_model = s.agy_model.trim().to_string();
        }
        s.validate()?;
        Ok(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn defaults_patches_and_limits() {
        let d = Settings::default();
        assert!(d.validate().is_ok());
        assert_eq!(d.model_for("claude"), None);
        let s = d
            .merged(&json!({
                "workMin": 25,
                "voiceLang": "es",
                "permissionMode": "bypassPermissions",
                "claudeModel": "opus",
                "agyModel": "gemini-4-argon-high"
            }))
            .unwrap();
        assert_eq!(
            (s.work_min, s.voice_lang.as_str(), s.permission_mode.as_str(), s.model_for("claude"), s.model_for("agy")),
            (25, "es", "bypassPermissions", Some("opus"), Some("gemini-4-argon-high"))
        );
        let s_def = s.merged(&json!({ "claudeModel": "default" })).unwrap();
        assert_eq!(s_def.model_for("claude"), None);
        assert!(d.merged(&json!({ "claudeModel": "bad model!" })).is_err());
        assert!(d.merged(&json!({ "permissionMode": "invalidMode" })).is_err());
        assert!(d.merged(&json!({ "workMin": 1 })).is_err());
        assert!(d.merged(&json!({ "nope": 1 })).is_err());
        assert!(d.merged(&json!({ "engine": "gpt" })).is_err());
        assert!(d.merged(&json!({ "workMin": "lots" })).is_err());
        // an old file with fewer fields still loads, with defaults for the rest
        let old: Settings = serde_json::from_value(json!({ "workMin": 30 })).unwrap();
        assert_eq!((old.work_min, old.new_per_day, old.permission_mode.as_str(), old.claude_model.as_str()), (30, 5, "acceptEdits", ""));
    }
}
