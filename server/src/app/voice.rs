//! Speech-to-text (provider-agnostic: online AGY Flash/Hydrogen with local Whisper fallback) & TTS helper.
use super::{e500, e502, Error, Result};
use serde_json::{json, Value};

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
    let (chosen_lang, cfg_provider, stt_model) = {
        let st = s.settings.read().unwrap();
        (st.voice_lang.clone(), st.stt_provider.clone(), st.effective_stt_model().to_string())
    };
    let lang = lang
        .filter(|l| l != "auto" && !l.is_empty())
        .or(Some(chosen_lang))
        .filter(|l| l != "auto" && !l.is_empty());
    let provider = provider.filter(|p| !p.trim().is_empty()).unwrap_or(cfg_provider);
    let started = std::time::Instant::now();

    match provider.as_str() {
        "browser" => Err(Error::Bad("Browser speech mode runs in the UI, not /api/transcribe".into())),
        "whisper" => {
            let text = tokio::task::spawn_blocking(move || crate::infra::whisper::transcribe(audio, lang))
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
        "agy" => {
            let reply = crate::infra::voice::transcribe_agy(audio, &stt_model, lang.as_deref())
                .await
                .map_err(e502)?;
            Ok(json!({
                "text": reply.text,
                "audioSecs": secs,
                "tookSecs": started.elapsed().as_secs_f32(),
                "provider": "agy",
                "model": stt_model,
                "inputTokens": reply.input_tokens,
                "outputTokens": reply.output_tokens,
            }))
        }
        // "auto" (default): online AGY first, fallback to local Whisper only when the model file exists.
        _ => {
            let whisper_audio = audio.clone();
            let whisper_lang = lang.clone();
            match crate::infra::voice::transcribe_agy(audio, &stt_model, lang.as_deref()).await {
                Ok(reply) => Ok(json!({
                    "text": reply.text,
                    "audioSecs": secs,
                    "tookSecs": started.elapsed().as_secs_f32(),
                    "provider": "agy",
                    "model": stt_model,
                    "inputTokens": reply.input_tokens,
                    "outputTokens": reply.output_tokens,
                })),
                Err(agy_err) => {
                    if crate::infra::whisper::model_path().is_file() {
                        let text = tokio::task::spawn_blocking(move || crate::infra::whisper::transcribe(whisper_audio, whisper_lang))
                            .await
                            .map_err(e500)?
                            .map_err(|w_err| e502(format!("AGY failed ({agy_err}); Whisper fallback failed ({w_err})")))?;
                        Ok(json!({
                            "text": text,
                            "audioSecs": secs,
                            "tookSecs": started.elapsed().as_secs_f32(),
                            "provider": "whisper",
                            "model": "ggml-large-v3-turbo",
                            "fallbackFrom": "agy",
                            "fallbackReason": agy_err,
                        }))
                    } else {
                        Err(e502(agy_err))
                    }
                }
            }
        }
    }
}

/// Synthesizes text to WAV bytes using Windows SAPI (used when TTS provider is "windows" or browser fallback).
pub async fn speak_wav(s: &super::AppState, text: &str, rate: Option<f32>) -> Result<Vec<u8>> {
    let rate = rate.unwrap_or_else(|| s.settings.read().unwrap().tts_rate);
    crate::infra::voice::synthesize_windows_sapi(text, rate).await.map_err(Error::Internal)
}
