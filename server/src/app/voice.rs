//! Speech-to-text (direct Groq/Gemini/OpenAI APIs + AGY CLI, with local Whisper fallback) & TTS helper.
use super::{e500, e502, Error, Result};
use crate::domain::settings::Settings;
use crate::infra::{voice as infra_voice, whisper};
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
        _ => infra_voice::transcribe_agy(audio, &model, lang).await?,
    };
    Ok((reply, model))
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
    audio: Vec<f32>,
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

    match provider.as_str() {
        "browser" => Err(Error::Bad("Browser speech mode runs in the UI, not /api/transcribe".into())),
        "whisper" => {
            let text = tokio::task::spawn_blocking(move || whisper::transcribe(audio, lang))
                .await
                .map_err(e500)?
                .map_err(Error::Internal)?;
            Ok(json!({
                "text": text,
                "audioSecs": secs,
                "tookSecs": started.elapsed().as_secs_f32(),
                "provider": "whisper",
                "model": "ggml-large-v3-turbo"
            }))
        }
        p @ ("groq" | "gemini" | "openai" | "agy") => {
            let (reply, model) = run_online(s, &st, p, audio, lang.as_deref()).await.map_err(e502)?;
            Ok(reply_json(reply, secs, started, p, &model))
        }
        // "auto" (default): fastest configured direct online API (Groq → Gemini → OpenAI),
        // else local CUDA GPU Whisper (<1s, $0) if built with `gpu` and model is present, else AGY
        // (falling back to local Whisper on online error if model is present).
        _ => {
            let direct = ["groq", "gemini", "openai"]
                .into_iter()
                .find(|p| infra_voice::resolve_api_key(&s.ws, p).is_some());
            if direct.is_none() && cfg!(feature = "gpu") && whisper::model_path().is_file() {
                let w_audio = audio.clone();
                let w_lang = lang.clone();
                match tokio::task::spawn_blocking(move || whisper::transcribe(w_audio, w_lang)).await {
                    Ok(Ok(text)) => {
                        return Ok(json!({
                            "text": text,
                            "audioSecs": secs,
                            "tookSecs": started.elapsed().as_secs_f32(),
                            "provider": "whisper",
                            "model": "ggml-large-v3-turbo",
                        }));
                    }
                    Ok(Err(_)) | Err(_) => {}
                }
            }
            let chosen = direct.unwrap_or("agy");
            let whisper_audio = audio.clone();
            let whisper_lang = lang.clone();
            match run_online(s, &st, chosen, audio, lang.as_deref()).await {
                Ok((reply, model)) => Ok(reply_json(reply, secs, started, chosen, &model)),
                Err(online_err) => {
                    if whisper::model_path().is_file() {
                        let text = tokio::task::spawn_blocking(move || whisper::transcribe(whisper_audio, whisper_lang))
                            .await
                            .map_err(e500)?
                            .map_err(|w_err| e502(format!("{chosen} failed ({online_err}); Whisper fallback failed ({w_err})")))?;
                        Ok(json!({
                            "text": text,
                            "audioSecs": secs,
                            "tookSecs": started.elapsed().as_secs_f32(),
                            "provider": "whisper",
                            "model": "ggml-large-v3-turbo",
                            "fallbackFrom": chosen,
                            "fallbackReason": online_err,
                        }))
                    } else {
                        Err(e502(online_err))
                    }
                }
            }
        }
    }
}

/// Lists available server-side TTS voices for the given provider ("windows" or "openai").
pub async fn list_voices(provider: Option<String>) -> Result<Value> {
    match provider.as_deref().unwrap_or("windows") {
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

/// Synthesizes text to audio bytes (`audio/wav` for Windows OneCore/SAPI or `audio/mpeg` for OpenAI).
pub async fn speak_audio(
    s: &super::AppState,
    text: &str,
    rate: Option<f32>,
    voice: Option<String>,
    provider: Option<String>,
    lang: Option<String>,
) -> Result<(Vec<u8>, &'static str)> {
    let st = s.settings.read().unwrap().clone();
    let rate = rate.unwrap_or(st.tts_rate);
    let provider = provider.filter(|p| !p.trim().is_empty()).unwrap_or_else(|| st.tts_provider.clone());
    let voice = voice.filter(|v| !v.trim().is_empty()).or_else(|| {
        let v = st.tts_voice.trim();
        if v.is_empty() { None } else { Some(v.to_string()) }
    });
    let lang = lang.filter(|l| !l.trim().is_empty()).unwrap_or_else(|| st.voice_lang.clone());

    if provider == "openai" {
        let (key, _) = infra_voice::resolve_api_key(&s.ws, "openai").ok_or_else(|| {
            Error::Bad("OpenAI API key not configured. Add it in Settings → Direct API Keys.".into())
        })?;
        let mp3 = infra_voice::synthesize_openai_tts(text, &key, voice.as_deref(), rate)
            .await
            .map_err(e502)?;
        return Ok((mp3, "audio/mpeg"));
    }

    let wav = infra_voice::synthesize_windows_tts(text, rate, voice.as_deref(), Some(&lang))
        .await
        .map_err(Error::Internal)?;
    Ok((wav, "audio/wav"))
}
