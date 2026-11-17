//! Online voice (direct Groq/Gemini/OpenAI REST APIs + AGY/Claude CLI) and Windows SAPI TTS fallback.
use crate::infra::{cli, dpapi, whisper};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        atomic::{AtomicU64, Ordering},
        OnceLock,
    },
    time::{Duration, Instant},
};
use tokio::process::Command;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);
static HTTP: OnceLock<reqwest::Client> = OnceLock::new();

pub const GROQ_STT_URL: &str = "https://api.groq.com/openai/v1/audio/transcriptions";
pub const OPENAI_STT_URL: &str = "https://api.openai.com/v1/audio/transcriptions";
pub const OPENAI_TTS_URL: &str = "https://api.openai.com/v1/audio/speech";
pub const OPENAI_CHAT_URL: &str = "https://api.openai.com/v1/chat/completions";
pub const GROQ_CHAT_URL: &str = "https://api.groq.com/openai/v1/chat/completions";
pub const ANTHROPIC_MESSAGES_URL: &str = "https://api.anthropic.com/v1/messages";

fn http() -> &'static reqwest::Client {
    HTTP.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .pool_idle_timeout(Duration::from_secs(90))
            .build()
            .expect("reqwest client")
    })
}

#[derive(Debug, Clone, Default)]
pub struct CliReply {
    pub text: String,
    pub cost_usd: Option<f64>,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub duration_ms: u64,
}

struct TempDirGuard(PathBuf);
impl TempDirGuard {
    fn new(prefix: &str) -> Result<Self, String> {
        let id = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("{prefix}-{}-{id}", std::process::id()));
        std::fs::create_dir_all(&dir).map_err(|e| format!("temp dir: {e}"))?;
        Ok(Self(dir))
    }
    fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Encodes normalized [-1.0, 1.0] 16 kHz mono float samples as a standard 16-bit PCM RIFF/WAVE file.
pub fn encode_wav_16k_mono(samples: &[f32]) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let riff_len = 36u32.saturating_add(data_len);
    let mut buf = Vec::with_capacity(44 + data_len as usize);
    buf.extend_from_slice(b"RIFF");
    buf.extend_from_slice(&riff_len.to_le_bytes());
    buf.extend_from_slice(b"WAVEfmt ");
    buf.extend_from_slice(&16u32.to_le_bytes()); // PCM fmt chunk size
    buf.extend_from_slice(&1u16.to_le_bytes()); // PCM format
    buf.extend_from_slice(&1u16.to_le_bytes()); // mono
    buf.extend_from_slice(&16_000u32.to_le_bytes()); // sample rate
    buf.extend_from_slice(&32_000u32.to_le_bytes()); // byte rate = 16000 * 1 * 2
    buf.extend_from_slice(&2u16.to_le_bytes()); // block align
    buf.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&data_len.to_le_bytes());
    for &s in samples {
        let q = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        buf.extend_from_slice(&q.to_le_bytes());
    }
    buf
}

fn parse_last_json(raw: &str) -> Option<Value> {
    if let Ok(v) = serde_json::from_str::<Value>(raw.trim()) {
        return Some(v);
    }
    for (idx, _) in raw.match_indices('{') {
        if let Ok(v) = serde_json::from_str::<Value>(&raw[idx..]) {
            return Some(v);
        }
    }
    None
}

fn clean_transcript(raw: &str) -> String {
    let t = raw.trim().trim_matches('"').trim();
    if t.eq_ignore_ascii_case("[SILENCE]") || t.eq_ignore_ascii_case("SILENCE") {
        return String::new();
    }
    whisper::strip_noise_tags(t)
}

fn prepare_wav(samples: &mut Vec<f32>) -> Option<Vec<u8>> {
    if samples.len() < 4000 || !whisper::normalize(samples) {
        return None;
    }
    Some(encode_wav_16k_mono(samples))
}

fn stt_prompt(target_ref: &str, lang: Option<&str>) -> String {
    let lang_hint = match lang {
        Some("es") => " The speaker is likely speaking Spanish.".to_string(),
        Some("en") => " The speaker is likely speaking English.".to_string(),
        Some(l) if !l.is_empty() && l != "auto" => format!(" The speaker language hint is '{l}'."),
        _ => String::new(),
    };
    format!(
        "Transcribe verbatim the spoken words {target_ref}.{lang_hint} Return ONLY the spoken text with natural punctuation, \
         no quotes, no explanation. If there is no intelligible speech, output exactly [SILENCE]."
    )
}

fn key_file(ws: &Path, provider: &str) -> Result<PathBuf, String> {
    if !matches!(provider, "gemini" | "groq" | "openai" | "anthropic") {
        return Err(format!("Unsupported voice API key provider: {provider}"));
    }
    Ok(ws.join("secrets").join(format!("{provider}.key.dpapi")))
}

fn env_vars_for(provider: &str) -> &'static [&'static str] {
    match provider {
        "gemini" => &["GEMINI_API_KEY", "GOOGLE_API_KEY"],
        "groq" => &["GROQ_API_KEY"],
        "openai" => &["OPENAI_API_KEY"],
        "anthropic" => &["ANTHROPIC_API_KEY"],
        _ => &[],
    }
}

/// Resolves an API key for `provider` ("gemini", "groq", "openai"), preferring DPAPI-encrypted workspace secrets,
/// then standard environment variables. Returns `(key, source)` where `source` is `"saved"` or `"env"`.
pub fn resolve_api_key(ws: &Path, provider: &str) -> Option<(String, &'static str)> {
    if let Ok(path) = key_file(ws, provider) {
        if let Ok(enc) = std::fs::read(path) {
            if let Ok(raw) = dpapi::unprotect(&enc) {
                if let Ok(s) = String::from_utf8(raw) {
                    let k = s.trim().to_string();
                    if !k.is_empty() {
                        return Some((k, "saved"));
                    }
                }
            }
        }
    }
    for name in env_vars_for(provider) {
        if let Ok(val) = std::env::var(name) {
            let k = val.trim().to_string();
            if !k.is_empty() {
                return Some((k, "env"));
            }
        }
    }
    None
}

pub fn save_api_key(ws: &Path, provider: &str, api_key: &str) -> Result<(), String> {
    let path = key_file(ws, provider)?;
    let trimmed = api_key.trim();
    if trimmed.len() < 12 || trimmed.chars().any(char::is_whitespace) {
        return Err("API key looks invalid (too short or contains whitespace)".into());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("create secrets dir: {e}"))?;
    }
    let enc = dpapi::protect(trimmed.as_bytes()).map_err(|e| format!("DPAPI protect failed: {e}"))?;
    std::fs::write(path, enc).map_err(|e| format!("write key file: {e}"))
}

pub fn delete_api_key(ws: &Path, provider: &str) -> Result<(), String> {
    let path = key_file(ws, provider)?;
    if path.exists() {
        std::fs::remove_file(path).map_err(|e| format!("remove key file: {e}"))?;
    }
    Ok(())
}

pub fn voice_keys_status(ws: &Path) -> Value {
    let mut out = serde_json::Map::new();
    for p in ["groq", "gemini", "openai", "anthropic"] {
        let info = match resolve_api_key(ws, p) {
            Some((_, src)) => json!({ "configured": true, "source": src }),
            None => json!({ "configured": false, "source": Value::Null }),
        };
        out.insert(p.to_string(), info);
    }
    Value::Object(out)
}

fn extract_gemini_text(v: &Value) -> String {
    v["candidates"][0]["content"]["parts"]
        .as_array()
        .map(|parts| {
            parts
                .iter()
                .filter_map(|p| p["text"].as_str())
                .collect::<Vec<_>>()
                .join("")
        })
        .unwrap_or_default()
}

/// reqwest's Display stops at "error sending request"; walk the source chain so the real cause
/// (timeout, DNS, TLS, connection reset) reaches the user.
fn describe_reqwest(e: reqwest::Error) -> String {
    let timed_out = e.is_timeout();
    let e = e.without_url();
    let mut msg = e.to_string();
    let mut src = std::error::Error::source(&e);
    while let Some(s) = src {
        let part = s.to_string();
        if !msg.contains(&part) {
            msg.push_str(": ");
            msg.push_str(&part);
        }
        src = s.source();
    }
    if timed_out && !msg.contains("timed out") {
        msg.push_str(" (timed out)");
    }
    msg
}

/// POST JSON to Gemini, retrying once when the connection failed or a pooled connection was
/// dropped by the server. Timeouts are not retried (the request may still be running upstream).
async fn gemini_post(
    url: &str,
    api_key: &str,
    body: &Value,
    what: &str,
    timeout: Duration,
) -> Result<reqwest::Response, String> {
    let send = || http().post(url).header("x-goog-api-key", api_key).timeout(timeout).json(body).send();
    match send().await {
        Ok(res) => Ok(res),
        Err(e) if !e.is_timeout() && (e.is_connect() || e.is_request()) => {
            tokio::time::sleep(Duration::from_millis(300)).await;
            send().await.map_err(|e2| format!("Gemini {what} request failed (after retry): {}", describe_reqwest(e2)))
        }
        Err(e) => Err(format!("Gemini {what} request failed: {}", describe_reqwest(e))),
    }
}

