//! Speech-to-text, offline: the recording goes to Whisper on this PC's GPU; nothing leaves the PC.
use super::{e500, Error, Result};
use serde_json::{json, Value};

/// Raw 16 kHz mono 16-bit little-endian PCM (up to 5 minutes) → {text, audioSecs, tookSecs}.
/// `lang` None or "auto" uses the language chosen in Settings.
pub async fn transcribe(s: &super::AppState, pcm: &[u8], lang: Option<String>) -> Result<Value> {
    if !pcm.len().is_multiple_of(2) || pcm.len() > 16_000 * 2 * 300 {
        return Err(Error::Bad("Expected up to 5 minutes of 16 kHz 16-bit audio".into()));
    }
    let audio: Vec<f32> = pcm.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b) as f32 / 32768.0).collect();
    let secs = audio.len() as f32 / 16000.0;
    let chosen = s.settings.read().unwrap().voice_lang.clone();
    let lang = lang.filter(|l| l != "auto" && !l.is_empty()).or(Some(chosen)).filter(|l| l != "auto");
    let started = std::time::Instant::now();
    let text = tokio::task::spawn_blocking(move || crate::infra::whisper::transcribe(audio, lang)).await.map_err(e500)?.map_err(Error::Internal)?;
    Ok(json!({ "text": text, "audioSecs": secs, "tookSecs": started.elapsed().as_secs_f32() }))
}
