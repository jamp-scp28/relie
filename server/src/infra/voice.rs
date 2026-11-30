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
pub const GCLOUD_TTS_URL: &str = "https://texttospeech.googleapis.com/v1/text:synthesize";
pub const OPENAI_CHAT_URL: &str = "https://api.openai.com/v1/chat/completions";
pub const GROQ_CHAT_URL: &str = "https://api.groq.com/openai/v1/chat/completions";
pub const ANTHROPIC_MESSAGES_URL: &str = "https://api.anthropic.com/v1/messages";

pub(crate) fn http() -> &'static reqwest::Client {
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
    if !matches!(provider, "gemini" | "groq" | "openai" | "anthropic" | "gcloud") {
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
        "gcloud" => &["GOOGLE_CLOUD_API_KEY", "GOOGLE_TTS_API_KEY"],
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
    for p in ["groq", "gemini", "openai", "anthropic", "gcloud"] {
        let info = match resolve_api_key(ws, p) {
            Some((_, src)) => json!({ "configured": true, "source": src }),
            None => json!({ "configured": false, "source": Value::Null }),
        };
        out.insert(p.to_string(), info);
    }
    Value::Object(out)
}

pub(crate) fn extract_gemini_text(v: &Value) -> String {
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
pub(crate) async fn gemini_post(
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

pub(crate) fn gemini_gen_cfg(model: &str, base: Value) -> Value {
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

pub(crate) fn extract_http_error(provider: &str, status: reqwest::StatusCode, body: &str) -> String {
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
    talk_gemini_with_max_tokens(api_key, model, system_prompt, user_prompt, 256).await
}

pub async fn talk_gemini_with_max_tokens(
    api_key: &str,
    model: &str,
    system_prompt: &str,
    user_prompt: &str,
    max_tokens: u32,
) -> Result<CliReply, String> {
    let started = Instant::now();
    let parsed = gemini_generate(api_key, model, "talking", |m| {
        json!({
            "systemInstruction": { "parts": [{ "text": system_prompt }] },
            "contents": [{ "role": "user", "parts": [{ "text": user_prompt }] }],
            "generationConfig": gemini_gen_cfg(m, json!({ "temperature": 0.3, "maxOutputTokens": max_tokens })),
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
    talk_openai_compat_with_max_tokens(endpoint, label, api_key, model, system_prompt, user_prompt, 256).await
}

pub async fn talk_openai_compat_with_max_tokens(
    endpoint: &str,
    label: &str,
    api_key: &str,
    model: &str,
    system_prompt: &str,
    user_prompt: &str,
    max_tokens: u32,
) -> Result<CliReply, String> {
    let started = Instant::now();
    let body = json!({
        "model": model,
        "temperature": 0.3,
        "max_tokens": max_tokens,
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

fn anthropic_request(
    api_key: &str,
    model: &str,
    system_prompt: &str,
    user_prompt: &str,
    max_tokens: u32,
    stream: bool,
) -> reqwest::RequestBuilder {
    let body = json!({
        "model": model,
        "max_tokens": max_tokens,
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
    talk_anthropic_with_max_tokens(api_key, model, system_prompt, user_prompt, 256).await
}

pub async fn talk_anthropic_with_max_tokens(
    api_key: &str,
    model: &str,
    system_prompt: &str,
    user_prompt: &str,
    max_tokens: u32,
) -> Result<CliReply, String> {
    let started = Instant::now();
    let res = anthropic_request(api_key, model, system_prompt, user_prompt, max_tokens, false)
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

/// Older builds registered `relie-backend?audience=talk` in agy's *global* MCP registry
/// (`~/.gemini/config/mcp_config.json`) for one-shot narration. Every agy coding session then loaded it
/// next to the per-session `relie-backend` passed over ACP: 36 eager tools (Talk tools leaked to coding
/// agents, the 13 Agent tools twice). Narration needs no tools, and the warm voice talker passes its MCP
/// per session, so nothing needs the global entry: remove a stale one left by an older build (startup, once).
pub async fn remove_stale_agy_relie_mcp() {
    let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) else {
        return;
    };
    let path = std::path::Path::new(&home).join(".gemini").join("config").join("mcp_config.json");
    let Some(cfg) = std::fs::read_to_string(path).ok().and_then(|c| serde_json::from_str::<Value>(&c).ok()) else {
        return;
    };
    let entry = &cfg["mcpServers"]["relie-backend"];
    let url = entry["url"].as_str().or_else(|| entry["serverUrl"].as_str()).unwrap_or_default();
    if !url.contains("/api/mcp/relie") {
        return; // not ours (or absent): leave the user's registry alone
    }
    match Command::new(cli::agy_bin())
        .args(["mcp", "remove", "relie-backend"])
        .envs(cli::NO_SELF_UPDATE)
        .creation_flags(crate::infra::os::NO_WINDOW)
        .stdin(Stdio::null())
        .output()
        .await
    {
        Ok(o) if o.status.success() => println!("[relie] removed stale global agy MCP entry relie-backend"),
        Ok(o) => eprintln!("[relie] agy mcp remove relie-backend failed: {}", String::from_utf8_lossy(&o.stderr).trim()),
        Err(e) => eprintln!("[relie] agy mcp remove relie-backend failed: {e}"),
    }
}

fn claude_relie_mcp_config(port: u16, token: &str) -> serde_json::Value {
    serde_json::json!({
        "mcpServers": {
            "relie-backend": {
                "type": "http",
                "url": format!("http://127.0.0.1:{port}/api/mcp/relie?audience=talk"),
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
            // No relie-backend here: this path only narrates (no tools), and agy can only take MCPs from its
            // global registry, which every agy coding session would inherit (see `remove_stale_agy_relie_mcp`).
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

/// The warm ACP session is rolled over via `session/new` after this many turns or accumulated chars.
const ACP_TALK_MAX_TURNS: u32 = 10;
const ACP_TALK_MAX_CHARS: usize = 25_000;
/// The warm ACP process is stopped after this long without a voice turn.
const ACP_TALK_IDLE: Duration = Duration::from_secs(600);
/// Per-turn timeout for the voice talking agent.
const ACP_TALK_TURN_TIMEOUT: Duration = Duration::from_secs(25);

static ACP_TALKER: OnceLock<tokio::sync::Mutex<Option<AcpTalker>>> = OnceLock::new();

/// A warm persistent ACP process (`agy acp` or `claude-agent-acp`) for the voice talking agent.
/// Keeps `initialize` + `authenticate` + `session/new` warm across turns and compacts via `session/new`
/// rollover when the session grows long.
struct AcpTalker {
    client: crate::infra::acp::AcpClient,
    engine: String,
    model: String,
    system_prompt: String,
    acp_sid: String,
    turns: u32,
    chars: usize,
    last_snapshot: String,
    last_used: Instant,
    port: u16,
    token: String,
    tmp: TempDirGuard,
}

impl AcpTalker {
    fn build_session_params(
        engine: &str,
        system_prompt: &str,
        cwd: &std::path::Path,
        port: u16,
        token: &str,
    ) -> serde_json::Value {
        let url = format!("http://127.0.0.1:{port}/api/mcp/relie?audience=talk");
        if engine == "claude" {
            let mut claude_mcp = serde_json::Map::new();
            claude_mcp.insert(
                "relie-backend".into(),
                json!({
                    "type": "http",
                    "url": url,
                    "headers": { crate::api::http::TOKEN_HEADER: token }
                }),
            );
            crate::infra::acp::claude_talk_session_params(cwd, &claude_mcp, system_prompt)
        } else {
            json!({
                "cwd": cwd.display().to_string(),
                "mcpServers": [{
                    "type": "http",
                    "name": "relie-backend",
                    "url": url,
                    "headers": [{ "name": crate::api::http::TOKEN_HEADER, "value": token }]
                }],
                "additionalDirectories": [],
            })
        }
    }

    async fn spawn(
        engine: &str,
        model: &str,
        system_prompt: &str,
        port: u16,
        token: &str,
    ) -> Result<Self, String> {
        let tmp = TempDirGuard::new("relie-talk")?;
        let (bin, args) = cli::acp_command(engine, &[], Some("bypassPermissions"))
            .ok_or_else(|| format!("Unsupported talking engine: {engine}"))?;
        let mut client = crate::infra::acp::AcpClient::connect(
            &bin,
            &args,
            tmp.path(),
            port,
            token,
            "[]",
            ACP_TALK_IDLE,
        )
        .await?;
        let new_params = Self::build_session_params(engine, system_prompt, tmp.path(), port, token);
        let acp_sid = client
            .new_session(engine, new_params, Some(model), "bypassPermissions", ACP_TALK_IDLE)
            .await?;
        Ok(Self {
            client,
            engine: engine.to_string(),
            model: model.to_string(),
            system_prompt: system_prompt.to_string(),
            acp_sid,
            turns: 0,
            chars: 0,
            last_snapshot: String::new(),
            last_used: Instant::now(),
            port,
            token: token.to_string(),
            tmp,
        })
    }

    fn usable(&mut self, engine: &str, model: &str, system_prompt: &str, port: u16) -> bool {
        self.engine == engine
            && self.model == model
            && self.system_prompt == system_prompt
            && self.port == port
            && self.last_used.elapsed() < ACP_TALK_IDLE
            && self.client.is_alive()
    }

    fn needs_compaction(&self) -> bool {
        self.turns >= ACP_TALK_MAX_TURNS || self.chars >= ACP_TALK_MAX_CHARS
    }

    async fn rollover(&mut self) -> Result<(), String> {
        let new_params = Self::build_session_params(
            &self.engine,
            &self.system_prompt,
            self.tmp.path(),
            self.port,
            &self.token,
        );
        self.acp_sid = self
            .client
            .new_session(
                &self.engine,
                new_params,
                Some(&self.model),
                "bypassPermissions",
                ACP_TALK_IDLE,
            )
            .await?;
        self.turns = 0;
        self.chars = 0;
        self.last_snapshot.clear();
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn turn<F: FnMut(&str) + Send>(
        &mut self,
        snapshot: &str,
        narrated_ctx: Option<&str>,
        user_text: &str,
        compaction_seed: &str,
        on_delta: &mut F,
        actions: &mut Vec<String>,
    ) -> Result<CliReply, String> {
        if self.needs_compaction() {
            self.rollover().await?;
        }
        let started = Instant::now();
        let state_block = if self.turns > 0 && snapshot == self.last_snapshot {
            "Current Relie state: (unchanged)".to_string()
        } else {
            format!("Current Relie state:\n{snapshot}")
        };
        let mut body = state_block;
        if let Some(ctx) = narrated_ctx {
            body.push_str("\n\nJust narrated:\n");
            body.push_str(ctx);
        }
        body.push_str("\n\nUser said:\n");
        body.push_str(user_text);

        let prompt = if self.turns == 0 {
            let mut prefix = String::new();
            // agy has no systemPrompt option on session/new: prepend instructions on turn 0.
            if self.engine != "claude" {
                prefix.push_str(&self.system_prompt);
                prefix.push_str("\n\n");
            }
            if !compaction_seed.is_empty() {
                prefix.push_str(compaction_seed);
                prefix.push_str("\n\n");
            }
            format!("{prefix}{body}")
        } else {
            body
        };

        let res = self
            .client
            .prompt_stream(
                &self.acp_sid,
                &prompt,
                ACP_TALK_TURN_TIMEOUT,
                |d| on_delta(d),
                |t| actions.push(t.strip_prefix("→ ").unwrap_or(t).to_string()),
            )
            .await?;

        self.turns += 1;
        self.chars += prompt.len() + res.text.len();
        self.last_snapshot = snapshot.to_string();
        self.last_used = Instant::now();

        Ok(CliReply {
            text: res.text,
            cost_usd: res.cost_usd,
            input_tokens: res.input_tokens,
            output_tokens: res.output_tokens,
            cache_read_tokens: res.cache_read_tokens,
            duration_ms: started.elapsed().as_millis() as u64,
        })
    }
}

/// Stops the warm ACP process once it has sat unused for `ACP_TALK_IDLE`.
fn reap_acp_talker_later() {
    tokio::spawn(async {
        tokio::time::sleep(ACP_TALK_IDLE + Duration::from_secs(1)).await;
        let Some(lock) = ACP_TALKER.get() else { return };
        if let Ok(mut guard) = lock.try_lock() {
            if guard.as_ref().is_some_and(|t| t.last_used.elapsed() >= ACP_TALK_IDLE) {
                *guard = None;
            }
        }
    });
}

/// Starts (or compacts) the warm ACP talking process ahead of the next voice turn.
pub async fn warm_acp_talker(
    engine: String,
    model: String,
    system_prompt: String,
    port: u16,
    token: String,
) {
    let lock = ACP_TALKER.get_or_init(|| tokio::sync::Mutex::new(None));
    let Ok(mut guard) = lock.try_lock() else { return };
    if let Some(t) = guard.as_mut() {
        if t.usable(&engine, &model, &system_prompt, port) {
            if t.needs_compaction() {
                let _ = t.rollover().await;
            }
            return;
        }
    }
    *guard = None;
    match AcpTalker::spawn(&engine, &model, &system_prompt, port, &token).await {
        Ok(t) => {
            *guard = Some(t);
            reap_acp_talker_later();
        }
        Err(e) => eprintln!("[voice] {e}"),
    }
}

/// Streaming ACP talking turn on the persistent `AcpTalker` for `agy` or `claude`.
/// A warm process that died while idle is replaced and the turn retried once, as long as nothing was spoken yet.
#[allow(clippy::too_many_arguments)]
pub async fn talk_acp_stream<F>(
    engine: &str,
    model: &str,
    system_prompt: &str,
    snapshot: &str,
    narrated_ctx: Option<&str>,
    user_text: &str,
    compaction_seed: &str,
    port: u16,
    token: &str,
    mut on_delta: F,
    actions: &mut Vec<String>,
) -> Result<CliReply, String>
where
    F: FnMut(&str) + Send,
{
    let lock = ACP_TALKER.get_or_init(|| tokio::sync::Mutex::new(None));
    let mut guard = lock.lock().await;
    let mut last_err = String::new();
    for _ in 0..2 {
        let reused = guard
            .as_mut()
            .is_some_and(|t| t.usable(engine, model, system_prompt, port));
        if !reused {
            *guard = None;
            *guard = Some(AcpTalker::spawn(engine, model, system_prompt, port, token).await?);
        }
        let talker = guard.as_mut().expect("talker was just ensured");
        let mut emitted = false;
        let mut forward = |d: &str| {
            emitted = true;
            on_delta(d);
        };
        let mut turn_actions = Vec::new();
        let res = talker
            .turn(
                snapshot,
                narrated_ctx,
                user_text,
                compaction_seed,
                &mut forward,
                &mut turn_actions,
            )
            .await;
        match res {
            Ok(reply) => {
                actions.extend(turn_actions);
                drop(guard);
                reap_acp_talker_later();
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

/// Lists installed Windows OneCore (WinRT) voices natively via `Windows.Media.SpeechSynthesis`
/// (no PowerShell child process or reflection).
pub async fn list_windows_voices() -> Vec<WindowsVoice> {
    #[cfg(windows)]
    {
        let task = tokio::task::spawn_blocking(list_windows_voices_winrt);
        match tokio::time::timeout(Duration::from_secs(8), task).await {
            Ok(Ok(voices)) => voices,
            _ => Vec::new(),
        }
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

#[cfg(windows)]
fn list_windows_voices_winrt() -> Vec<WindowsVoice> {
    use windows::Media::SpeechSynthesis::{SpeechSynthesizer, VoiceGender};

    let Ok(all) = SpeechSynthesizer::AllVoices() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for v in all {
        let Ok(display) = v.DisplayName() else { continue };
        let display = display.to_string_lossy();
        let id = display.trim().to_string();
        if id.is_empty() {
            continue;
        }
        let lang = v.Language().map(|s| s.to_string_lossy()).unwrap_or_default();
        let gender = match v.Gender() {
            Ok(VoiceGender::Male) => "Male",
            Ok(VoiceGender::Female) => "Female",
            _ => "",
        };
        let name = if lang.is_empty() {
            id.clone()
        } else {
            format!("{id} ({lang})")
        };
        out.push(WindowsVoice {
            id,
            name,
            lang,
            gender: gender.to_string(),
            engine: "winrt".to_string(),
        });
    }
    out
}

#[cfg(windows)]
fn synthesize_windows_tts_winrt(
    text: &str,
    winrt_rate: f64,
    voice_sel: &str,
    lang_sel: &str,
) -> Result<Vec<u8>, String> {
    use windows::core::HSTRING;
    use windows::Media::SpeechSynthesis::SpeechSynthesizer;
    use windows::Storage::Streams::DataReader;

    let synth = SpeechSynthesizer::new()
        .map_err(|e| format!("Windows SpeechSynthesizer init failed: {e}"))?;

    if let Ok(all) = SpeechSynthesizer::AllVoices() {
        let wanted_lc = voice_sel.to_ascii_lowercase();
        let lang_lc = lang_sel.to_ascii_lowercase();
        let mut chosen = None;
        if !wanted_lc.is_empty() {
            for v in &all {
                let disp = v.DisplayName().map(|s| s.to_string_lossy()).unwrap_or_default();
                let id = v.Id().map(|s| s.to_string_lossy()).unwrap_or_default();
                if disp == voice_sel || id == voice_sel || disp.to_ascii_lowercase().contains(&wanted_lc) {
                    chosen = Some(v);
                    break;
                }
            }
        }
        if chosen.is_none() && !lang_lc.is_empty() && lang_lc != "auto" {
            for v in &all {
                let lang = v.Language().map(|s| s.to_string_lossy()).unwrap_or_default();
                if lang.to_ascii_lowercase().starts_with(&lang_lc) {
                    chosen = Some(v);
                    break;
                }
            }
        }
        if let Some(v) = chosen {
            let _ = synth.SetVoice(&v);
        }
    }

    if let Ok(opts) = synth.Options() {
        let _ = opts.SetSpeakingRate(winrt_rate);
    }

    let op = synth
        .SynthesizeTextToStreamAsync(&HSTRING::from(text))
        .map_err(|e| format!("Windows TTS start failed: {e}"))?;
    let stream = op
        .join()
        .map_err(|e| format!("Windows TTS synthesis failed: {e}"))?;

    let size = stream
        .Size()
        .map_err(|e| format!("Windows TTS stream size failed: {e}"))?;
    let len = u32::try_from(size)
        .map_err(|_| format!("Windows TTS output too large ({size} bytes)"))?;
    if len == 0 {
        return Err("Windows TTS produced empty audio".into());
    }

    let input = stream
        .GetInputStreamAt(0)
        .map_err(|e| format!("Windows TTS input stream failed: {e}"))?;
    let reader = DataReader::CreateDataReader(&input)
        .map_err(|e| format!("Windows TTS reader init failed: {e}"))?;
    let loaded = reader
        .LoadAsync(len)
        .map_err(|e| format!("Windows TTS load start failed: {e}"))?
        .join()
        .map_err(|e| format!("Windows TTS load failed: {e}"))?;
    let mut bytes = vec![0u8; loaded as usize];
    reader
        .ReadBytes(&mut bytes)
        .map_err(|e| format!("Windows TTS read failed: {e}"))?;
    let _ = reader.Close();
    let _ = stream.Close();
    let _ = synth.Close();
    Ok(bytes)
}

/// Synthesizes speech into a WAV byte buffer natively via Windows WinRT `SpeechSynthesizer`
/// (in-memory, no PowerShell child process and no temp files).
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
    #[cfg(windows)]
    {
        let text_owned = trimmed.to_string();
        let winrt_rate = rate.clamp(0.5, 2.0) as f64;
        let voice_sel = voice.unwrap_or("").trim().to_string();
        let lang_sel = lang.unwrap_or("").trim().to_string();

        let task = tokio::task::spawn_blocking(move || {
            synthesize_windows_tts_winrt(&text_owned, winrt_rate, &voice_sel, &lang_sel)
        });
        tokio::time::timeout(Duration::from_secs(20), task)
            .await
            .map_err(|_| "Windows TTS timed out".to_string())?
            .map_err(|e| format!("Windows TTS task failed: {e}"))?
    }
    #[cfg(not(windows))]
    {
        let _ = (rate, voice, lang);
        Err("Windows TTS is only available on Windows".into())
    }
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

/// Google Cloud Text-to-Speech voices (id, label, gender) shown in Settings. The id carries its language
/// ("es-US-Neural2-A" -> "es-US"); any other valid Cloud voice name typed in still works.
pub const GCLOUD_TTS_VOICES: &[(&str, &str, &str)] = &[
    ("en-US-Chirp3-HD-Aoede", "English (US) · Aoede · Chirp 3 HD", "Female"),
    ("en-US-Chirp3-HD-Charon", "English (US) · Charon · Chirp 3 HD", "Male"),
    ("en-US-Neural2-F", "English (US) · Neural2 F", "Female"),
    ("en-US-Neural2-D", "English (US) · Neural2 D", "Male"),
    ("en-GB-Neural2-A", "English (UK) · Neural2 A", "Female"),
    ("es-US-Chirp3-HD-Aoede", "Español (US) · Aoede · Chirp 3 HD", "Female"),
    ("es-US-Chirp3-HD-Charon", "Español (US) · Charon · Chirp 3 HD", "Male"),
    ("es-US-Neural2-A", "Español (US) · Neural2 A", "Female"),
    ("es-US-Neural2-B", "Español (US) · Neural2 B", "Male"),
    ("es-ES-Neural2-A", "Español (España) · Neural2 A", "Female"),
];

/// "es-US-Neural2-A" -> Some("es-US"); None when the name doesn't start with a locale.
fn gcloud_voice_locale(name: &str) -> Option<String> {
    let mut parts = name.split('-');
    let (lang, region) = (parts.next()?, parts.next()?);
    let ok = (2..=3).contains(&lang.len())
        && lang.chars().all(|c| c.is_ascii_lowercase())
        && (2..=3).contains(&region.len())
        && region.chars().all(|c| c.is_ascii_alphanumeric());
    ok.then(|| format!("{lang}-{region}"))
}

/// Picks (languageCode, voice name) for Cloud TTS: the chosen voice when it names a locale, else a
/// Neural2 default for the spoken language (`lang` "es…" -> Spanish, anything else -> English).
fn gcloud_pick_voice(voice: Option<&str>, lang: Option<&str>) -> (String, String) {
    if let Some(v) = voice.map(str::trim).filter(|v| !v.is_empty()) {
        if let Some(loc) = gcloud_voice_locale(v) {
            return (loc, v.to_string());
        }
    }
    if lang.is_some_and(|l| l.trim().to_ascii_lowercase().starts_with("es")) {
        ("es-US".into(), "es-US-Neural2-A".into())
    } else {
        ("en-US".into(), "en-US-Neural2-F".into())
    }
}

/// Speech (MP3) via Google Cloud Text-to-Speech `text:synthesize`, authenticated with a Google Cloud API key
/// (the project must have the Cloud Text-to-Speech API enabled). Unlike Gemini TTS it supports speaking rate
/// and has a large free monthly quota, which makes it a good cloud voice for testing.
pub async fn synthesize_gcloud_tts(
    text: &str,
    api_key: &str,
    voice: Option<&str>,
    rate: f32,
    lang: Option<&str>,
) -> Result<Vec<u8>, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("Nothing to speak".into());
    }
    let (language_code, name) = gcloud_pick_voice(voice, lang);
    let body = json!({
        "input": { "text": trimmed },
        "voice": { "languageCode": language_code, "name": name },
        "audioConfig": { "audioEncoding": "MP3", "speakingRate": rate.clamp(0.5, 2.0) },
    });
    let res = http()
        .post(GCLOUD_TTS_URL)
        .header("x-goog-api-key", api_key)
        .timeout(Duration::from_secs(25))
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("Google Cloud TTS request failed: {}", describe_reqwest(e)))?;
    let status = res.status();
    let raw = res.text().await.map_err(|e| format!("Google Cloud TTS read failed: {}", e.without_url()))?;
    if !status.is_success() {
        let mut err = extract_http_error("Google Cloud TTS", status, &raw);
        if status == reqwest::StatusCode::FORBIDDEN && raw.contains("SERVICE_DISABLED") {
            err.push_str(" (enable the Cloud Text-to-Speech API for this key's Google Cloud project)");
        }
        return Err(err);
    }
    let v: Value = serde_json::from_str(&raw).map_err(|_| "Google Cloud TTS returned non-JSON".to_string())?;
    let b64 = v["audioContent"].as_str().ok_or_else(|| "Google Cloud TTS returned no audio".to_string())?;
    B64.decode(b64).map_err(|e| format!("Google Cloud TTS audio decode: {e}"))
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
            let mut blocked = GEMINI_TTS_BLOCKED.lock();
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
static GEMINI_TTS_BLOCKED: parking_lot::Mutex<Vec<(&'static str, Instant, String)>> = parking_lot::Mutex::new(Vec::new());

fn gemini_tts_wait(model: &str) -> Option<Duration> {
    let now = Instant::now();
    let mut blocked = GEMINI_TTS_BLOCKED.lock();
    blocked.retain(|(_, until, _)| *until > now);
    blocked.iter().find(|(name, _, _)| *name == model).map(|(_, until, _)| *until - now)
}

/// Some((time until the first model is back, which quota ran out)) while every Gemini TTS model is out of quota.
pub fn gemini_tts_blocked() -> Option<(Duration, String)> {
    let now = Instant::now();
    let blocked = GEMINI_TTS_BLOCKED.lock();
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
    fn gcloud_voice_picks_locale_and_language_default() {
        assert_eq!(gcloud_pick_voice(Some("es-US-Neural2-B"), Some("en")), ("es-US".into(), "es-US-Neural2-B".into()));
        assert_eq!(gcloud_pick_voice(Some("en-GB-Chirp3-HD-Aoede"), None).0, "en-GB");
        assert_eq!(gcloud_pick_voice(None, Some("es")), ("es-US".into(), "es-US-Neural2-A".into()));
        assert_eq!(gcloud_pick_voice(Some("Puck"), Some("auto")), ("en-US".into(), "en-US-Neural2-F".into()));
        assert!(GCLOUD_TTS_VOICES.iter().all(|(id, _, _)| gcloud_voice_locale(id).is_some()));
    }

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

    #[cfg(windows)]
    #[tokio::test]
    async fn winrt_tts_lists_voices_and_synthesizes_wav() {
        let voices = list_windows_voices().await;
        // On headless CI runners with no installed speech voices this may be empty;
        // when at least one voice is installed, verify native in-memory WAV synthesis.
        if !voices.is_empty() {
            assert!(voices.iter().all(|v| v.engine == "winrt" && !v.id.is_empty()));
            let wav = synthesize_windows_tts("Hello from Relie", 1.0, None, Some("en"))
                .await
                .expect("native WinRT TTS synthesis should succeed");
            assert!(wav.len() > 44, "expected WAV bytes, got {} bytes", wav.len());
            assert_eq!(&wav[0..4], b"RIFF");
        }
    }
}