/// Stable models tried when the configured one is retired (404), overloaded (429/500/503) or hangs.
/// Newest Flash releases are often saturated for days after launch; these answer in ~1s.
const GEMINI_FALLBACKS: &[&str] = &["gemini-3.5-flash", "gemini-3.1-flash-lite"];

fn gemini_gen_cfg(model: &str, base: Value) -> Value {
    let mut cfg = base;
    if model.starts_with("gemini-2.5") {
        cfg["thinkingConfig"] = json!({ "thinkingBudget": 0 });
    } else if model.starts_with("gemini-3") {
        cfg["thinkingConfig"] = json!({ "thinkingLevel": "low" });
    }
    cfg
}

/// `generateContent` on `model`, falling back through `GEMINI_FALLBACKS` on 404/429/5xx/timeout.
/// The primary gets a short deadline when a fallback remains so a saturated model can't eat the
/// whole voice turn. Returns the parsed JSON on success.
async fn gemini_generate(
    api_key: &str,
    model: &str,
    what: &str,
    build_body: impl Fn(&str) -> Value,
) -> Result<Value, String> {
    let mut chain: Vec<&str> = vec![model];
    chain.extend(GEMINI_FALLBACKS.iter().copied().filter(|m| *m != model));
    let mut errors = Vec::new();
    for (i, m) in chain.iter().enumerate() {
        let last = i + 1 == chain.len();
        let timeout = Duration::from_secs(if last { 20 } else { 8 });
        let url = format!("https://generativelanguage.googleapis.com/v1beta/models/{m}:generateContent");
        let res = match gemini_post(&url, api_key, &build_body(m), what, timeout).await {
            Ok(r) => r,
            Err(e) => {
                errors.push(format!("{m}: {e}"));
                continue;
            }
        };
        let status = res.status();
        let raw = res.text().await.map_err(|e| format!("Gemini {what} read failed: {}", e.without_url()))?;
        if status.is_success() {
            if i > 0 {
                eprintln!("[voice] Gemini {what}: {model} unavailable, answered by {m}");
            }
            return serde_json::from_str(&raw).map_err(|_| format!("Gemini {what} returned non-JSON"));
        }
        let err = extract_http_error("Gemini", status, &raw);
        let retryable = matches!(status.as_u16(), 404 | 429 | 500 | 502 | 503 | 504);
        if !retryable {
            return Err(err);
        }
        errors.push(format!("{m}: {err}"));
    }
    Err(format!("All Gemini models failed for {what}. {}", errors.join(" | ")))
}

fn extract_http_error(provider: &str, status: reqwest::StatusCode, body: &str) -> String {
    let msg = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v["error"]["message"].as_str().map(str::to_string))
        .unwrap_or_else(|| body.trim().chars().take(200).collect());
    format!("{provider} API HTTP {status}: {msg}")
}

/// Direct Gemini REST `generateContent` STT with inline base64 WAV (bypasses CLI boot & tool-call overhead).
pub async fn transcribe_gemini(
    mut samples: Vec<f32>,
    api_key: &str,
    model: &str,
    lang: Option<&str>,
) -> Result<CliReply, String> {
    let Some(wav) = prepare_wav(&mut samples) else {
        return Ok(CliReply::default());
    };
    let started = Instant::now();
    let prompt = stt_prompt("in this audio clip", lang);
    let audio_b64 = B64.encode(&wav);
    let parsed = gemini_generate(api_key, model, "STT", |m| {
        json!({
            "contents": [{
                "parts": [
                    { "text": prompt },
                    { "inlineData": { "mimeType": "audio/wav", "data": audio_b64 } }
                ]
            }],
            "generationConfig": gemini_gen_cfg(m, json!({ "temperature": 0.0, "maxOutputTokens": 512 })),
        })
    })
    .await?;
    let text = clean_transcript(&extract_gemini_text(&parsed));
    let u = &parsed["usageMetadata"];
    let in_tok = u["promptTokenCount"].as_u64().unwrap_or(0);
    let out_tok = u["candidatesTokenCount"].as_u64().unwrap_or(0);
    let cached_tok = u["cachedContentTokenCount"].as_u64().unwrap_or(0);
    // Conservative Gemini Flash audio rate estimate (~$1.00/1M audio input, ~$2.50/1M output for 2.5-flash; less for 2.0/lite).
    let cost = Some((in_tok as f64 * 1.00 + out_tok as f64 * 2.50) / 1_000_000.0);
    Ok(CliReply {
        text,
        cost_usd: cost,
        input_tokens: in_tok,
        output_tokens: out_tok,
        cache_read_tokens: cached_tok,
        duration_ms: started.elapsed().as_millis() as u64,
    })
}

/// Direct OpenAI-compatible Whisper REST STT (Groq `whisper-large-v3-turbo` or OpenAI `/v1/audio/transcriptions`).
pub async fn transcribe_whisper_api(
    endpoint: &str,
    label: &str,
    mut samples: Vec<f32>,
    api_key: &str,
    model: &str,
    lang: Option<&str>,
) -> Result<CliReply, String> {
    let Some(wav) = prepare_wav(&mut samples) else {
        return Ok(CliReply::default());
    };
    let audio_secs = samples.len() as f64 / 16_000.0;
    let started = Instant::now();
    let part = reqwest::multipart::Part::bytes(wav)
        .file_name("clip.wav")
        .mime_str("audio/wav")
        .map_err(|e| format!("multipart wav: {e}"))?;
    let mut form = reqwest::multipart::Form::new()
        .part("file", part)
        .text("model", model.to_string())
        .text("response_format", "json")
        .text("temperature", "0");
    if let Some(l) = lang.filter(|l| !l.is_empty() && *l != "auto") {
        form = form.text("language", l.to_string());
    }

    let res = http()
        .post(endpoint)
        .bearer_auth(api_key)
        .multipart(form)
        .send()
        .await
        .map_err(|e| format!("{label} STT request failed: {}", e.without_url()))?;
    let status = res.status();
    let raw = res.text().await.map_err(|e| format!("{label} STT read failed: {}", e.without_url()))?;
    if !status.is_success() {
        return Err(extract_http_error(label, status, &raw));
    }
    let parsed: Value = serde_json::from_str(&raw).map_err(|_| format!("{label} STT returned non-JSON"))?;
    let text = clean_transcript(parsed["text"].as_str().unwrap_or_default());
    let cost_per_sec = if label == "Groq" {
        0.04 / 3600.0
    } else if model.contains("mini") {
        0.003 / 60.0
    } else {
        0.006 / 60.0
    };
    Ok(CliReply {
        text,
        cost_usd: Some(audio_secs * cost_per_sec),
        input_tokens: 0,
        output_tokens: 0,
        cache_read_tokens: 0,
        duration_ms: started.elapsed().as_millis() as u64,
    })
}

/// Direct Gemini REST text completion for the talking agent (fast, no CLI boot).
pub async fn talk_gemini(api_key: &str, model: &str, system_prompt: &str, user_prompt: &str) -> Result<CliReply, String> {
    let started = Instant::now();
    let parsed = gemini_generate(api_key, model, "talking", |m| {
        json!({
            "systemInstruction": { "parts": [{ "text": system_prompt }] },
            "contents": [{ "role": "user", "parts": [{ "text": user_prompt }] }],
            "generationConfig": gemini_gen_cfg(m, json!({ "temperature": 0.3, "maxOutputTokens": 256 })),
        })
    })
    .await?;
    let u = &parsed["usageMetadata"];
    let in_tok = u["promptTokenCount"].as_u64().unwrap_or(0);
    let out_tok = u["candidatesTokenCount"].as_u64().unwrap_or(0);
    let cached_tok = u["cachedContentTokenCount"].as_u64().unwrap_or(0);
    Ok(CliReply {
        text: extract_gemini_text(&parsed).trim().to_string(),
        cost_usd: None,
        input_tokens: in_tok,
        output_tokens: out_tok,
        cache_read_tokens: cached_tok,
        duration_ms: started.elapsed().as_millis() as u64,
    })
}

