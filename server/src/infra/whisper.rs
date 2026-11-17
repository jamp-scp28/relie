//! Speech-to-text, offline: Whisper on this PC's GPU (built with `--features gpu`) or CPU. The model loads on the first recording and stays in memory.
use std::sync::Mutex;
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperState};

/// One Whisper state reused for every recording (creating one allocates ~230 MB); the lock also makes
/// recordings take turns on the GPU.
pub static ENGINE: Mutex<Option<WhisperState>> = Mutex::new(None);

/// RELIE_WHISPER_MODEL (when that file exists), else relie/models/ggml-large-v3-turbo-q5_0.bin.
pub fn model_path() -> std::path::PathBuf {
    let fallback = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../models/ggml-large-v3-turbo-q5_0.bin");
    if let Ok(p) = std::env::var("RELIE_WHISPER_MODEL") {
        let pb = std::path::PathBuf::from(p);
        if pb.is_file() || !fallback.is_file() {
            return pb;
        }
    }
    fallback
}

pub fn load() -> Result<WhisperState, String> {
    let path = model_path();
    let p = path.to_str().ok_or("bad model path")?;
    if !path.is_file() {
        return Err(format!("Whisper model not found at {p} (set RELIE_WHISPER_MODEL)"));
    }
    let mut params = WhisperContextParameters::default();
    params.use_gpu(cfg!(feature = "gpu")).flash_attn(cfg!(feature = "gpu"));
    let ctx = WhisperContext::new_with_params(p, params).map_err(|e| format!("loading Whisper: {e:?}"))?;
    ctx.create_state().map_err(|e| format!("Whisper state: {e:?}"))
}

/// Quiet laptop mics: scale so the loudest sample reaches 0.75. Returns false for silence (Whisper would
/// hallucinate "music" on it).
pub fn normalize(samples: &mut [f32]) -> bool {
    let peak = samples.iter().fold(0.0f32, |p, s| p.max(s.abs()));
    if peak < 0.003 {
        return false;
    }
    let gain = (0.75 / peak).clamp(1.0, 250.0);
    samples.iter_mut().for_each(|s| *s = (*s * gain).clamp(-1.0, 1.0));
    true
}

/// Whisper's stock outputs for noise: "[Música]", "(music)", "♪".
pub fn strip_noise_tags(text: &str) -> String {
    let mut t = text.to_string();
    for tag in ["[Música]", "[música]", "[Musica]", "[musica]", "[Music]", "[music]", "(Música)", "(música)", "(music)", "♪"] {
        t = t.replace(tag, "");
    }
    let t = t.trim();
    if t.chars().count() < 2 { String::new() } else { t.to_string() }
}

/// 16 kHz mono samples → text ("" for silence). Blocking: call from spawn_blocking.
pub fn transcribe(mut audio: Vec<f32>, language: Option<String>) -> Result<String, String> {
    if audio.len() < 4000 || !normalize(&mut audio) {
        return Ok(String::new()); // under 0.25 s, or silence
    }
    let mut guard = ENGINE.lock().unwrap();
    if guard.is_none() {
        *guard = Some(load()?);
    }
    let state = guard.as_mut().unwrap();

    let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
    params.set_n_threads(8);
    params.set_no_context(true);
    params.set_print_special(false);
    params.set_print_progress(false);
    params.set_print_realtime(false);
    params.set_print_timestamps(false);
    params.set_suppress_blank(true);
    params.set_suppress_nst(true);
    params.set_no_speech_thold(0.6);
    // A short prompt in the spoken language helps punctuation; "auto" gets none so it isn't nudged.
    match language.as_deref() {
        Some("es") => params.set_initial_prompt("Tarea para Relie, en español."),
        Some("en") => params.set_initial_prompt("A task for Relie, in English."),
        _ => {}
    }
    params.set_language(Some(language.as_deref().unwrap_or("auto")));
    state.full(params, &audio).map_err(|e| format!("Whisper: {e:?}"))?;
    let text: String = state.as_iter().filter_map(|s| s.to_str_lossy().ok().map(|t| t.to_string())).collect();
    Ok(strip_noise_tags(&text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_skipped_noise_tags_stripped() {
        assert!(!normalize(&mut vec![0.001; 8000]));
        let mut quiet = vec![0.01, -0.005];
        assert!(normalize(&mut quiet) && (quiet[0] - 0.75).abs() < 1e-4);
        assert_eq!(strip_noise_tags(" [Música] "), "");
        assert_eq!(strip_noise_tags("Sube la guía ♪"), "Sube la guía");
    }
}
