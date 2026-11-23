//! Speech-to-text (local Parakeet on the GPU, direct Groq/Gemini/OpenAI APIs, AGY CLI) & TTS helper.
use super::{e502, Error, Result};
use crate::domain::settings::Settings;
use crate::infra::{kokoro as infra_kokoro, parakeet as infra_parakeet, voice as infra_voice, whisper};
use serde_json::{json, Value};

fn reply_json(
    reply: infra_voice::CliReply,
    audio_secs: f32,
    started: std::time::Instant,
    provider: &str,
    model: &str,
) -> Value {
    let mut v = json!({
        "text": reply.text,
        "audioSecs": audio_secs,
        "tookSecs": started.elapsed().as_secs_f32(),
        "provider": provider,
        "model": model,
        "inputTokens": reply.input_tokens,
        "outputTokens": reply.output_tokens,
    });
    if let Some(c) = reply.cost_usd {
        v["costUsd"] = json!(c);
    }
    v
}

async fn run_online(
    s: &super::AppState,
    st: &Settings,
    provider: &str,
    audio: Vec<f32>,
    lang: Option<&str>,
) -> std::result::Result<(infra_voice::CliReply, String), String> {
    let model = st.effective_stt_model_for(provider).to_string();
    let reply = match provider {
        "groq" => {
            let (key, _) = infra_voice::resolve_api_key(&s.ws, "groq")
                .ok_or_else(|| "Groq API key not configured. Add it in Settings → Voice API Keys or set GROQ_API_KEY.".to_string())?;
            infra_voice::transcribe_whisper_api(infra_voice::GROQ_STT_URL, "Groq", audio, &key, &model, lang).await?
        }
        "gemini" => {
            let (key, _) = infra_voice::resolve_api_key(&s.ws, "gemini")
                .ok_or_else(|| "Gemini API key not configured. Add it in Settings → Voice API Keys or set GEMINI_API_KEY.".to_string())?;
            infra_voice::transcribe_gemini(audio, &key, &model, lang).await?
        }
        "openai" => {
            let (key, _) = infra_voice::resolve_api_key(&s.ws, "openai")
                .ok_or_else(|| "OpenAI API key not configured. Add it in Settings → Voice API Keys or set OPENAI_API_KEY.".to_string())?;
            infra_voice::transcribe_whisper_api(infra_voice::OPENAI_STT_URL, "OpenAI", audio, &key, &model, lang).await?
        }
        "parakeet" => {
            let started = std::time::Instant::now();
            let mut audio = audio;
            let text = if audio.len() < 4000 || !whisper::normalize(&mut audio) {
                String::new() // too short or silent
            } else {
                whisper::strip_noise_tags(&infra_parakeet::transcribe(&s.ws, audio, Some(&st.stt_variant)).await?)
            };
            infra_voice::CliReply {
                text,
                cost_usd: Some(0.0),
                duration_ms: started.elapsed().as_millis() as u64,
                ..Default::default()
            }
        }
        _ => infra_voice::transcribe_agy(audio, &model, lang).await?,
    };
    Ok((reply, model))
}

/// STT providers to try, in order: the chosen one first; "auto" = local Parakeet (when downloaded) → Groq →
/// Gemini → OpenAI → AGY. A failing local model falls back to the first configured API so dictation never dies.
fn stt_chain(s: &super::AppState, provider: &str) -> Vec<&'static str> {
    let apis = ["groq", "gemini", "openai"]
        .into_iter()
        .filter(|p| infra_voice::resolve_api_key(&s.ws, p).is_some());
    match provider {
        "parakeet" => std::iter::once("parakeet").chain(apis.take(1)).collect(),
        "groq" => vec!["groq"],
        "gemini" => vec!["gemini"],
        "openai" => vec!["openai"],
        "agy" => vec!["agy"],
        _ => {
            let local = infra_parakeet::is_installed(&s.ws).then_some("parakeet");
            let mut chain: Vec<&'static str> = local.into_iter().chain(apis).collect();
            if chain.len() < 2 {
                chain.push("agy");
            }
            chain
        }
    }
}