/// Direct OpenAI-compatible chat completion for the talking agent (e.g. Groq Llama).
pub async fn talk_openai_compat(
    endpoint: &str,
    label: &str,
    api_key: &str,
    model: &str,
    system_prompt: &str,
    user_prompt: &str,
) -> Result<CliReply, String> {
    let started = Instant::now();
    let body = json!({
        "model": model,
        "temperature": 0.3,
        "max_tokens": 256,
        "messages": [
            { "role": "system", "content": system_prompt },
            { "role": "user", "content": user_prompt }
        ]
    });
    let res = http()
        .post(endpoint)
        .bearer_auth(api_key)
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("{label} talking request failed: {}", e.without_url()))?;
    let status = res.status();
    let raw = res.text().await.map_err(|e| format!("{label} talking read failed: {}", e.without_url()))?;
    if !status.is_success() {
        return Err(extract_http_error(label, status, &raw));
    }
    let parsed: Value = serde_json::from_str(&raw).map_err(|_| format!("{label} talking returned non-JSON"))?;
    let text = parsed["choices"][0]["message"]["content"].as_str().unwrap_or_default().trim().to_string();
    let u = &parsed["usage"];
    Ok(CliReply {
        text,
        cost_usd: None,
        input_tokens: u["prompt_tokens"].as_u64().unwrap_or(0),
        output_tokens: u["completion_tokens"].as_u64().unwrap_or(0),
        cache_read_tokens: u["prompt_tokens_details"]["cached_tokens"].as_u64().unwrap_or(0),
        duration_ms: started.elapsed().as_millis() as u64,
    })
}

/// Streaming Gemini talking turn via `streamGenerateContent?alt=sse`, invoking `on_delta` per text chunk.
pub async fn talk_gemini_stream<F>(
    api_key: &str,
    model: &str,
    system_prompt: &str,
    user_prompt: &str,
    mut on_delta: F,
) -> Result<CliReply, String>
where
    F: FnMut(&str) + Send,
{
    let started = Instant::now();
    let url = format!("https://generativelanguage.googleapis.com/v1beta/models/{model}:streamGenerateContent?alt=sse");
    let body = json!({
        "systemInstruction": { "parts": [{ "text": system_prompt }] },
        "contents": [{ "role": "user", "parts": [{ "text": user_prompt }] }],
        "generationConfig": gemini_gen_cfg(model, json!({ "temperature": 0.3, "maxOutputTokens": 256 })),
    });
    let mut res = gemini_post(&url, api_key, &body, "talking", Duration::from_secs(25)).await?;
    let status = res.status();
    if !status.is_success() {
        let raw = res.text().await.unwrap_or_default();
        return Err(extract_http_error("Gemini", status, &raw));
    }

    let mut full_text = String::new();
    let mut buf = String::new();
    let (mut in_tok, mut out_tok, mut cached_tok) = (0u64, 0u64, 0u64);

    while let Some(chunk) = res.chunk().await.map_err(|e| format!("Gemini stream read failed: {}", e.without_url()))? {
        buf.push_str(&String::from_utf8_lossy(&chunk));
        while let Some(pos) = buf.find('\n') {
            let line = buf[..pos].trim().to_string();
            buf.drain(..=pos);
            let Some(data) = line.strip_prefix("data:").map(str::trim) else { continue };
            if data.is_empty() || data == "[DONE]" {
                continue;
            }
            if let Ok(v) = serde_json::from_str::<Value>(data) {
                let delta = extract_gemini_text(&v);
                if !delta.is_empty() {
                    full_text.push_str(&delta);
                    on_delta(&delta);
                }
                let u = &v["usageMetadata"];
                if let Some(n) = u["promptTokenCount"].as_u64() { in_tok = n; }
                if let Some(n) = u["candidatesTokenCount"].as_u64() { out_tok = n; }
                if let Some(n) = u["cachedContentTokenCount"].as_u64() { cached_tok = n; }
            }
        }
    }

    Ok(CliReply {
        text: full_text.trim().to_string(),
        cost_usd: None,
        input_tokens: in_tok,
        output_tokens: out_tok,
        cache_read_tokens: cached_tok,
        duration_ms: started.elapsed().as_millis() as u64,
    })
}

/// Streaming OpenAI-compatible talking turn (e.g. Groq Llama), invoking `on_delta` per text chunk.
pub async fn talk_openai_compat_stream<F>(
    endpoint: &str,
    label: &str,
    api_key: &str,
    model: &str,
    system_prompt: &str,
    user_prompt: &str,
    mut on_delta: F,
) -> Result<CliReply, String>
where
    F: FnMut(&str) + Send,
{
    let started = Instant::now();
    let body = json!({
        "model": model,
        "temperature": 0.3,
        "max_tokens": 256,
        "stream": true,
        "messages": [
            { "role": "system", "content": system_prompt },
            { "role": "user", "content": user_prompt }
        ]
    });
    let mut res = http()
        .post(endpoint)
        .bearer_auth(api_key)
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("{label} talking stream failed: {}", e.without_url()))?;
    let status = res.status();
    if !status.is_success() {
        let raw = res.text().await.unwrap_or_default();
        return Err(extract_http_error(label, status, &raw));
    }

    let mut full_text = String::new();
    let mut buf = String::new();
    let (mut in_tok, mut out_tok, mut cached_tok) = (0u64, 0u64, 0u64);

    while let Some(chunk) = res.chunk().await.map_err(|e| format!("{label} stream read failed: {}", e.without_url()))? {
        buf.push_str(&String::from_utf8_lossy(&chunk));
        while let Some(pos) = buf.find('\n') {
            let line = buf[..pos].trim().to_string();
            buf.drain(..=pos);
            let Some(data) = line.strip_prefix("data:").map(str::trim) else { continue };
            if data.is_empty() || data == "[DONE]" {
                continue;
            }
            if let Ok(v) = serde_json::from_str::<Value>(data) {
                if let Some(delta) = v["choices"][0]["delta"]["content"].as_str() {
                    if !delta.is_empty() {
                        full_text.push_str(delta);
                        on_delta(delta);
                    }
                }
                let u = &v["usage"];
                if let Some(n) = u["prompt_tokens"].as_u64() { in_tok = n; }
                if let Some(n) = u["completion_tokens"].as_u64() { out_tok = n; }
                if let Some(n) = u["prompt_tokens_details"]["cached_tokens"].as_u64() { cached_tok = n; }
            }
        }
    }

    Ok(CliReply {
        text: full_text.trim().to_string(),
        cost_usd: None,
        input_tokens: in_tok,
        output_tokens: out_tok,
        cache_read_tokens: cached_tok,
        duration_ms: started.elapsed().as_millis() as u64,
    })
}

fn anthropic_request(api_key: &str, model: &str, system_prompt: &str, user_prompt: &str, stream: bool) -> reqwest::RequestBuilder {
    let body = json!({
        "model": model,
        "max_tokens": 256,
        "temperature": 0.3,
        "stream": stream,
        "system": system_prompt,
        "messages": [
            { "role": "user", "content": user_prompt }
        ]
    });
    http()
        .post(ANTHROPIC_MESSAGES_URL)
        .header("x-api-key", api_key)
        .header("anthropic-version", "2023-06-01")
        .json(&body)
}

