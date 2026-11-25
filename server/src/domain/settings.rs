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
    /// Speech-to-text provider: "auto" (first configured direct API, else AGY),
    /// "groq", "gemini", "openai", "agy", or "browser". Nothing runs on this PC.
    pub stt_provider: String,
    /// Model ID for STT ("" = provider default: whisper-large-v3-turbo for Groq, gemini-3.8-flash for Gemini,
    /// gpt-4o-mini-transcribe for OpenAI, gemini-3.8-flash-low for AGY).
    pub stt_model: String,
    /// Local STT (Parakeet) precision variant: "auto", "fp32", "fp16", or "int8" (CPU / low-resource).
    pub stt_variant: String,
    /// Text-to-speech primary output (or "off"): "kokoro", "gemini", "gcloud", "openai", "windows", or "off".
    pub tts_provider: String,
    /// Local TTS (Kokoro) precision variant: "auto", "fp32", "fp16", or "int8" (CPU / low-resource).
    pub tts_variant: String,
    /// Ordered fallback array of server TTS providers (e.g. ["kokoro", "gemini", "windows"]).
    pub tts_providers: Vec<String>,
    /// Preferred TTS voice name/ID ("" = auto/default for the chosen provider & language).
    pub tts_voice: String,
    /// TTS speech rate multiplier (0.5 to 2.0).
    pub tts_rate: f32,
    /// Talking agent background narrator & interactive voice assistant.
    pub talking_enabled: bool,
    /// Talking agent brain engine: "agy", "claude", "gemini", or "groq".
    pub talking_engine: String,
    /// Talking agent model ("" = cheap default per engine).
    pub talking_model: String,
    /// Do-not-disturb: narrations are held back (and spoken as one digest when it's turned off). Saved so a restart keeps it.
    pub talking_dnd: bool,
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
            claude_model: String::new(),
            agy_model: String::new(),
            agent_timeout_min: 10,
            permission_mode: "acceptEdits".into(),
            voice_lang: "auto".into(),
            stt_provider: "auto".into(),
            stt_model: String::new(),
            stt_variant: "auto".into(),
            tts_provider: "windows".into(),
            tts_variant: "auto".into(),
            tts_providers: vec!["windows".into()],
            tts_voice: String::new(),
            tts_rate: 1.05,
            talking_enabled: false,
            talking_engine: "agy".into(),
            talking_model: String::new(),
            talking_dnd: false,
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

    pub fn effective_stt_model(&self) -> &str {
        self.effective_stt_model_for(&self.stt_provider)
    }

    pub fn effective_stt_model_for(&self, provider: &str) -> &str {
        let m = self.stt_model.trim();
        let custom = if m.is_empty() || m.eq_ignore_ascii_case("default") { None } else { Some(m) };
        match provider {
            "parakeet" => "parakeet-tdt-0.6b-v3",
            "groq" => custom.filter(|v| v.starts_with("whisper-") || v.starts_with("distil-whisper")).unwrap_or("whisper-large-v3-turbo"),
            "openai" => custom.filter(|v| *v == "whisper-1" || v.starts_with("gpt-4o-")).unwrap_or("gpt-4o-mini-transcribe"),
            "gemini" => custom
                .filter(|v| {
                    v.starts_with("gemini-")
                        && !v.contains("hydrogen")
                        && !v.contains("argon")
                        && !v.ends_with("-low")
                        && !v.ends_with("-medium")
                        && !v.ends_with("-high")
                        && !v.starts_with("gemini-2")
                })
                .unwrap_or("gemini-3.8-flash"),
            _ => custom.unwrap_or("gemini-3.8-flash-low"),
        }
    }

    pub fn effective_talking_model(&self) -> &str {
        let m = self.talking_model.trim();
        let custom = if m.is_empty() || m.eq_ignore_ascii_case("default") { None } else { Some(m) };
        match self.talking_engine.as_str() {
            "claude" => custom.unwrap_or("haiku"),
            "anthropic" => custom.unwrap_or("claude-haiku-4-5-20251001"),
            "gemini" => custom
                .filter(|v| {
                    v.starts_with("gemini-")
                        && !v.contains("hydrogen")
                        && !v.contains("argon")
                        && !v.ends_with("-low")
                        && !v.ends_with("-medium")
                        && !v.ends_with("-high")
                        && !v.starts_with("gemini-2")
                })
                .unwrap_or("gemini-3.8-flash"),
            "groq" => custom.filter(|v| !v.starts_with("gemini-")).unwrap_or("llama-3.1-8b-instant"),
            "openai" => custom.unwrap_or("gpt-4o-mini"),
            _ => custom.unwrap_or("gemini-3.8-flash-low"),
        }
    }

    /// Single configured server-side TTS provider (empty when TTS is "off"; no fallback chain).
    pub fn effective_tts_chain(&self) -> Vec<String> {
        if self.tts_provider == "off" {
            return Vec::new();
        }
        let norm = if self.tts_provider == "browser" { "windows" } else { self.tts_provider.as_str() };
        if matches!(norm, "kokoro" | "gemini" | "gcloud" | "openai" | "windows") {
            vec![norm.to_string()]
        } else {
            vec!["windows".to_string()]
        }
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
        if !matches!(self.stt_provider.as_str(), "auto" | "parakeet" | "groq" | "gemini" | "openai" | "agy" | "browser") {
            return Err("STT provider must be auto, parakeet, groq, gemini, openai, agy or browser".into());
        }
        if !valid_model(&self.stt_model) {
            return Err("Invalid STT model name".into());
        }
        if !matches!(self.stt_variant.as_str(), "" | "auto" | "fp32" | "fp16" | "int8") {
            return Err("STT variant must be auto, fp32, fp16 or int8".into());
        }
        if !matches!(self.tts_provider.as_str(), "browser" | "windows" | "gemini" | "gcloud" | "openai" | "kokoro" | "off") {
            return Err("TTS provider must be kokoro, gemini, gcloud, openai, windows, or off".into());
        }
        if !matches!(self.tts_variant.as_str(), "" | "auto" | "fp32" | "fp16" | "int8") {
            return Err("TTS variant must be auto, fp32, fp16 or int8".into());
        }
        if self.tts_providers.len() > 8
            || self.tts_providers.iter().any(|p| !matches!(p.as_str(), "kokoro" | "gemini" | "gcloud" | "openai" | "windows"))
        {
            return Err("TTS providers must only contain kokoro, gemini, gcloud, openai, or windows".into());
        }
        if self.tts_voice.len() > 160 || self.tts_voice.chars().any(char::is_control) {
            return Err("Invalid TTS voice name".into());
        }
        if !self.tts_rate.is_finite() || !(0.5..=2.0).contains(&self.tts_rate) {
            return Err("TTS rate must be 0.5 to 2.0".into());
        }
        if !matches!(self.talking_engine.as_str(), "agy" | "claude" | "anthropic" | "gemini" | "groq" | "openai") {
            return Err("Talking engine must be agy, claude, anthropic, gemini, groq or openai".into());
        }
        if !valid_model(&self.talking_model) {
            return Err("Invalid talking model name".into());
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
        if s.stt_provider == "browser" {
            s.stt_provider = "auto".into();
        }
        if s.tts_provider == "browser" {
            s.tts_provider = "windows".into();
        }
        let patched_chain = p.contains_key("ttsProviders");
        let patched_single = p.contains_key("ttsProvider");
        if patched_chain && !patched_single && s.tts_provider != "off" {
            if let Some(first) = s.tts_providers.first() {
                s.tts_provider = first.clone();
            }
        } else if patched_single && !patched_chain && s.tts_provider != "off" {
            s.tts_providers = vec![s.tts_provider.clone()];
        }
        for field in [&mut s.claude_model, &mut s.agy_model, &mut s.stt_model, &mut s.tts_voice, &mut s.talking_model] {
            if field.trim().eq_ignore_ascii_case("default") {
                field.clear();
            } else {
                *field = field.trim().to_string();
            }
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
        assert_eq!((old.stt_provider.as_str(), old.tts_provider.as_str(), old.talking_enabled, old.talking_engine.as_str()), ("auto", "windows", false, "agy"));
        assert_eq!(old.effective_stt_model(), "gemini-3.8-flash-low");
        assert_eq!(old.effective_talking_model(), "gemini-3.8-flash-low");

        let tv = d.merged(&json!({
            "sttProvider": "agy",
            "sttModel": "gemini-4-hydrogen-low",
            "ttsProvider": "windows",
            "ttsVoice": "Microsoft Mark",
            "ttsRate": 1.25,
            "talkingEnabled": true,
            "talkingEngine": "claude",
            "talkingModel": ""
        })).unwrap();
        assert_eq!(tv.tts_voice, "Microsoft Mark");
        assert_eq!(tv.effective_stt_model(), "gemini-4-hydrogen-low");
        // Switching to direct providers ignores AGY-only model aliases
        assert_eq!(tv.effective_stt_model_for("groq"), "whisper-large-v3-turbo");
        assert_eq!(tv.effective_stt_model_for("gemini"), "gemini-3.8-flash");
        assert_eq!(tv.effective_stt_model_for("openai"), "gpt-4o-mini-transcribe");
        assert_eq!(tv.effective_talking_model(), "haiku");

        let direct = d.merged(&json!({
            "sttProvider": "groq",
            "sttModel": "whisper-large-v3",
            "talkingEngine": "gemini",
            "talkingModel": "gemini-2.5-flash-lite"
        })).unwrap();
        assert_eq!(direct.effective_stt_model(), "whisper-large-v3");
        // Retired 2.x IDs fall back to the current Gemini Flash
        assert_eq!(direct.effective_talking_model(), "gemini-3.8-flash");

        assert!(d.merged(&json!({ "sttProvider": "nope" })).is_err());
        assert!(d.merged(&json!({ "ttsProvider": "openai", "ttsVoice": "nova" })).is_ok());
        let cloud = d.merged(&json!({ "ttsProvider": "gcloud", "ttsVoice": "es-US-Neural2-A" })).unwrap();
        assert_eq!(cloud.effective_tts_chain(), vec!["gcloud"]);
        let chain = d.merged(&json!({ "ttsProviders": ["kokoro", "gemini", "windows"] })).unwrap();
        assert_eq!(chain.tts_provider, "kokoro");
        assert_eq!(chain.effective_tts_chain(), vec!["kokoro"]);
        assert!(d.merged(&json!({ "ttsProviders": ["invalid"] })).is_err());
        assert!(d.merged(&json!({ "ttsVoice": "bad\nvoice" })).is_err());
        assert!(d.merged(&json!({ "ttsProvider": "nope" })).is_err());
        assert!(d.merged(&json!({ "ttsRate": 3.0 })).is_err());
        assert!(d.merged(&json!({ "talkingEngine": "gpt" })).is_err());
        let anth = d.merged(&json!({ "talkingEngine": "anthropic", "talkingModel": "" })).unwrap();
        assert_eq!(anth.effective_talking_model(), "claude-haiku-4-5-20251001");
        let variants = d.merged(&json!({ "sttVariant": "int8", "ttsVariant": "fp32" })).unwrap();
        assert_eq!(variants.stt_variant, "int8");
        assert_eq!(variants.tts_variant, "fp32");
        let variants_fp16 = d.merged(&json!({ "sttVariant": "fp16", "ttsVariant": "fp16" })).unwrap();
        assert_eq!(variants_fp16.stt_variant, "fp16");
        assert_eq!(variants_fp16.tts_variant, "fp16");
        assert!(d.merged(&json!({ "sttVariant": "q4" })).is_err());
        assert!(d.merged(&json!({ "ttsVariant": "q4" })).is_err());
        assert!(!old.talking_dnd);
        assert!(d.merged(&json!({ "talkingDnd": true })).unwrap().talking_dnd);
    }
}