/// Raw 16 kHz mono 16-bit little-endian PCM (up to 5 minutes) → {text, audioSecs, tookSecs, provider, model}.
/// `lang` None or "auto" uses the language chosen in Settings.
pub async fn transcribe(s: &super::AppState, pcm: &[u8], lang: Option<String>, provider: Option<String>) -> Result<Value> {
    if !pcm.len().is_multiple_of(2) || pcm.len() > 16_000 * 2 * 300 {
        return Err(Error::Bad("Expected up to 5 minutes of 16 kHz 16-bit audio".into()));
    }
    let audio: Vec<f32> = pcm.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b) as f32 / 32768.0).collect();
    transcribe_samples(s, audio, lang, provider).await
}

/// 16 kHz mono f32 samples → {text, audioSecs, tookSecs, provider, model, fallback?, usage?}.
pub async fn transcribe_samples(
    s: &super::AppState,
    mut audio: Vec<f32>,
    lang: Option<String>,
    provider: Option<String>,
) -> Result<Value> {
    let secs = audio.len() as f32 / 16000.0;
    let st = s.settings.read().unwrap().clone();
    let lang = lang
        .filter(|l| l != "auto" && !l.is_empty())
        .or_else(|| Some(st.voice_lang.clone()))
        .filter(|l| l != "auto" && !l.is_empty());
    let provider = provider.filter(|p| !p.trim().is_empty()).unwrap_or_else(|| st.stt_provider.clone());
    let started = std::time::Instant::now();

    if provider == "browser" {
        return Err(Error::Bad("Browser speech mode runs in the UI, not /api/transcribe".into()));
    }
    let chain = stt_chain(s, &provider);
    let mut failures: Vec<String> = Vec::new();
    for (i, p) in chain.iter().enumerate() {
        // Each attempt gets its own copy except the last, which takes the buffer.
        let clip = if i + 1 == chain.len() { std::mem::take(&mut audio) } else { audio.clone() };
        match run_online(s, &st, p, clip, lang.as_deref()).await {
            Ok((reply, model)) => {
                let mut v = reply_json(reply, secs, started, p, &model);
                if !failures.is_empty() {
                    v["fallback"] = json!(failures.join("; "));
                }
                return Ok(v);
            }
            Err(e) => {
                eprintln!("[relie] STT {p} failed: {e}");
                failures.push(format!("{p}: {e}"));
            }
        }
    }
    Err(e502(failures.join("; ")))
}

/// Lists available server-side TTS voices for the given provider ("kokoro", "gemini", "gcloud", "openai", "windows").
pub async fn list_voices(provider: Option<String>) -> Result<Value> {
    match provider.as_deref().unwrap_or("windows") {
        "kokoro" => {
            let voices = infra_kokoro::KOKORO_VOICES
                .iter()
                .map(|(id, name, lang, gender)| {
                    json!({ "id": id, "name": name, "lang": lang, "gender": gender, "engine": "kokoro" })
                })
                .collect::<Vec<_>>();
            Ok(json!({ "provider": "kokoro", "voices": voices }))
        }
        "gemini" => {
            let voices = infra_voice::GEMINI_TTS_VOICES
                .iter()
                .map(|(id, style, gender)| {
                    json!({ "id": id, "name": format!("{id} ({})", style.to_lowercase()), "lang": "multi", "gender": gender, "engine": "gemini" })
                })
                .collect::<Vec<_>>();
            Ok(json!({ "provider": "gemini", "voices": voices }))
        }
        "gcloud" => {
            let voices = infra_voice::GCLOUD_TTS_VOICES
                .iter()
                .map(|(id, name, gender)| {
                    let lang = id.split('-').next().unwrap_or("multi");
                    json!({ "id": id, "name": name, "lang": lang, "gender": gender, "engine": "gcloud" })
                })
                .collect::<Vec<_>>();
            Ok(json!({ "provider": "gcloud", "voices": voices }))
        }
        "openai" => {
            let voices = [
                ("nova", "Nova (warm, natural)", "Female"),
                ("alloy", "Alloy (balanced)", "Neutral"),
                ("ash", "Ash (clear, conversational)", "Male"),
                ("ballad", "Ballad (expressive)", "Male"),
                ("coral", "Coral (bright, friendly)", "Female"),
                ("echo", "Echo (smooth, calm)", "Male"),
                ("fable", "Fable (storyteller)", "Neutral"),
                ("onyx", "Onyx (deep, crisp)", "Male"),
                ("sage", "Sage (calm, steady)", "Female"),
                ("shimmer", "Shimmer (soft, light)", "Female"),
            ]
            .into_iter()
            .map(|(id, name, gender)| json!({ "id": id, "name": name, "lang": "multi", "gender": gender, "engine": "openai" }))
            .collect::<Vec<_>>();
            Ok(json!({ "provider": "openai", "voices": voices }))
        }
        _ => {
            let voices = infra_voice::list_windows_voices().await;
            Ok(json!({ "provider": "windows", "voices": voices }))
        }
    }
}