/// Direct Anthropic Messages API completion for the talking agent.
pub async fn talk_anthropic(api_key: &str, model: &str, system_prompt: &str, user_prompt: &str) -> Result<CliReply, String> {
    let started = Instant::now();
    let res = anthropic_request(api_key, model, system_prompt, user_prompt, false)
        .send()
        .await
        .map_err(|e| format!("Anthropic talking request failed: {}", e.without_url()))?;
    let status = res.status();
    let raw = res.text().await.map_err(|e| format!("Anthropic talking read failed: {}", e.without_url()))?;
    if !status.is_success() {
        return Err(extract_http_error("Anthropic", status, &raw));
    }
    let parsed: Value = serde_json::from_str(&raw).map_err(|_| "Anthropic talking returned non-JSON".to_string())?;
    let text = parsed["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|b| b["type"].as_str() == Some("text"))
        .filter_map(|b| b["text"].as_str())
        .collect::<Vec<_>>()
        .join("")
        .trim()
        .to_string();
    let u = &parsed["usage"];
    Ok(CliReply {
        text,
        cost_usd: None,
        input_tokens: u["input_tokens"].as_u64().unwrap_or(0),
        output_tokens: u["output_tokens"].as_u64().unwrap_or(0),
        cache_read_tokens: u["cache_read_input_tokens"].as_u64().unwrap_or(0),
        duration_ms: started.elapsed().as_millis() as u64,
    })
}

/// Streaming Anthropic Messages API talking turn, invoking `on_delta` per text chunk.
pub async fn talk_anthropic_stream<F>(
    api_key: &str,
    model: &str,
    system_prompt: &str,
    user_prompt: &str,
    mut on_delta: F,
) -> Result<CliReply, String>
where
    F: FnMut(&str) + Send,
{
    let started = Instant::now();
    let mut res = anthropic_request(api_key, model, system_prompt, user_prompt, true)
        .send()
        .await
        .map_err(|e| format!("Anthropic talking stream failed: {}", e.without_url()))?;
    let status = res.status();
    if !status.is_success() {
        let raw = res.text().await.unwrap_or_default();
        return Err(extract_http_error("Anthropic", status, &raw));
    }

    let mut full_text = String::new();
    let mut buf = String::new();
    let (mut in_tok, mut out_tok, mut cached_tok) = (0u64, 0u64, 0u64);

    while let Some(chunk) = res.chunk().await.map_err(|e| format!("Anthropic stream read failed: {}", e.without_url()))? {
        buf.push_str(&String::from_utf8_lossy(&chunk));
        while let Some(pos) = buf.find('\n') {
            let line = buf[..pos].trim().to_string();
            buf.drain(..=pos);
            let Some(data) = line.strip_prefix("data:").map(str::trim) else { continue };
            if data.is_empty() || data == "[DONE]" {
                continue;
            }
            if let Ok(v) = serde_json::from_str::<Value>(data) {
                match v["type"].as_str() {
                    Some("message_start") => {
                        let u = &v["message"]["usage"];
                        if let Some(n) = u["input_tokens"].as_u64() { in_tok = n; }
                        if let Some(n) = u["cache_read_input_tokens"].as_u64() { cached_tok = n; }
                    }
                    Some("content_block_delta") => {
                        if v["delta"]["type"].as_str() == Some("text_delta") {
                            if let Some(delta) = v["delta"]["text"].as_str() {
                                if !delta.is_empty() {
                                    full_text.push_str(delta);
                                    on_delta(delta);
                                }
                            }
                        }
                    }
                    Some("message_delta") => {
                        let u = &v["usage"];
                        if let Some(n) = u["output_tokens"].as_u64() { out_tok = n; }
                    }
                    Some("error") => {
                        let msg = v["error"]["message"].as_str().unwrap_or("Anthropic stream error");
                        return Err(format!("Anthropic: {msg}"));
                    }
                    _ => {}
                }
            }
        }
    }

    Ok(CliReply {
        text: full_text.trim().to_string(),
        cost_usd: None,
        input_tokens: in_tok,
        output_tokens: out_tok,
        cache_read_tokens: cached_tok,
        duration_ms: started.elapsed().as_millis() as u64,
    })
}

/// Transcribes 16 kHz mono audio via `agy` (Gemini Flash / Hydrogen). Runs in an isolated temp dir so
/// workspace files aren't loaded into context.
pub async fn transcribe_agy(mut samples: Vec<f32>, model: &str, lang: Option<&str>) -> Result<CliReply, String> {
    let Some(wav) = prepare_wav(&mut samples) else {
        return Ok(CliReply::default());
    };
    let tmp = TempDirGuard::new("relie-stt")?;
    let clip_path = tmp.path().join("clip.wav");
    std::fs::write(&clip_path, wav).map_err(|e| format!("write clip.wav: {e}"))?;

    let prompt = stt_prompt("in clip.wav", lang);

    let run = Command::new(cli::agy_bin())
        .args([
            "--model",
            model,
            "--disable-slash-commands",
            "--dangerously-skip-permissions",
            "--output-format",
            "json",
            &format!("-p={prompt}"),
        ])
        .current_dir(tmp.path())
        .envs(cli::NO_SELF_UPDATE)
        .creation_flags(crate::infra::os::NO_WINDOW)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();

    let out = tokio::time::timeout(Duration::from_secs(35), run)
        .await
        .map_err(|_| "AGY transcription timed out".to_string())?
        .map_err(|e| format!("AGY STT failed to launch: {e}"))?;

    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() {
        let detail = stderr.trim().chars().chain(stdout.trim().chars()).take(240).collect::<String>();
        return Err(format!("AGY STT error: {detail}"));
    }
    let parsed = parse_last_json(&stdout).ok_or_else(|| "AGY STT returned non-JSON output".to_string())?;
    let text = clean_transcript(parsed["response"].as_str().unwrap_or_default());
    let u = &parsed["usage"];
    Ok(CliReply {
        text,
        cost_usd: None,
        input_tokens: u["input_tokens"].as_u64().unwrap_or(0),
        output_tokens: u["output_tokens"].as_u64().unwrap_or(0),
        cache_read_tokens: u["cache_read_tokens"].as_u64().unwrap_or(0),
        duration_ms: (parsed["duration_seconds"].as_f64().unwrap_or(0.0) * 1000.0).round() as u64,
    })
}

/// `agy` has no `--mcp-config` flag and ignores `.mcp.json` in `current_dir`, so `relie-backend` is
/// registered in agy's MCP registry with the live port. Once per port per process: spawning `agy mcp add`
/// on every voice turn added dead air before speech.
async fn ensure_agy_mcp(port: u16, token: &str) {
    static AGY_MCP_PORT: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(0);
    if AGY_MCP_PORT.load(Ordering::Relaxed) == port {
        return;
    }
    let header = format!("{}: {token}", crate::api::http::TOKEN_HEADER);
    let url = format!("http://127.0.0.1:{port}/api/mcp/relie");
    let added = Command::new(cli::agy_bin())
        .args(["mcp", "add", "--type", "http", "--header", &header, "relie-backend", &url])
        .envs(cli::NO_SELF_UPDATE)
        .creation_flags(crate::infra::os::NO_WINDOW)
        .stdin(Stdio::null())
        .output()
        .await;
    if added.is_ok_and(|o| o.status.success()) {
        AGY_MCP_PORT.store(port, Ordering::Relaxed);
    }
}

fn claude_relie_mcp_config(port: u16, token: &str) -> serde_json::Value {
    serde_json::json!({
        "mcpServers": {
            "relie-backend": {
                "type": "http",
                "url": format!("http://127.0.0.1:{port}/api/mcp/relie"),
                "headers": {
                    crate::api::http::TOKEN_HEADER: token
                }
            }
        }
    })
}

/// Runs a lightweight single-turn text completion on `agy` or `claude` in an empty temp dir with built-in tools
/// disabled (for claude) and `relie-backend` MCP wired in so the talking agent can control Relie.
pub async fn talk_cli(
    engine: &str,
    model: &str,
    system_prompt: &str,
    user_prompt: &str,
    port: u16,
    token: &str,
) -> Result<CliReply, String> {
    let tmp = TempDirGuard::new("relie-talk")?;
    let mcp_path = tmp.path().join("relie-mcp.json");
    let mcp_cfg = claude_relie_mcp_config(port, token);
    std::fs::write(&mcp_path, mcp_cfg.to_string())
        .map_err(|e| format!("Failed to write talking MCP config: {e}"))?;
    let mcp_path_str = mcp_path.to_string_lossy().into_owned();

    let mut cmd = match engine {
        "claude" => {
            let mut c = Command::new(cli::claude_bin());
            c.args([
                "-p",
                user_prompt,
                "--model",
                model,
                "--tools",
                "",
                "--disable-slash-commands",
                "--strict-mcp-config",
                "--mcp-config",
                &mcp_path_str,
                "--dangerously-skip-permissions",
                "--system-prompt",
                system_prompt,
                "--output-format",
                "json",
            ]);
            c
        }
        "agy" => {
            ensure_agy_mcp(port, token).await;
            let mut c = Command::new(cli::agy_bin());
            c.args([
                "--model",
                model,
                "--disable-slash-commands",
                "--dangerously-skip-permissions",
                "--output-format",
                "json",
                &format!("-p={system_prompt}\n\n{user_prompt}"),
            ]);
            c
        }
        other => return Err(format!("Unsupported talking engine: {other}")),
    };

    let run = cmd
        .current_dir(tmp.path())
        .envs(cli::NO_SELF_UPDATE)
        .creation_flags(crate::infra::os::NO_WINDOW)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();

    let out = tokio::time::timeout(Duration::from_secs(25), run)
        .await
        .map_err(|_| format!("{engine} talking agent timed out"))?
        .map_err(|e| format!("{engine} talking agent failed: {e}"))?;

    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() {
        let detail = stderr.trim().chars().chain(stdout.trim().chars()).take(240).collect::<String>();
        return Err(format!("{engine} talking error: {detail}"));
    }

    let parsed = parse_last_json(&stdout).ok_or_else(|| format!("{engine} talking returned non-JSON output"))?;
    if engine == "claude" {
        let u = &parsed["usage"];
        Ok(CliReply {
            text: parsed["result"].as_str().unwrap_or_default().trim().to_string(),
            cost_usd: parsed["total_cost_usd"].as_f64(),
            input_tokens: u["input_tokens"].as_u64().unwrap_or(0) + u["cache_creation_input_tokens"].as_u64().unwrap_or(0),
            output_tokens: u["output_tokens"].as_u64().unwrap_or(0),
            cache_read_tokens: u["cache_read_input_tokens"].as_u64().unwrap_or(0),
            duration_ms: parsed["duration_ms"].as_u64().unwrap_or(0),
        })
    } else {
        let u = &parsed["usage"];
        Ok(CliReply {
            text: parsed["response"].as_str().unwrap_or_default().trim().to_string(),
            cost_usd: None,
            input_tokens: u["input_tokens"].as_u64().unwrap_or(0),
            output_tokens: u["output_tokens"].as_u64().unwrap_or(0),
            cache_read_tokens: u["cache_read_tokens"].as_u64().unwrap_or(0),
            duration_ms: (parsed["duration_seconds"].as_f64().unwrap_or(0.0) * 1000.0).round() as u64,
        })
    }
}

/// Streams a single-turn text completion from `claude` CLI using `stream-json`
/// and invokes `on_delta` for each text token as it arrives.
pub async fn talk_claude_stream<F>(
    model: &str,
    system_prompt: &str,
    user_prompt: &str,
    port: u16,
    token: &str,
    mut on_delta: F,
) -> Result<CliReply, String>
where
    F: FnMut(&str),
{
    use tokio::io::{AsyncBufReadExt, BufReader};

    let tmp = TempDirGuard::new("relie-talk")?;
    let mcp_path = tmp.path().join("relie-mcp.json");
    let mcp_cfg = claude_relie_mcp_config(port, token);
    std::fs::write(&mcp_path, mcp_cfg.to_string())
        .map_err(|e| format!("Failed to write talking MCP config: {e}"))?;
    let mcp_path_str = mcp_path.to_string_lossy().into_owned();

    let mut cmd = Command::new(cli::claude_bin());
    cmd.args([
        "-p",
        user_prompt,
        "--model",
        model,
        "--tools",
        "",
        "--disable-slash-commands",
        "--strict-mcp-config",
        "--mcp-config",
        &mcp_path_str,
        "--dangerously-skip-permissions",
        "--system-prompt",
        system_prompt,
        "--output-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
    ])
    .current_dir(tmp.path())
    .envs(cli::NO_SELF_UPDATE)
    .creation_flags(crate::infra::os::NO_WINDOW)
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .kill_on_drop(true);

    let mut child = cmd.spawn().map_err(|e| format!("claude talking agent failed: {e}"))?;
    let stdout = child.stdout.take().ok_or("claude stdout missing")?;
    let stderr = child.stderr.take();

    let stream_fut = async {
        let mut lines = BufReader::new(stdout).lines();
        let mut result_val: Option<serde_json::Value> = None;
        let mut accumulated = String::new();
        while let Ok(Some(line)) = lines.next_line().await {
            let Ok(v) = serde_json::from_str::<serde_json::Value>(&line) else { continue };
            match v["type"].as_str() {
                Some("stream_event") => {
                    let ev = &v["event"];
                    if ev["type"].as_str() == Some("content_block_delta")
                        && ev["delta"]["type"].as_str() == Some("text_delta")
                    {
                        if let Some(delta) = ev["delta"]["text"].as_str() {
                            if !delta.is_empty() {
                                accumulated.push_str(delta);
                                on_delta(delta);
                            }
                        }
                    }
                }
                Some("result") => {
                    result_val = Some(v);
                }
                _ => {}
            }
        }
        (result_val, accumulated)
    };

    let (result_val, accumulated) = tokio::time::timeout(Duration::from_secs(25), stream_fut)
        .await
        .map_err(|_| "claude talking agent timed out".to_string())?;

    let status = child
        .wait()
        .await
        .map_err(|e| format!("claude talking agent wait failed: {e}"))?;

    if !status.success() {
        let mut err_buf = String::new();
        if let Some(mut se) = stderr {
            use tokio::io::AsyncReadExt;
            let _ = se.read_to_string(&mut err_buf).await;
        }
        let detail = err_buf.trim().chars().take(240).collect::<String>();
        return Err(format!("claude talking error: {detail}"));
    }

    let parsed = result_val.ok_or_else(|| "claude talking returned no result event".to_string())?;
    let u = &parsed["usage"];
    let text = parsed["result"]
        .as_str()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| accumulated.trim().to_string());

    Ok(CliReply {
        text,
        cost_usd: parsed["total_cost_usd"].as_f64(),
        input_tokens: u["input_tokens"].as_u64().unwrap_or(0) + u["cache_creation_input_tokens"].as_u64().unwrap_or(0),
        output_tokens: u["output_tokens"].as_u64().unwrap_or(0),
        cache_read_tokens: u["cache_read_input_tokens"].as_u64().unwrap_or(0),
        duration_ms: parsed["duration_ms"].as_u64().unwrap_or(0),
    })
}

