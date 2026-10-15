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
    /// Agents: "claude" or "agy", and how long one turn may run.
    pub engine: String,
    pub agent_timeout_min: i64,
    /// Permission mode for claude agents: "acceptEdits" (default) or "bypassPermissions"
    pub permission_mode: String,
    /// Speech-to-text language: "auto", "es", "en", ...
    pub voice_lang: String,
}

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
            agent_timeout_min: 10,
            permission_mode: "acceptEdits".into(),
            voice_lang: "auto".into(),
        }
    }
}

impl Settings {
    pub fn validate(&self) -> Result<(), String> {
        let range = |name: &str, v: i64, lo: i64, hi: i64| if (lo..=hi).contains(&v) { Ok(()) } else { Err(format!("{name} must be {lo} to {hi}")) };
        range("Work minutes", self.work_min, 5, 240)?;
        range("Pause minutes", self.pause_min, 1, 60)?;
        range("Snooze minutes", self.snooze_min, 1, 60)?;
        range("Pause prompt wait", self.grace_min, 1, 60)?;
        range("New cards per day", self.new_per_day, 0, 100)?;
        range("New cards per session", self.new_per_session, 0, 50)?;
        range("Cards per session", self.session_cards, 1, 100)?;
        range("Agent timeout minutes", self.agent_timeout_min, 1, 240)?;
        if !matches!(self.engine.as_str(), "claude" | "agy") {
            return Err("Engine must be claude or agy".into());
        }
        if !matches!(self.permission_mode.as_str(), "acceptEdits" | "bypassPermissions") {
            return Err("Permission mode must be acceptEdits or bypassPermissions".into());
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
        let s: Settings = serde_json::from_value(v).map_err(|e| format!("Bad value: {e}"))?;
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
        let s = d.merged(&json!({ "workMin": 25, "voiceLang": "es", "permissionMode": "bypassPermissions" })).unwrap();
        assert_eq!((s.work_min, s.voice_lang.as_str(), s.permission_mode.as_str()), (25, "es", "bypassPermissions"));
        assert!(d.merged(&json!({ "permissionMode": "invalidMode" })).is_err());
        assert!(d.merged(&json!({ "workMin": 1 })).is_err());
        assert!(d.merged(&json!({ "nope": 1 })).is_err());
        assert!(d.merged(&json!({ "engine": "gpt" })).is_err());
        assert!(d.merged(&json!({ "workMin": "lots" })).is_err());
        // an old file with fewer fields still loads, with defaults for the rest
        let old: Settings = serde_json::from_value(json!({ "workMin": 30 })).unwrap();
        assert_eq!((old.work_min, old.new_per_day, old.permission_mode.as_str()), (30, 5, "acceptEdits"));
    }
}