async fn try_provider(
    s: &super::AppState,
    p: &str,
    text: &str,
    rate: f32,
    voice: Option<&str>,
    lang: &str,
    allow_voice_hint: bool,
) -> std::result::Result<(Vec<u8>, &'static str), String> {
    let v = if allow_voice_hint { voice } else { None };
    match p {
        "kokoro" => {
            let variant = s.settings.read().unwrap().tts_variant.clone();
            let wav = infra_kokoro::synthesize_kokoro_tts(&s.ws, text, v, rate, Some(lang), Some(&variant)).await?;
            Ok((wav, "audio/wav"))
        }
        "gemini" => {
            let (key, _) = infra_voice::resolve_api_key(&s.ws, "gemini")
                .ok_or_else(|| "Gemini API key not configured".to_string())?;
            let wav = infra_voice::synthesize_gemini_tts(text, &key, v, rate).await?;
            Ok((wav, "audio/wav"))
        }
        "gcloud" => {
            // A Gemini key is a Google Cloud API key too: it works here once its project enables Cloud TTS.
            let (key, _) = infra_voice::resolve_api_key(&s.ws, "gcloud")
                .or_else(|| infra_voice::resolve_api_key(&s.ws, "gemini"))
                .ok_or_else(|| "Google Cloud API key not configured (Settings → Direct API Keys → Google Cloud)".to_string())?;
            let mp3 = infra_voice::synthesize_gcloud_tts(text, &key, v, rate, Some(lang)).await?;
            Ok((mp3, "audio/mpeg"))
        }
        "openai" => {
            let (key, _) = infra_voice::resolve_api_key(&s.ws, "openai")
                .ok_or_else(|| "OpenAI API key not configured".to_string())?;
            let mp3 = infra_voice::synthesize_openai_tts(text, &key, v, rate).await?;
            Ok((mp3, "audio/mpeg"))
        }
        _ => {
            let wav = infra_voice::synthesize_windows_tts(text, rate, v, Some(lang)).await?;
            Ok((wav, "audio/wav"))
        }
    }
}

/// Synthesizes text to audio bytes using ONLY the single configured TTS provider (no fallback).
/// Returns `(bytes, mime, None, used_provider)`.
pub async fn speak_audio(
    s: &super::AppState,
    text: &str,
    rate: Option<f32>,
    voice: Option<String>,
    provider: Option<String>,
    lang: Option<String>,
) -> Result<(Vec<u8>, &'static str, Option<String>, String)> {
    let st = s.settings.read().unwrap().clone();
    let rate = rate.unwrap_or(st.tts_rate);
    let voice = voice.filter(|v| !v.trim().is_empty()).or_else(|| {
        let v = st.tts_voice.trim();
        if v.is_empty() { None } else { Some(v.to_string()) }
    });
    let lang = lang.filter(|l| !l.trim().is_empty()).unwrap_or_else(|| st.voice_lang.clone());

    let chosen = match provider.filter(|p| !p.trim().is_empty()) {
        Some(p) if p != "auto" => {
            if p == "browser" { "windows".to_string() } else { p }
        }
        _ => st
            .effective_tts_chain()
            .into_iter()
            .next()
            .unwrap_or_else(|| "off".to_string()),
    };
    if chosen == "off" {
        return Err(Error::Bad("TTS is turned off in Settings".into()));
    }

    match try_provider(s, &chosen, text, rate, voice.as_deref(), &lang, true).await {
        Ok((bytes, mime)) => Ok((bytes, mime, None, chosen)),
        Err(why) => Err(e502(format!("{chosen}: {why}"))),
    }
}