/// The warm agy process is replaced after this many turns: its conversation (one state snapshot and one
/// reply per turn) only grows. Turn latency itself stayed flat over 7 turns (measured 2026-11).
const AGY_TALK_MAX_TURNS: u32 = 12;
/// The warm agy process is stopped after this long without a voice turn.
const AGY_TALK_IDLE: Duration = Duration::from_secs(600);

static AGY_TALKER: OnceLock<tokio::sync::Mutex<Option<AgyTalker>>> = OnceLock::new();

/// A warm `agy` print-mode process for the talking agent: one stream-json line in per turn, text deltas out.
/// Starting agy takes 2-3 s before the model is even called (measured 2026-11), so the process is kept
/// between turns instead of being spawned for each one.
struct AgyTalker {
    child: tokio::process::Child,
    stdin: tokio::process::ChildStdin,
    lines: tokio::io::Lines<tokio::io::BufReader<tokio::process::ChildStdout>>,
    model: String,
    system_prompt: String,
    turns: u32,
    last_used: Instant,
    _tmp: TempDirGuard,
}

impl AgyTalker {
    async fn spawn(model: &str, system_prompt: &str, port: u16, token: &str) -> Result<Self, String> {
        use tokio::io::AsyncBufReadExt;
        ensure_agy_mcp(port, token).await;
        let tmp = TempDirGuard::new("relie-talk")?;
        let mut child = Command::new(cli::agy_bin())
            .args([
                "--model",
                model,
                "--disable-slash-commands",
                "--dangerously-skip-permissions",
                "--input-format",
                "stream-json",
                "--output-format",
                "stream-json",
            ])
            .current_dir(tmp.path())
            .envs(cli::NO_SELF_UPDATE)
            .creation_flags(crate::infra::os::NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("agy talking agent failed to start: {e}"))?;
        let stdin = child.stdin.take().ok_or("agy talking agent missing stdin")?;
        let stdout = child.stdout.take().ok_or("agy talking agent missing stdout")?;
        Ok(Self {
            child,
            stdin,
            lines: tokio::io::BufReader::new(stdout).lines(),
            model: model.to_string(),
            system_prompt: system_prompt.to_string(),
            turns: 0,
            last_used: Instant::now(),
            _tmp: tmp,
        })
    }

    fn usable(&mut self, model: &str, system_prompt: &str) -> bool {
        self.model == model
            && self.system_prompt == system_prompt
            && self.turns < AGY_TALK_MAX_TURNS
            && self.last_used.elapsed() < AGY_TALK_IDLE
            && matches!(self.child.try_wait(), Ok(None))
    }

    async fn turn<F: FnMut(&str)>(&mut self, user_prompt: &str, on_delta: &mut F) -> Result<CliReply, String> {
        use tokio::io::AsyncWriteExt;
        let started = Instant::now();
        // agy has no system-prompt flag: the instructions open the conversation and stay in its context.
        let content = if self.turns == 0 {
            format!("{}\n\n{user_prompt}", self.system_prompt)
        } else {
            user_prompt.to_string()
        };
        let mut line = json!({ "event": "user", "message": { "role": "user", "content": content } }).to_string();
        line.push('\n');
        self.stdin.write_all(line.as_bytes()).await.map_err(|e| format!("agy talking agent write failed: {e}"))?;
        self.stdin.flush().await.map_err(|e| format!("agy talking agent write failed: {e}"))?;
        self.turns += 1;

        let mut reply = CliReply::default();
        loop {
            let raw = self
                .lines
                .next_line()
                .await
                .map_err(|e| format!("agy talking agent read failed: {e}"))?
                .ok_or("agy talking agent exited mid-turn")?;
            let Ok(v) = serde_json::from_str::<Value>(&raw) else { continue };
            match v["event"].as_str() {
                Some("step_update") => {
                    let step = &v["step_update"];
                    if step["step_type"].as_str() != Some("agent_response") {
                        continue;
                    }
                    if let Some(delta) = step["text_delta"].as_str().filter(|d| !d.is_empty()) {
                        reply.text.push_str(delta);
                        on_delta(delta);
                    }
                    // Usage arrives on the step's last update. Here `input_tokens` leaves out the cached
                    // ones, while `CliReply` counts them in.
                    let u = &step["usage"];
                    let cached = u["cache_read_tokens"].as_u64().unwrap_or(0);
                    reply.input_tokens += u["input_tokens"].as_u64().unwrap_or(0) + cached;
                    reply.output_tokens += u["output_tokens"].as_u64().unwrap_or(0);
                    reply.cache_read_tokens += cached;
                }
                Some("result") => {
                    let res = &v["result"];
                    if res["status"].as_str() != Some("SUCCESS") {
                        let detail: String = res["error"].as_str().unwrap_or("unknown error").chars().take(240).collect();
                        return Err(format!("agy talking error: {detail}"));
                    }
                    if reply.text.trim().is_empty() {
                        reply.text = res["response"].as_str().unwrap_or_default().to_string();
                    }
                    break;
                }
                _ => {}
            }
        }
        reply.text = reply.text.trim().to_string();
        reply.duration_ms = started.elapsed().as_millis() as u64;
        self.last_used = Instant::now();
        Ok(reply)
    }
}

