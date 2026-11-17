//! Audio clean-up shared by the online speech-to-text paths (infra/voice). Relie no longer runs a local
//! Whisper model: these two helpers are all that is left of it.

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