pub fn kokoro_status(s: &super::AppState) -> Value {
    let variant = s.settings.read().unwrap().tts_variant.clone();
    infra_kokoro::status(&s.ws, Some(&variant))
}

pub async fn kokoro_install(s: &super::AppState, variant: Option<String>) -> Result<Value> {
    let v = variant.unwrap_or_else(|| s.settings.read().unwrap().tts_variant.clone());
    infra_kokoro::install(&s.ws, Some(&v)).await.map_err(e502)
}

/// Loads Parakeet at startup when it will be used (downloaded and STT is "parakeet" or "auto").
pub fn warm_local_stt(s: &super::AppState) {
    let (provider, variant) = {
        let st = s.settings.read().unwrap();
        (st.stt_provider.clone(), st.stt_variant.clone())
    };
    if matches!(provider.as_str(), "parakeet" | "auto") {
        infra_parakeet::warm(&s.ws, Some(&variant));
    }
}

/// Loads Kokoro onto the GPU at startup when it will speak (primary or fallback TTS), so the first spoken
/// reply doesn't pay the model load + DirectML warm-up.
pub fn warm_local_tts(s: &super::AppState) {
    let (uses_kokoro, variant) = {
        let st = s.settings.read().unwrap();
        let uses = st.tts_provider == "kokoro" || (st.tts_provider != "off" && st.tts_providers.iter().any(|p| p == "kokoro"));
        (uses, st.tts_variant.clone())
    };
    if uses_kokoro {
        infra_kokoro::warm(&s.ws, Some(&variant));
    }
}

/// How long a GPU-resident voice model may sit unused before it's unloaded.
const GPU_MODEL_IDLE: std::time::Duration = std::time::Duration::from_secs(10 * 60);

/// Warms whichever local voice models the settings use (both are no-ops when already loaded, and refresh
/// their idle clock). Called when a voice interaction starts (push-to-talk, mic duck, a spoken reply on its
/// way) so a model the idle unloader freed is back on the GPU before it's needed.
pub fn warm_local_models(s: &super::AppState) {
    warm_local_stt(s);
    warm_local_tts(s);
}

/// Every 30 s, unloads Kokoro / Parakeet sessions that live on a GPU and went unused for
/// [`GPU_MODEL_IDLE`]. A loaded DirectML session holds gigabytes of VRAM and keeps a laptop's discrete GPU
/// out of its powered-off state, which is what kept fans spinning while Relie sat idle.
pub fn start_gpu_model_unloader() {
    tokio::spawn(async {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(30));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            let _ = tokio::task::spawn_blocking(|| {
                if infra_kokoro::unload_if_idle(GPU_MODEL_IDLE) {
                    eprintln!("[relie] Kokoro unloaded from the GPU after {} min idle", GPU_MODEL_IDLE.as_secs() / 60);
                }
                if infra_parakeet::unload_if_idle(GPU_MODEL_IDLE) {
                    eprintln!("[relie] Parakeet unloaded from the GPU after {} min idle", GPU_MODEL_IDLE.as_secs() / 60);
                }
            })
            .await;
        }
    });
}

pub fn parakeet_status(s: &super::AppState) -> Value {
    let variant = s.settings.read().unwrap().stt_variant.clone();
    infra_parakeet::status(&s.ws, Some(&variant))
}

pub async fn parakeet_install(s: &super::AppState, variant: Option<String>) -> Result<Value> {
    let v = variant.unwrap_or_else(|| s.settings.read().unwrap().stt_variant.clone());
    infra_parakeet::install(&s.ws, Some(&v)).await.map_err(e502)
}