/// Stops the warm agy process once it has sat unused for `AGY_TALK_IDLE`.
fn reap_agy_talker_later() {
    tokio::spawn(async {
        tokio::time::sleep(AGY_TALK_IDLE + Duration::from_secs(1)).await;
        let Some(lock) = AGY_TALKER.get() else { return };
        if let Ok(mut guard) = lock.try_lock() {
            if guard.as_ref().is_some_and(|t| t.last_used.elapsed() >= AGY_TALK_IDLE) {
                *guard = None;
            }
        }
    });
}

/// Starts the warm agy process ahead of the next voice turn (the UI calls this when push-to-talk begins,
/// so agy boots while the user is still speaking). Does nothing when one is ready or a turn is running.
pub async fn warm_agy_talker(model: String, system_prompt: String, port: u16, token: String) {
    let lock = AGY_TALKER.get_or_init(|| tokio::sync::Mutex::new(None));
    let Ok(mut guard) = lock.try_lock() else { return };
    if guard.as_mut().is_some_and(|t| t.usable(&model, &system_prompt)) {
        return;
    }
    *guard = None;
    match AgyTalker::spawn(&model, &system_prompt, port, &token).await {
        Ok(t) => {
            *guard = Some(t);
            reap_agy_talker_later();
        }
        Err(e) => eprintln!("[voice] {e}"),
    }
}

/// Streaming agy talking turn on the warm process, invoking `on_delta` per text chunk. A warm process that
/// died while idle is replaced and the turn retried once, as long as nothing was spoken yet.
pub async fn talk_agy_stream<F>(
    model: &str,
    system_prompt: &str,
    user_prompt: &str,
    port: u16,
    token: &str,
    mut on_delta: F,
) -> Result<CliReply, String>
where
    F: FnMut(&str),
{
    let lock = AGY_TALKER.get_or_init(|| tokio::sync::Mutex::new(None));
    let mut guard = lock.lock().await;
    let mut last_err = String::new();
    for _ in 0..2 {
        let reused = guard.as_mut().is_some_and(|t| t.usable(model, system_prompt));
        if !reused {
            *guard = None;
            *guard = Some(AgyTalker::spawn(model, system_prompt, port, token).await?);
        }
        let talker = guard.as_mut().expect("talker was just ensured");
        let mut emitted = false;
        let mut forward = |d: &str| {
            emitted = true;
            on_delta(d);
        };
        let res = tokio::time::timeout(Duration::from_secs(25), talker.turn(user_prompt, &mut forward))
            .await
            .unwrap_or_else(|_| Err("agy talking agent timed out".to_string()));
        match res {
            Ok(reply) => {
                let spent = talker.turns >= AGY_TALK_MAX_TURNS;
                if spent {
                    *guard = None;
                }
                drop(guard);
                if spent {
                    tokio::spawn(warm_agy_talker(model.to_string(), system_prompt.to_string(), port, token.to_string()));
                } else {
                    reap_agy_talker_later();
                }
                return Ok(reply);
            }
            Err(e) => {
                *guard = None;
                if !reused || emitted {
                    return Err(e);
                }
                last_err = e;
            }
        }
    }
    Err(last_err)
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowsVoice {
    pub id: String,
    pub name: String,
    pub lang: String,
    pub gender: String,
    pub engine: String,
}

/// Lists installed Windows OneCore (WinRT) voices, falling back to SAPI5 desktop voices.
pub async fn list_windows_voices() -> Vec<WindowsVoice> {
    let ps = "$ErrorActionPreference = 'Stop'; \
        $out = @(); \
        try { \
            [Windows.Media.SpeechSynthesis.SpeechSynthesizer, Windows.Media.SpeechSynthesis, ContentType=WindowsRuntime] | Out-Null; \
            foreach ($v in [Windows.Media.SpeechSynthesis.SpeechSynthesizer]::AllVoices) { \
                $out += [pscustomobject]@{ id=$v.DisplayName; name=\"$($v.DisplayName) ($($v.Language))\"; lang=$v.Language; gender=\"$($v.Gender)\"; engine='winrt' } \
            } \
        } catch {}; \
        if ($out.Count -eq 0) { \
            Add-Type -AssemblyName System.Speech; \
            $s = New-Object System.Speech.Synthesis.SpeechSynthesizer; \
            foreach ($v in $s.GetInstalledVoices()) { \
                $i = $v.VoiceInfo; \
                $out += [pscustomobject]@{ id=$i.Name; name=\"$($i.Name) ($($i.Culture.Name))\"; lang=$i.Culture.Name; gender=\"$($i.Gender)\"; engine='sapi' } \
            }; \
            $s.Dispose() \
        }; \
        ConvertTo-Json -InputObject @($out) -Compress";

    let run = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", ps])
        .creation_flags(crate::infra::os::NO_WINDOW)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();

    let Ok(Ok(out)) = tokio::time::timeout(Duration::from_secs(8), run).await else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let raw = String::from_utf8_lossy(&out.stdout);
    let Ok(val) = serde_json::from_str::<Value>(raw.trim()) else {
        return Vec::new();
    };
    let arr = match val {
        Value::Array(a) => a,
        obj @ Value::Object(_) => vec![obj],
        _ => return Vec::new(),
    };
    arr.into_iter()
        .filter_map(|v| {
            let id = v["id"].as_str()?.trim().to_string();
            let name = v["name"].as_str().unwrap_or(&id).trim().to_string();
            Some(WindowsVoice {
                id,
                name,
                lang: v["lang"].as_str().unwrap_or("").to_string(),
                gender: v["gender"].as_str().unwrap_or("").to_string(),
                engine: v["engine"].as_str().unwrap_or("winrt").to_string(),
            })
        })
        .collect()
}

static WIN_TTS_WORKER: std::sync::OnceLock<tokio::sync::Mutex<Option<WinTtsWorker>>> =
    std::sync::OnceLock::new();

struct WinTtsWorker {
    _child: tokio::process::Child,
    stdin: tokio::process::ChildStdin,
    stdout: tokio::io::BufReader<tokio::process::ChildStdout>,
}

impl WinTtsWorker {
    fn spawn() -> Result<Self, String> {
        let ps = "$ErrorActionPreference = 'Stop'; \
            $useWinRt = $false; \
            $winrtSynth = $null; \
            $allVoices = $null; \
            $asTask = $null; \
            $sapiSynth = $null; \
            try { \
                Add-Type -AssemblyName System.Runtime.WindowsRuntime; \
                [Windows.Media.SpeechSynthesis.SpeechSynthesizer, Windows.Media.SpeechSynthesis, ContentType=WindowsRuntime] | Out-Null; \
                $asTask = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' })[0]; \
                function AwaitOp($op, $t) { $asTask.MakeGenericMethod($t).Invoke($null, @($op)).GetAwaiter().GetResult() }; \
                $winrtSynth = New-Object Windows.Media.SpeechSynthesis.SpeechSynthesizer; \
                $allVoices = [Windows.Media.SpeechSynthesis.SpeechSynthesizer]::AllVoices; \
                $useWinRt = $true \
            } catch {}; \
            while ($null -ne ($line = [Console]::In.ReadLine())) { \
                if ([string]::IsNullOrWhiteSpace($line)) { continue }; \
                try { \
                    $req = $line | ConvertFrom-Json; \
                    $wanted = [string]$req.voice; \
                    $lang = [string]$req.lang; \
                    $done = $false; \
                    if ($useWinRt) { \
                        try { \
                            $pick = $null; \
                            if ($wanted) { $pick = $allVoices | Where-Object { $_.DisplayName -eq $wanted -or $_.Id -eq $wanted -or $_.DisplayName -like \"*$wanted*\" } | Select-Object -First 1 }; \
                            if (-not $pick -and $lang -and $lang -ne 'auto') { $pick = $allVoices | Where-Object { $_.Language -like \"$lang*\" } | Select-Object -First 1 }; \
                            if ($pick) { $winrtSynth.Voice = $pick }; \
                            $winrtSynth.Options.SpeakingRate = [double]$req.winrtRate; \
                            $stream = AwaitOp ($winrtSynth.SynthesizeTextToStreamAsync([string]$req.text)) ([Windows.Media.SpeechSynthesis.SpeechSynthesisStream]); \
                            $reader = New-Object Windows.Storage.Streams.DataReader($stream.GetInputStreamAt(0)); \
                            $len = [uint32]$stream.Size; \
                            $null = AwaitOp ($reader.LoadAsync($len)) ([uint32]); \
                            $bytes = New-Object byte[] $len; \
                            $reader.ReadBytes($bytes); \
                            [System.IO.File]::WriteAllBytes([string]$req.out, $bytes); \
                            $reader.Dispose(); $stream.Dispose(); \
                            $done = $true \
                        } catch { $done = $false } \
                    }; \
                    if (-not $done) { \
                        if ($null -eq $sapiSynth) { \
                            Add-Type -AssemblyName System.Speech; \
                            $sapiSynth = New-Object System.Speech.Synthesis.SpeechSynthesizer \
                        }; \
                        if ($wanted) { try { $sapiSynth.SelectVoice($wanted) } catch {} }; \
                        $sapiSynth.Rate = [int]$req.sapiRate; \
                        $sapiSynth.SetOutputToWaveFile([string]$req.out); \
                        $sapiSynth.Speak([string]$req.text); \
                        $sapiSynth.SetOutputToNull() \
                    }; \
                    [Console]::Out.WriteLine('OK'); \
                    [Console]::Out.Flush() \
                } catch { \
                    $msg = $_.Exception.Message -replace '[\\r\\n]+', ' '; \
                    [Console]::Out.WriteLine(\"ERR:$msg\"); \
                    [Console]::Out.Flush() \
                } \
            }";

        let mut child = Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", ps])
            .creation_flags(crate::infra::os::NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("Windows TTS worker failed to spawn: {e}"))?;

        let stdin = child.stdin.take().ok_or("Windows TTS worker missing stdin")?;
        let stdout = child.stdout.take().ok_or("Windows TTS worker missing stdout")?;
        Ok(Self {
            _child: child,
            stdin,
            stdout: tokio::io::BufReader::new(stdout),
        })
    }

    async fn synthesize(&mut self, payload: &str) -> Result<(), String> {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
        self.stdin
            .write_all(payload.as_bytes())
            .await
            .map_err(|e| format!("Windows TTS write failed: {e}"))?;
        self.stdin
            .write_all(b"\n")
            .await
            .map_err(|e| format!("Windows TTS write newline failed: {e}"))?;
        self.stdin
            .flush()
            .await
            .map_err(|e| format!("Windows TTS flush failed: {e}"))?;

        let mut line = String::new();
        let n = tokio::time::timeout(Duration::from_secs(20), self.stdout.read_line(&mut line))
            .await
            .map_err(|_| "Windows TTS timed out".to_string())?
            .map_err(|e| format!("Windows TTS read failed: {e}"))?;
        if n == 0 {
            return Err("Windows TTS worker exited unexpectedly".into());
        }
        let resp = line.trim();
        if resp == "OK" {
            Ok(())
        } else if let Some(err) = resp.strip_prefix("ERR:") {
            Err(format!("Windows TTS error: {err}"))
        } else {
            Err(format!("Windows TTS unexpected response: {resp}"))
        }
    }
}

/// Synthesizes speech into a WAV byte buffer using a persistent Windows WinRT OneCore worker (falling back to SAPI5).
pub async fn synthesize_windows_tts(
    text: &str,
    rate: f32,
    voice: Option<&str>,
    lang: Option<&str>,
) -> Result<Vec<u8>, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("Nothing to speak".into());
    }
    let tmp = TempDirGuard::new("relie-tts")?;
    let wav_path = tmp.path().join("speech.wav");
    let winrt_rate = rate.clamp(0.5, 2.0);
    let sapi_rate = ((winrt_rate - 1.0) * 8.0).round().clamp(-10.0, 10.0) as i32;
    let voice_sel = voice.unwrap_or("").trim();
    let lang_sel = lang.unwrap_or("").trim();

    let payload = serde_json::json!({
        "text": trimmed,
        "winrtRate": winrt_rate,
        "sapiRate": sapi_rate,
        "voice": voice_sel,
        "lang": lang_sel,
        "out": wav_path.to_string_lossy(),
    })
    .to_string();

    let lock = WIN_TTS_WORKER.get_or_init(|| tokio::sync::Mutex::new(None));
    let mut guard = lock.lock().await;
    if guard.is_none() {
        *guard = Some(WinTtsWorker::spawn()?);
    }

    let res = guard.as_mut().unwrap().synthesize(&payload).await;
    if let Err(err) = res {
        // Drop the broken/timed-out worker so the next call respawns cleanly.
        *guard = None;
        return Err(err);
    }
    drop(guard);

    std::fs::read(&wav_path).map_err(|e| format!("read TTS wav: {e}"))
}

/// Synthesizes natural neural speech (MP3) via OpenAI `/v1/audio/speech`.
pub async fn synthesize_openai_tts(text: &str, api_key: &str, voice: Option<&str>, rate: f32) -> Result<Vec<u8>, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("Nothing to speak".into());
    }
    let chosen = voice
        .map(str::trim)
        .filter(|v| matches!(*v, "alloy" | "ash" | "ballad" | "coral" | "echo" | "fable" | "nova" | "onyx" | "sage" | "shimmer"))
        .unwrap_or("nova");
    let body = json!({
        "model": "gpt-4o-mini-tts",
        "input": trimmed,
        "voice": chosen,
        "speed": rate.clamp(0.5, 2.0),
        "response_format": "mp3",
    });
    let res = http()
        .post(OPENAI_TTS_URL)
        .bearer_auth(api_key)
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("OpenAI TTS request failed: {}", e.without_url()))?;
    let status = res.status();
    if !status.is_success() {
        let raw = res.text().await.unwrap_or_default();
        return Err(extract_http_error("OpenAI TTS", status, &raw));
    }
    res.bytes()
        .await
        .map(|b| b.to_vec())
        .map_err(|e| format!("OpenAI TTS read failed: {}", e.without_url()))
}

/// Gemini prebuilt TTS voices (id, style, gender) shown in Settings.
pub const GEMINI_TTS_VOICES: &[(&str, &str, &str)] = &[
    ("Puck", "Upbeat", "Male"),
    ("Kore", "Firm", "Female"),
    ("Charon", "Informative", "Male"),
    ("Aoede", "Breezy", "Female"),
    ("Fenrir", "Excitable", "Male"),
    ("Leda", "Youthful", "Female"),
    ("Orus", "Firm", "Male"),
    ("Zephyr", "Bright", "Female"),
    ("Achird", "Friendly", "Male"),
    ("Sulafat", "Warm", "Female"),
    ("Umbriel", "Easy-going", "Male"),
    ("Callirrhoe", "Easy-going", "Female"),
    ("Iapetus", "Clear", "Male"),
    ("Despina", "Smooth", "Female"),
    ("Algieba", "Smooth", "Male"),
    ("Vindemiatrix", "Gentle", "Female"),
    ("Sadachbia", "Lively", "Male"),
    ("Laomedeia", "Upbeat", "Female"),
    ("Enceladus", "Breathy", "Male"),
    ("Achernar", "Soft", "Female"),
];

/// Same ~3s per sentence (measured 2026-11); flash keeps punctuation pauses better than lite.
const GEMINI_TTS_MODELS: &[&str] = &["gemini-3.8-flash-tts", "gemini-3.8-flash-lite-tts", "gemini-2.5-flash-preview-tts"];

/// Wraps raw 16-bit little-endian mono PCM in a WAV header.
pub(crate) fn wav_from_pcm16(pcm: &[u8], rate: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(44 + pcm.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + pcm.len() as u32).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
    out.extend_from_slice(pcm);
    out
}

/// Gemini answers either a full WAV or raw L16 PCM ("audio/L16;codec=pcm;rate=24000").
fn gemini_audio_to_wav(mime: &str, bytes: Vec<u8>) -> Vec<u8> {
    if bytes.starts_with(b"RIFF") {
        return bytes;
    }
    let rate = mime
        .split(';')
        .filter_map(|p| p.trim().strip_prefix("rate="))
        .find_map(|r| r.parse::<u32>().ok())
        .unwrap_or(24_000);
    wav_from_pcm16(&bytes, rate)
}

/// Natural neural speech (WAV) via Gemini TTS `generateContent`, using the saved Gemini key.
/// Tries `GEMINI_TTS_MODELS` in order on 404/429/5xx/timeout.
pub async fn synthesize_gemini_tts(text: &str, api_key: &str, voice: Option<&str>, rate: f32) -> Result<Vec<u8>, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("Nothing to speak".into());
    }
    let chosen = voice
        .map(str::trim)
        .and_then(|v| GEMINI_TTS_VOICES.iter().find(|(id, _, _)| id.eq_ignore_ascii_case(v)))
        .map(|(id, _, _)| *id)
        .unwrap_or("Puck");
    // Plain text only: style directions ("Say warmly: ...") get read aloud by the lite model and make
    // requests 5-8x slower (measured 2026-11). Gemini has no speed knob, so `rate` is unused.
    let _ = rate;
    let body = json!({
        "contents": [{ "parts": [{ "text": trimmed }] }],
        "generationConfig": {
            "responseModalities": ["AUDIO"],
            "speechConfig": { "voiceConfig": { "prebuiltVoiceConfig": { "voiceName": chosen } } }
        }
    });
    let mut errors = Vec::new();
    for (i, m) in GEMINI_TTS_MODELS.iter().enumerate() {
        if let Some(wait) = gemini_tts_wait(m) {
            errors.push(format!("{m}: out of quota for {}", human_wait(wait)));
            continue;
        }
        let last = i + 1 == GEMINI_TTS_MODELS.len();
        let timeout = Duration::from_secs(if last { 20 } else { 10 });
        let url = format!("https://generativelanguage.googleapis.com/v1beta/models/{m}:generateContent");
        let res = match gemini_post(&url, api_key, &body, "TTS", timeout).await {
            Ok(r) => r,
            Err(e) => {
                errors.push(format!("{m}: {e}"));
                continue;
            }
        };
        let status = res.status();
        let raw = res.text().await.map_err(|e| format!("Gemini TTS read failed: {}", e.without_url()))?;
        if status.as_u16() == 429 {
            let (wait, reason) = gemini_quota_info(&raw);
            errors.push(format!("{m}: {reason} Retry in {}", human_wait(wait)));
            let mut blocked = GEMINI_TTS_BLOCKED.lock().unwrap();
            blocked.retain(|(name, _, _)| name != m);
            blocked.push((*m, Instant::now() + wait, reason));
            continue;
        }
        if !status.is_success() {
            let err = extract_http_error("Gemini TTS", status, &raw);
            if !matches!(status.as_u16(), 404 | 500 | 502 | 503 | 504) {
                return Err(err);
            }
            errors.push(format!("{m}: {err}"));
            continue;
        }
        let v: Value = serde_json::from_str(&raw).map_err(|_| "Gemini TTS returned non-JSON".to_string())?;
        let part = v["candidates"][0]["content"]["parts"]
            .as_array()
            .and_then(|ps| ps.iter().find(|p| p["inlineData"]["data"].is_string()))
            .ok_or_else(|| "Gemini TTS returned no audio".to_string())?;
        let mime = part["inlineData"]["mimeType"].as_str().unwrap_or("");
        let bytes = B64
            .decode(part["inlineData"]["data"].as_str().unwrap_or(""))
            .map_err(|e| format!("Gemini TTS audio decode: {e}"))?;
        return Ok(gemini_audio_to_wav(mime, bytes));
    }
    if let Some((wait, reason)) = gemini_tts_blocked() {
        return Err(format!("Gemini voice is out of quota for {}: {reason}", human_wait(wait)));
    }
    Err(format!("All Gemini TTS models failed. {}", errors.join(" | ")))
}

/// Gemini TTS models that answered 429, and when each may be tried again. The free tier allows 10 speech
/// requests per day per model (measured 2026-11); once they are spent every further request is a wasted
/// round trip before the fallback voice can start.
static GEMINI_TTS_BLOCKED: std::sync::Mutex<Vec<(&'static str, Instant, String)>> = std::sync::Mutex::new(Vec::new());

fn gemini_tts_wait(model: &str) -> Option<Duration> {
    let now = Instant::now();
    let mut blocked = GEMINI_TTS_BLOCKED.lock().unwrap();
    blocked.retain(|(_, until, _)| *until > now);
    blocked.iter().find(|(name, _, _)| *name == model).map(|(_, until, _)| *until - now)
}

/// Some((time until the first model is back, which quota ran out)) while every Gemini TTS model is out of quota.
pub fn gemini_tts_blocked() -> Option<(Duration, String)> {
    let now = Instant::now();
    let blocked = GEMINI_TTS_BLOCKED.lock().unwrap();
    let live = || blocked.iter().filter(|(_, until, _)| *until > now);
    if !GEMINI_TTS_MODELS.iter().all(|m| live().any(|(name, _, _)| name == m)) {
        return None;
    }
    live().min_by_key(|(_, until, _)| *until).map(|(_, until, reason)| (*until - now, reason.clone()))
}

/// (how long Google asks to wait, which quota ran out) from a Gemini 429 body. One minute when it says
/// nothing, which is how long a per-minute limit takes to clear.
fn gemini_quota_info(body: &str) -> (Duration, String) {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let details = v["error"]["details"].as_array().cloned().unwrap_or_default();
    let wait = details
        .iter()
        .find_map(|d| d["retryDelay"].as_str())
        .and_then(|s| s.trim_end_matches('s').parse::<f64>().ok())
        .map(|secs| Duration::from_secs_f64(secs.clamp(1.0, 86_400.0)))
        .unwrap_or(Duration::from_secs(60));
    let reason = details
        .iter()
        .find_map(|d| d["violations"][0]["description"].as_str())
        .or_else(|| v["error"]["message"].as_str().and_then(|m| m.lines().next()))
        .unwrap_or("Rate limit reached.")
        .chars()
        .take(160)
        .collect();
    (wait, reason)
}

fn human_wait(d: Duration) -> String {
    let secs = d.as_secs();
    match secs {
        3600.. => format!("{}h {}m", secs / 3600, secs % 3600 / 60),
        60..=3599 => format!("{}m", secs / 60),
        _ => format!("{}s", secs.max(1)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gemini_pcm_gets_wav_header() {
        let wav = gemini_audio_to_wav("audio/L16;codec=pcm;rate=24000", vec![0u8; 480]);
        assert!(wav.starts_with(b"RIFF"));
        assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), 24_000);
        assert_eq!(wav.len(), 44 + 480);
        let passthrough = gemini_audio_to_wav("audio/wav", b"RIFFxxxx".to_vec());
        assert_eq!(passthrough, b"RIFFxxxx");
    }

    #[test]
    fn gemini_429_gives_wait_and_reason() {
        // Shape of the real answer once the free tier's daily speech requests are spent.
        let body = r#"{"error":{"code":429,"message":"You exceeded your current quota.\n* Quota exceeded","status":"RESOURCE_EXHAUSTED","details":[
            {"@type":"type.googleapis.com/google.rpc.QuotaFailure","violations":[{"description":"Generate content requests per day limit exceeded on Free Tier.","quotaValue":"10"}]},
            {"@type":"type.googleapis.com/google.rpc.RetryInfo","retryDelay":"13232s"}]}}"#;
        let (wait, reason) = gemini_quota_info(body);
        assert_eq!(wait, Duration::from_secs(13232));
        assert_eq!(reason, "Generate content requests per day limit exceeded on Free Tier.");
        assert_eq!(human_wait(wait), "3h 40m");
        assert_eq!((human_wait(Duration::from_secs(95)), human_wait(Duration::from_millis(200))), ("1m".to_string(), "1s".to_string()));
        let (wait, reason) = gemini_quota_info("not json");
        assert_eq!((wait, reason.as_str()), (Duration::from_secs(60), "Rate limit reached."));
    }

    #[test]
    fn wav_header_and_clean_transcript() {
        let wav = encode_wav_16k_mono(&[0.0, 0.5, -0.5]);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(wav.len(), 44 + 6);
        assert_eq!(clean_transcript(" \"[SILENCE]\" "), "");
        assert_eq!(clean_transcript(" \"Hello Relie\" "), "Hello Relie");
        let parsed = parse_last_json("Fetching...\n{\"response\":\"hi\"}\n").unwrap();
        assert_eq!(parsed["response"], "hi");
    }

    #[test]
    fn gemini_parsing_and_dpapi_key_roundtrip() {
        let resp = json!({
            "candidates": [{ "content": { "parts": [{ "text": "Hola " }, { "text": "mundo" }] } }]
        });
        assert_eq!(extract_gemini_text(&resp), "Hola mundo");
        assert!(extract_http_error("Gemini", reqwest::StatusCode::BAD_REQUEST, "{\"error\":{\"message\":\"bad key\"}}").contains("bad key"));
        assert!(stt_prompt("in clip.wav", Some("es")).contains("Spanish"));

        let tmp = TempDirGuard::new("relie-key-test").unwrap();
        assert!(save_api_key(tmp.path(), "groq", "short").is_err());
        assert!(save_api_key(tmp.path(), "nope", "gsk_123456789012345").is_err());
        save_api_key(tmp.path(), "groq", "gsk_test_1234567890abcdef").unwrap();
        let (k, src) = resolve_api_key(tmp.path(), "groq").unwrap();
        assert_eq!(k, "gsk_test_1234567890abcdef");
        assert_eq!(src, "saved");
        assert_eq!(voice_keys_status(tmp.path())["groq"]["configured"], true);
        delete_api_key(tmp.path(), "groq").unwrap();
        assert_eq!(voice_keys_status(tmp.path())["groq"]["configured"], false);
    }
}
