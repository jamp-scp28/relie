//! Local speech-to-text with NVIDIA Parakeet TDT 0.6B v3 (25 European languages, auto-detected, with
//! punctuation) on the dedicated GPU via ONNX Runtime + DirectML, sharing Kokoro's `onnxruntime.dll`.
//! Weights (`istupakov/parakeet-tdt-0.6b-v3-onnx`, ~2.5 GB) live under `workspace/models/parakeet/` and are
//! downloaded on demand. Pipeline: NeMo 128-bin log-mel features (computed here) → FastConformer encoder →
//! greedy TDT decoding with the decoder/joint network.
use super::kokoro::{self, DownloadProgress, GpuAdapter, ModelVariant};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{atomic::{AtomicBool, Ordering}, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const MODEL_ID: &str = "parakeet-tdt-0.6b-v3";
const HF_BASE: &str = "https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/main";
const HF_FP16_BASE: &str = "https://huggingface.co/visuall/parakeet-tdt-0.6b-v3-onnx-fp16/resolve/main";
const ENCODER_FILE: &str = "encoder-model.onnx";
const ENCODER_DATA_FILE: &str = "encoder-model.onnx.data";
const ENCODER_FP16_FILE: &str = "encoder-model.fp16.onnx";
const DECODER_FILE: &str = "decoder_joint-model.onnx";
const ENCODER_INT8_FILE: &str = "encoder-model.int8.onnx";
const DECODER_INT8_FILE: &str = "decoder_joint-model.int8.onnx";
const VOCAB_FILE: &str = "vocab.txt";

const SAMPLE_RATE: usize = 16_000;
const N_FFT: usize = 512;
const WIN_LENGTH: usize = 400;
const HOP: usize = 160;
const N_MELS: usize = 128;
const N_BINS: usize = N_FFT / 2 + 1;
const PREEMPH: f32 = 0.97;
const LOG_GUARD: f32 = 5.960_464_5e-8; // 2^-24
const PRED_HIDDEN: usize = 640;
const PRED_LAYERS: usize = 2;
const MAX_TOKENS_PER_STEP: usize = 10;
/// The encoder always sees exactly this many seconds (shorter clips are zero-padded, `length` masks the rest).
/// DirectML only builds its fast fused kernels for the first input shape a session sees; any other length takes
/// a ~2-4x slower path. One fixed window keeps every call fast (~0.1 s on an RTX 4050). Longer recordings are
/// split into pieces of at most this length at quiet points.
const WINDOW_SECS: usize = 20;
const WINDOW_FRAMES: usize = WINDOW_SECS * SAMPLE_RATE / HOP + 1;

pub fn model_dir(ws: &Path) -> PathBuf {
    ws.join("models").join("parakeet")
}

/// The ONNX Runtime DLL is shared with Kokoro (one runtime per process).
fn runtime_dll(ws: &Path) -> PathBuf {
    kokoro::model_dir(ws).join(kokoro::ORT_DLL_FILE)
}

static DOWNLOADING: AtomicBool = AtomicBool::new(false);
static LAST_ERROR: OnceLock<Mutex<Option<String>>> = OnceLock::new();
static PROGRESS: OnceLock<Mutex<Option<DownloadProgress>>> = OnceLock::new();
static ENGINE: OnceLock<Mutex<Option<Engine>>> = OnceLock::new();

fn set_last_error(err: Option<String>) {
    *LAST_ERROR.get_or_init(|| Mutex::new(None)).lock().unwrap() = err;
}

fn set_progress(p: Option<DownloadProgress>) {
    *PROGRESS.get_or_init(|| Mutex::new(None)).lock().unwrap() = p;
}

fn engine_lock() -> &'static Mutex<Option<Engine>> {
    ENGINE.get_or_init(|| Mutex::new(None))
}

struct Engine {
    encoder: ort::session::Session,
    decoder: ort::session::Session,
    vocab: Vec<String>,
    blank: usize,
    mel: Vec<f32>,
    window: Vec<f32>,
    fft: Fft,
    ep_name: &'static str,
    device: String,
    variant: ModelVariant,
    /// Last load, warm or transcription; [`unload_if_idle`] frees a GPU engine that sat unused.
    last_used: Instant,
}

pub fn is_variant_installed(ws: &Path, variant: ModelVariant) -> bool {
    let dir = model_dir(ws);
    let files_ok = match variant {
        ModelVariant::Fp32 => [ENCODER_FILE, ENCODER_DATA_FILE, DECODER_FILE, VOCAB_FILE]
            .iter()
            .all(|f| dir.join(f).is_file()),
        ModelVariant::Fp16 => [ENCODER_FP16_FILE, DECODER_FILE, VOCAB_FILE]
            .iter()
            .all(|f| dir.join(f).is_file()),
        ModelVariant::Int8 => [ENCODER_INT8_FILE, DECODER_INT8_FILE, VOCAB_FILE]
            .iter()
            .all(|f| dir.join(f).is_file()),
    };
    files_ok && runtime_dll(ws).is_file()
}

pub fn is_installed(ws: &Path) -> bool {
    is_variant_installed(ws, ModelVariant::Fp32)
        || is_variant_installed(ws, ModelVariant::Fp16)
        || is_variant_installed(ws, ModelVariant::Int8)
}

pub fn resolve_variant(ws: &Path, preferred: Option<&str>) -> ModelVariant {
    if let Some(v) = ModelVariant::from_str_opt(preferred) {
        return v;
    }
    let fp32 = is_variant_installed(ws, ModelVariant::Fp32);
    let fp16 = is_variant_installed(ws, ModelVariant::Fp16);
    let int8 = is_variant_installed(ws, ModelVariant::Int8);
    match (fp32, fp16, int8) {
        (true, false, false) => ModelVariant::Fp32,
        (false, true, false) => ModelVariant::Fp16,
        (false, false, true) => ModelVariant::Int8,
        _ => kokoro::recommended_variant(),
    }
}

pub fn status(ws: &Path, preferred: Option<&str>) -> Value {
    let dir = model_dir(ws);
    let gpu = kokoro::find_dedicated_gpu();
    let fp32_ok = is_variant_installed(ws, ModelVariant::Fp32);
    let fp16_ok = is_variant_installed(ws, ModelVariant::Fp16);
    let int8_ok = is_variant_installed(ws, ModelVariant::Int8);
    let active_variant = resolve_variant(ws, preferred);
    let (loaded, ep, loaded_variant) = match engine_lock().try_lock() {
        Ok(g) => (
            g.is_some(),
            g.as_ref().map(|e| e.ep_name),
            g.as_ref().map(|e| e.variant.as_str()),
        ),
        Err(_) => (true, None, None),
    };
    let encoder_ok = match active_variant {
        ModelVariant::Fp32 => dir.join(ENCODER_FILE).is_file() && dir.join(ENCODER_DATA_FILE).is_file(),
        ModelVariant::Fp16 => dir.join(ENCODER_FP16_FILE).is_file(),
        ModelVariant::Int8 => dir.join(ENCODER_INT8_FILE).is_file(),
    };
    let decoder_ok = match active_variant {
        ModelVariant::Fp32 | ModelVariant::Fp16 => dir.join(DECODER_FILE).is_file(),
        ModelVariant::Int8 => dir.join(DECODER_INT8_FILE).is_file(),
    };
    json!({
        "model": MODEL_ID,
        "installed": is_variant_installed(ws, active_variant),
        "loaded": loaded,
        "executionProvider": ep,
        "activeVariant": active_variant.as_str(),
        "loadedVariant": loaded_variant,
        "recommendedVariant": kokoro::recommended_variant().as_str(),
        "variants": {
            "fp32": { "installed": fp32_ok },
            "fp16": { "installed": fp16_ok },
            "int8": { "installed": int8_ok },
        },
        "downloading": DOWNLOADING.load(Ordering::Relaxed),
        "progress": PROGRESS.get_or_init(|| Mutex::new(None)).lock().unwrap().clone(),
        "gpuName": gpu.as_ref().map(|g| g.name.as_str()),
        "gpuIndex": gpu.as_ref().map(|g| g.index),
        "gpuVramMb": gpu.as_ref().map(|g| g.vram_mb),
        "modelDir": dir.to_string_lossy(),
        "files": {
            "encoder": encoder_ok,
            "decoder": decoder_ok,
            "vocab": dir.join(VOCAB_FILE).is_file(),
            "runtime": runtime_dll(ws).is_file(),
        },
        "error": LAST_ERROR.get_or_init(|| Mutex::new(None)).lock().unwrap().clone(),
    })
}

/// Downloads the runtime (if Kokoro hasn't yet) and the Parakeet weights (`fp32`, `fp16`, or `int8`), then loads them.
/// Partial downloads resume where they stopped.
pub async fn install(ws: &Path, preferred: Option<&str>) -> Result<Value, String> {
    if DOWNLOADING.swap(true, Ordering::SeqCst) {
        return Err("Parakeet download already in progress".into());
    }
    let variant = ModelVariant::from_str_opt(preferred).unwrap_or_else(kokoro::recommended_variant);
    set_last_error(None);
    let dir = model_dir(ws);
    let ort_dir = kokoro::model_dir(ws);
    let res = async {
        std::fs::create_dir_all(&dir).map_err(|e| format!("Create {}: {e}", dir.display()))?;
        std::fs::create_dir_all(&ort_dir).map_err(|e| format!("Create {}: {e}", ort_dir.display()))?;
        // No overall timeout, only connect/read stalls.
        let client = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(20))
            .read_timeout(std::time::Duration::from_secs(60))
            .build()
            .map_err(|e| e.to_string())?;
        kokoro::download_ort_directml(&client, &ort_dir, set_progress).await?;
        let files: Vec<(&str, &str, &str, u8, u8)> = match variant {
            ModelVariant::Int8 => vec![
                (HF_BASE, VOCAB_FILE, "Downloading Parakeet vocabulary…", 10, 1),
                (HF_BASE, DECODER_INT8_FILE, "Downloading Parakeet INT8 decoder (17 MB)…", 11, 5),
                (HF_BASE, ENCODER_INT8_FILE, "Downloading Parakeet INT8 encoder (622 MB)…", 16, 79),
            ],
            ModelVariant::Fp16 => vec![
                (HF_BASE, VOCAB_FILE, "Downloading Parakeet vocabulary…", 10, 1),
                (HF_BASE, DECODER_FILE, "Downloading Parakeet decoder…", 11, 5),
                (HF_FP16_BASE, ENCODER_FP16_FILE, "Downloading Parakeet FP16 encoder (~1.2 GB)…", 16, 79),
            ],
            ModelVariant::Fp32 => vec![
                (HF_BASE, VOCAB_FILE, "Downloading Parakeet vocabulary…", 10, 1),
                (HF_BASE, DECODER_FILE, "Downloading Parakeet decoder…", 11, 3),
                (HF_BASE, ENCODER_FILE, "Downloading Parakeet encoder graph…", 14, 2),
                (HF_BASE, ENCODER_DATA_FILE, "Downloading Parakeet encoder weights (2.4 GB)…", 16, 79),
            ],
        };
        for (base_url, file, stage, base, span) in files {
            let url = format!("{base_url}/{file}");
            kokoro::download_to_file(&client, &url, &dir.join(file), stage, base, span, set_progress).await?;
        }
        set_progress(Some(DownloadProgress {
            stage: match variant {
                ModelVariant::Int8 => "Loading Parakeet INT8 onto CPU…".into(),
                ModelVariant::Fp16 => "Loading Parakeet FP16 onto GPU…".into(),
                ModelVariant::Fp32 => "Loading Parakeet onto GPU…".into(),
            },
            bytes_done: 0,
            bytes_total: None,
            percent: 96,
        }));
        let ws_owned = ws.to_path_buf();
        tokio::task::spawn_blocking(move || ensure_engine_loaded(&ws_owned, variant))
            .await
            .map_err(|e| format!("Parakeet load task join: {e}"))??;
        Ok::<(), String>(())
    }
    .await;
    set_progress(None);
    DOWNLOADING.store(false, Ordering::SeqCst);
    if let Err(e) = res {
        set_last_error(Some(e.clone()));
        return Err(e);
    }
    Ok(status(ws, Some(variant.as_str())))
}

/// Drops the engine when its encoder runs on a GPU (DirectML) and nothing used it for `idle`, so the
/// discrete GPU can power down and the VRAM is freed (see [`kokoro::unload_if_idle`]). The next [`warm`] or
/// transcription reloads it; a CPU engine or one busy transcribing is left alone.
pub fn unload_if_idle(idle: Duration) -> bool {
    let Ok(mut guard) = engine_lock().try_lock() else { return false };
    let stale = guard.as_ref().is_some_and(|e| e.ep_name != "CPU" && e.last_used.elapsed() >= idle);
    if stale {
        *guard = None;
    }
    stale
}

/// Loads the model in the background (if downloaded) so the first dictation doesn't pay the ~5 s load.
pub fn warm(ws: &Path, preferred: Option<&str>) {
    let variant = resolve_variant(ws, preferred);
    if !is_variant_installed(ws, variant) {
        return;
    }
    let ws = ws.to_path_buf();
    tokio::task::spawn_blocking(move || {
        if let Err(e) = ensure_engine_loaded(&ws, variant) {
            set_last_error(Some(e));
        }
    });
}

fn session_on(
    env: &ort::environment::Environment,
    path: &Path,
    gpu: Option<&GpuAdapter>,
) -> Result<(ort::session::Session, &'static str, String), String> {
    let builder = || {
        ort::session::Session::builder(env)
            .map_err(|e| format!("ORT session builder: {e}"))?
            .with_memory_pattern(false)
            .map_err(|e| format!("ORT memory_pattern: {e}"))?
            .with_parallel_execution(false)
            .map_err(|e| format!("ORT parallel_execution: {e}"))
    };
    let name = path.file_name().unwrap_or_default().to_string_lossy().to_string();
    if let Some(g) = gpu {
        let gpu_try = builder()?
            .with_config_entry("session.use_device_allocator_for_initializers", "1")
            .map_err(|e| format!("ORT config_entry: {e}"))?
            .with_execution_providers([
                ort::ep::DirectML::default()
                    .with_device_id(g.index as i32)
                    .build()
                    .error_on_failure(),
                ort::ep::CPU::default().with_arena_allocator(false).build(),
            ])
            .map_err(|e| format!("DirectML ({}) failed: {e}", g.name))
            .and_then(|mut b| b.commit_from_file(path).map_err(|e| format!("Load {name} on {} (DirectML): {e}", g.name)));
        match gpu_try {
            Ok(s) => return Ok((s, "DirectML", g.name.clone())),
            Err(e) => eprintln!("[relie] Parakeet: {e}; falling back to CPU"),
        }
    }
    let threads = std::thread::available_parallelism().map(|n| n.get().clamp(2, 8)).unwrap_or(4);
    let s = ort::session::Session::builder(env)
        .map_err(|e| format!("ORT session builder: {e}"))?
        .with_intra_threads(threads)
        .map_err(|e| format!("ORT intra_threads: {e}"))?
        .with_execution_providers([ort::ep::CPU::default().with_arena_allocator(false).build()])
        .map_err(|e| format!("ORT CPU execution provider: {e}"))?
        .commit_from_file(path)
        .map_err(|e| format!("Load {name} (CPU): {e}"))?;
    Ok((s, "CPU", "CPU".into()))
}

fn load_vocab(path: &Path) -> Result<(Vec<String>, usize), String> {
    let raw = std::fs::read_to_string(path).map_err(|e| format!("Read {}: {e}", path.display()))?;
    let mut vocab: Vec<String> = Vec::new();
    for line in raw.lines().filter(|l| !l.is_empty()) {
        let (tok, id) = line.rsplit_once(' ').ok_or_else(|| format!("Bad vocab line: {line}"))?;
        let id: usize = id.trim().parse().map_err(|_| format!("Bad vocab id: {line}"))?;
        if vocab.len() <= id {
            vocab.resize(id + 1, String::new());
        }
        vocab[id] = tok.replace('\u{2581}', " ");
    }
    let blank = vocab.iter().position(|t| t == "<blk>").ok_or("vocab.txt has no <blk> token")?;
    Ok((vocab, blank))
}

fn ensure_engine_loaded(ws: &Path, variant: ModelVariant) -> Result<(), String> {
    {
        let mut guard = engine_lock().lock().unwrap();
        if let Some(e) = guard.as_mut().filter(|e| e.variant == variant) {
            e.last_used = Instant::now();
            return Ok(());
        }
    }
    if !is_variant_installed(ws, variant) {
        return Err(format!(
            "Parakeet ({}) is not downloaded yet. Click Download in Settings → Voice.",
            variant.as_str()
        ));
    }
    let env = kokoro::ensure_ort_env(&runtime_dll(ws))?;
    let mut guard = engine_lock().lock().unwrap();
    if guard.as_ref().is_some_and(|e| e.variant == variant) {
        return Ok(());
    }
    // Drop any previously loaded variant before allocating the new session.
    *guard = None;

    let dir = model_dir(ws);
    // INT8 quantized models use CPU-optimized ops and run on CPU; FP32/FP16 encoders use DirectML when a dedicated GPU exists.
    let gpu = if variant == ModelVariant::Int8 { None } else { kokoro::find_dedicated_gpu() };
    let (enc_file, dec_file) = match variant {
        ModelVariant::Fp32 => (ENCODER_FILE, DECODER_FILE),
        ModelVariant::Fp16 => (ENCODER_FP16_FILE, DECODER_FILE),
        ModelVariant::Int8 => (ENCODER_INT8_FILE, DECODER_INT8_FILE),
    };
    let (encoder, ep_name, device) = session_on(&env, &dir.join(enc_file), gpu.as_ref())?;
    // The decoder/joint runs once per emitted token or frame on tiny tensors: CPU avoids a GPU round trip each step.
    let (decoder, _, _) = session_on(&env, &dir.join(dec_file), None)?;
    let (vocab, blank) = load_vocab(&dir.join(VOCAB_FILE))?;
    let mut engine = Engine {
        encoder,
        decoder,
        vocab,
        blank,
        mel: mel_filterbank(),
        window: padded_hann(),
        fft: Fft::new(N_FFT),
        ep_name,
        device,
        variant,
        last_used: Instant::now(),
    };
    // Compile the fixed-window kernels now instead of on the first dictation.
    let silence = vec![0f32; SAMPLE_RATE];
    if let Err(err) = encode(&mut engine, &silence).and_then(|(enc, dim, len)| decode(&mut engine, &enc, dim, len)) {
        eprintln!("[relie] Parakeet warm-up failed: {err}");
    }
    *guard = Some(engine);
    set_last_error(None);
    eprintln!(
        "[relie] Parakeet ({}) loaded ({ep_name} on {})",
        variant.as_str(),
        guard.as_ref().map(|e| e.device.as_str()).unwrap_or("")
    );
    Ok(())
}

// ---------- Features (NeMo AudioToMelSpectrogramPreprocessor, 128 bins, per-feature normalization) ----------

fn hz_to_mel(f: f64) -> f64 {
    const F_SP: f64 = 200.0 / 3.0;
    let logstep = 6.4f64.ln() / 27.0;
    if f >= 1000.0 { 15.0 + (f / 1000.0).ln() / logstep } else { f / F_SP }
}

fn mel_to_hz(m: f64) -> f64 {
    const F_SP: f64 = 200.0 / 3.0;
    let logstep = 6.4f64.ln() / 27.0;
    if m >= 15.0 { 1000.0 * (logstep * (m - 15.0)).exp() } else { m * F_SP }
}

/// librosa `filters.mel(sr=16000, n_fft=512, n_mels=128, fmin=0, fmax=8000, norm="slaney")`, laid out [bin][mel].
fn mel_filterbank() -> Vec<f32> {
    let sr = SAMPLE_RATE as f64;
    let (lo, hi) = (hz_to_mel(0.0), hz_to_mel(sr / 2.0));
    let pts: Vec<f64> = (0..N_MELS + 2).map(|i| mel_to_hz(lo + (hi - lo) * i as f64 / (N_MELS + 1) as f64)).collect();
    let mut fb = vec![0f32; N_BINS * N_MELS];
    for m in 0..N_MELS {
        let (f0, f1, f2) = (pts[m], pts[m + 1], pts[m + 2]);
        let enorm = 2.0 / (f2 - f0);
        for b in 0..N_BINS {
            let f = b as f64 * sr / N_FFT as f64;
            let w = ((f - f0) / (f1 - f0)).min((f2 - f) / (f2 - f1)).max(0.0);
            fb[b * N_MELS + m] = (w * enorm) as f32;
        }
    }
    fb
}

/// Symmetric Hann(400) centred in a 512-sample frame (numpy `hanning`, torch `periodic=False`).
fn padded_hann() -> Vec<f32> {
    let mut w = vec![0f32; N_FFT];
    let off = (N_FFT - WIN_LENGTH) / 2;
    for i in 0..WIN_LENGTH {
        w[off + i] = (0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / (WIN_LENGTH - 1) as f64).cos()) as f32;
    }
    w
}

/// Minimal iterative radix-2 complex FFT (n = 512 here).
struct Fft {
    n: usize,
    cos: Vec<f32>,
    sin: Vec<f32>,
    rev: Vec<usize>,
}

impl Fft {
    fn new(n: usize) -> Self {
        let bits = n.trailing_zeros();
        let rev = (0..n).map(|i| i.reverse_bits() >> (usize::BITS - bits)).collect();
        let (cos, sin) = (0..n / 2)
            .map(|k| {
                let a = -2.0 * std::f64::consts::PI * k as f64 / n as f64;
                (a.cos() as f32, a.sin() as f32)
            })
            .unzip();
        Fft { n, cos, sin, rev }
    }

    /// Power spectrum |X[k]|² for k in 0..=n/2 of the real frame `x`.
    fn power(&self, x: &[f32], re: &mut [f32], im: &mut [f32], out: &mut [f32]) {
        for i in 0..self.n {
            re[self.rev[i]] = x[i];
            im[i] = 0.0;
        }
        let mut len = 2;
        while len <= self.n {
            let half = len / 2;
            let step = self.n / len;
            for start in (0..self.n).step_by(len) {
                for k in 0..half {
                    let (c, s) = (self.cos[k * step], self.sin[k * step]);
                    let (a, b) = (start + k, start + k + half);
                    let tr = re[b] * c - im[b] * s;
                    let ti = re[b] * s + im[b] * c;
                    re[b] = re[a] - tr;
                    im[b] = im[a] - ti;
                    re[a] += tr;
                    im[a] += ti;
                }
            }
            len <<= 1;
        }
        for k in 0..=self.n / 2 {
            out[k] = re[k] * re[k] + im[k] * im[k];
        }
    }
}

/// 16 kHz mono samples → (features laid out [mel][frame], frame count T, valid length).
fn features(e: &Engine, samples: &[f32]) -> (Vec<f32>, usize, usize) {
    let n = samples.len();
    let pad = N_FFT / 2;
    let mut x = vec![0f32; n + 2 * pad];
    for i in 0..n {
        x[pad + i] = samples[i] - if i > 0 { PREEMPH * samples[i - 1] } else { 0.0 };
    }
    let frames = n / HOP + 1;
    let valid = (n / HOP).max(1);
    let mut logmel = vec![0f32; frames * N_MELS]; // [frame][mel]
    let (mut frame, mut re, mut im, mut pow) = (vec![0f32; N_FFT], vec![0f32; N_FFT], vec![0f32; N_FFT], vec![0f32; N_BINS]);
    for t in 0..frames {
        let s = t * HOP;
        for i in 0..N_FFT {
            frame[i] = x[s + i] * e.window[i];
        }
        e.fft.power(&frame, &mut re, &mut im, &mut pow);
        let row = &mut logmel[t * N_MELS..(t + 1) * N_MELS];
        for (b, &p) in pow.iter().enumerate() {
            if p == 0.0 {
                continue;
            }
            let w = &e.mel[b * N_MELS..(b + 1) * N_MELS];
            for m in 0..N_MELS {
                row[m] += p * w[m];
            }
        }
        row.iter_mut().for_each(|v| *v = (*v + LOG_GUARD).ln());
    }
    let mut out = vec![0f32; N_MELS * frames];
    for m in 0..N_MELS {
        let mean = (0..valid).map(|t| logmel[t * N_MELS + m] as f64).sum::<f64>() / valid as f64;
        let var = (0..valid).map(|t| (logmel[t * N_MELS + m] as f64 - mean).powi(2)).sum::<f64>() / (valid.max(2) - 1) as f64;
        let denom = var.sqrt() + 1e-5;
        for t in 0..valid.min(frames) {
            out[m * frames + t] = ((logmel[t * N_MELS + m] as f64 - mean) / denom) as f32;
        }
    }
    (out, frames, valid)
}

// ---------- Inference ----------

fn encode(e: &mut Engine, samples: &[f32]) -> Result<(Vec<f32>, usize, usize), String> {
    let (feats, frames, valid) = features(e, samples);
    let (feats, frames) = if frames < WINDOW_FRAMES {
        let mut p = vec![0f32; N_MELS * WINDOW_FRAMES];
        for m in 0..N_MELS {
            p[m * WINDOW_FRAMES..m * WINDOW_FRAMES + frames].copy_from_slice(&feats[m * frames..(m + 1) * frames]);
        }
        (p, WINDOW_FRAMES)
    } else {
        (feats, frames)
    };
    let audio = ort::value::Tensor::from_array(([1usize, N_MELS, frames], feats)).map_err(|e| format!("features tensor: {e}"))?;
    let length = ort::value::Tensor::from_array(([1usize], vec![valid as i64])).map_err(|e| format!("length tensor: {e}"))?;
    let out = e
        .encoder
        .run(ort::inputs!["audio_signal" => audio, "length" => length])
        .map_err(|err| format!("Parakeet encoder ({} / {}): {err}", e.device, e.ep_name))?;
    let (shape, data) = out["outputs"].try_extract_tensor::<f32>().map_err(|e| format!("encoder output: {e}"))?;
    let (dim, steps) = (shape[1] as usize, shape[2] as usize);
    let (_, lens) = out["encoded_lengths"].try_extract_tensor::<i64>().map_err(|e| format!("encoder lengths: {e}"))?;
    let len = (lens.first().copied().unwrap_or(steps as i64).max(0) as usize).min(steps);
    // [1, D, T] → [T, D] so each frame is contiguous for the decoder.
    let mut frames_td = vec![0f32; steps * dim];
    for d in 0..dim {
        for t in 0..steps {
            frames_td[t * dim + d] = data[d * steps + t];
        }
    }
    Ok((frames_td, dim, len))
}

fn decode(e: &mut Engine, enc: &[f32], dim: usize, len: usize) -> Result<Vec<usize>, String> {
    let state_len = PRED_LAYERS * PRED_HIDDEN;
    let (mut s1, mut s2) = (vec![0f32; state_len], vec![0f32; state_len]);
    let mut tokens: Vec<usize> = Vec::new();
    let (mut t, mut emitted) = (0usize, 0usize);
    let vocab_n = e.vocab.len();
    while t < len {
        let frame = enc[t * dim..(t + 1) * dim].to_vec();
        let prev = tokens.last().copied().unwrap_or(e.blank) as i32;
        let run = e
            .decoder
            .run(ort::inputs![
                "encoder_outputs" => ort::value::Tensor::from_array(([1usize, dim, 1], frame)).map_err(|e| e.to_string())?,
                "targets" => ort::value::Tensor::from_array(([1usize, 1], vec![prev])).map_err(|e| e.to_string())?,
                "target_length" => ort::value::Tensor::from_array(([1usize], vec![1i32])).map_err(|e| e.to_string())?,
                "input_states_1" => ort::value::Tensor::from_array(([PRED_LAYERS, 1, PRED_HIDDEN], s1.clone())).map_err(|e| e.to_string())?,
                "input_states_2" => ort::value::Tensor::from_array(([PRED_LAYERS, 1, PRED_HIDDEN], s2.clone())).map_err(|e| e.to_string())?,
            ])
            .map_err(|err| format!("Parakeet decoder: {err}"))?;
        let (_, logits) = run["outputs"].try_extract_tensor::<f32>().map_err(|e| format!("decoder output: {e}"))?;
        if logits.len() <= vocab_n {
            return Err(format!("Unexpected decoder output size {}", logits.len()));
        }
        let argmax = |xs: &[f32]| xs.iter().enumerate().fold((0, f32::NEG_INFINITY), |b, (i, &v)| if v > b.1 { (i, v) } else { b }).0;
        let token = argmax(&logits[..vocab_n]);
        let step = argmax(&logits[vocab_n..]);
        if token != e.blank {
            let (_, n1) = run["output_states_1"].try_extract_tensor::<f32>().map_err(|e| format!("decoder state: {e}"))?;
            let (_, n2) = run["output_states_2"].try_extract_tensor::<f32>().map_err(|e| format!("decoder state: {e}"))?;
            s1.copy_from_slice(&n1[..state_len]);
            s2.copy_from_slice(&n2[..state_len]);
            tokens.push(token);
            emitted += 1;
        }
        if step > 0 {
            t += step;
            emitted = 0;
        } else if token == e.blank || emitted == MAX_TOKENS_PER_STEP {
            t += 1;
            emitted = 0;
        }
    }
    Ok(tokens)
}

/// SentencePiece pieces → text: "▁" became spaces; drop a leading space and any space not followed by a word char.
fn detokenize(vocab: &[String], ids: &[usize]) -> String {
    let joined: String = ids
        .iter()
        .filter_map(|&i| vocab.get(i))
        .filter(|t| !(t.starts_with('<') && t.ends_with('>') && t.len() > 2))
        .map(String::as_str)
        .collect();
    let chars: Vec<char> = joined.chars().collect();
    let mut out = String::with_capacity(joined.len());
    for (i, &c) in chars.iter().enumerate() {
        if c.is_whitespace() {
            let next_word = chars.get(i + 1).is_some_and(|n| n.is_alphanumeric() || *n == '_');
            if out.is_empty() || !next_word {
                continue;
            }
        }
        out.push(c);
    }
    out.trim().to_string()
}

/// Split points (sample offsets) so each piece is ≤ WINDOW_SECS, cutting at the quietest 100 ms
/// inside the last 8 s of each window.
fn chunk_bounds(samples: &[f32]) -> Vec<(usize, usize)> {
    let max = WINDOW_SECS * SAMPLE_RATE;
    let win = SAMPLE_RATE / 10;
    let mut bounds = Vec::new();
    let mut start = 0;
    while samples.len() - start > max {
        let search_from = start + max - 8 * SAMPLE_RATE;
        let mut best = (start + max, f32::INFINITY);
        let mut p = search_from;
        while p + win <= start + max {
            let energy: f32 = samples[p..p + win].iter().map(|s| s * s).sum();
            if energy < best.1 {
                best = (p + win / 2, energy);
            }
            p += win / 2;
        }
        bounds.push((start, best.0));
        start = best.0;
    }
    bounds.push((start, samples.len()));
    bounds
}

/// Transcribes 16 kHz mono samples (already normalized) on the local model. Language is auto-detected.
pub async fn transcribe(ws: &Path, samples: Vec<f32>, preferred_variant: Option<&str>) -> Result<String, String> {
    let variant = resolve_variant(ws, preferred_variant);
    let ws = ws.to_path_buf();
    tokio::task::spawn_blocking(move || -> Result<String, String> {
        ensure_engine_loaded(&ws, variant)?;
        let mut guard = engine_lock().lock().unwrap();
        let e = guard.as_mut().ok_or("Parakeet engine not loaded")?;
        e.last_used = Instant::now();
        let mut parts = Vec::new();
        for (a, b) in chunk_bounds(&samples) {
            let (enc, dim, len) = encode(e, &samples[a..b])?;
            let ids = decode(e, &enc, dim, len)?;
            let text = detokenize(&e.vocab, &ids);
            if !text.is_empty() {
                parts.push(text);
            }
        }
        Ok(parts.join(" "))
    })
    .await
    .map_err(|e| format!("Parakeet task join: {e}"))?
    .inspect_err(|e| set_last_error(Some(e.clone())))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Dedicated VRAM this process holds, summed over adapters (MB), from the `GPU Process Memory` counter.
    fn own_vram_mb() -> String {
        let pid = std::process::id();
        let cmd = format!(r"(Get-Counter '\GPU Process Memory(pid_{pid}*)\Dedicated Usage').CounterSamples | ForEach-Object {{ '{{0}}={{1:N0}}MB' -f ($_.InstanceName -replace '.*luid_0x00000000_',''), ($_.CookedValue/1MB) }}");
        let out = std::process::Command::new("powershell").args(["-NoProfile", "-Command", &cmd]).output().unwrap();
        String::from_utf8_lossy(&out.stdout).split_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// Manual check that the idle unloader really frees the GPU: `RELIE_WS=<workspace> cargo test -p
    /// relie-server gpu_unload_frees_vram -- --ignored --nocapture`, needs the models downloaded.
    #[test]
    #[ignore]
    fn gpu_unload_frees_vram() {
        let ws = PathBuf::from(std::env::var("RELIE_WS").expect("RELIE_WS"));
        println!("start: {}", own_vram_mb());
        let t = Instant::now();
        ensure_engine_loaded(&ws, resolve_variant(&ws, None)).unwrap();
        let ep = engine_lock().lock().unwrap().as_ref().map(|e| (e.ep_name, e.device.clone()));
        println!("parakeet loaded in {:?} on {ep:?}: {}", t.elapsed(), own_vram_mb());
        let t = Instant::now();
        kokoro::ensure_engine_loaded_for_test(&ws);
        println!("kokoro loaded in {:?}: {}", t.elapsed(), own_vram_mb());
        assert!(!unload_if_idle(Duration::from_secs(3600)), "a fresh engine must not count as idle");
        assert!(unload_if_idle(Duration::ZERO));
        assert!(kokoro::unload_if_idle(Duration::ZERO));
        std::thread::sleep(Duration::from_secs(2));
        println!("after unload: {}", own_vram_mb());
        let t = Instant::now();
        ensure_engine_loaded(&ws, resolve_variant(&ws, None)).unwrap();
        println!("parakeet reloaded in {:?}: {}", t.elapsed(), own_vram_mb());
        assert!(unload_if_idle(Duration::ZERO));
        std::thread::sleep(Duration::from_secs(2));
        println!("after second unload: {}", own_vram_mb());
    }

    #[test]
    fn mel_filterbank_matches_librosa_slaney() {
        let fb = mel_filterbank();
        let at = |b: usize, m: usize| fb[b * N_MELS + m];
        // Reference values from onnx_asr's fbanks.npz["nemo128"] (librosa slaney mel).
        assert!((at(1, 0) - 0.028_377_542).abs() < 1e-6);
        assert!((at(1, 1) - 0.014_389_009).abs() < 1e-6);
        assert!((at(2, 1) - 0.013_988_533).abs() < 1e-6);
        assert!((at(2, 2) - 0.028_778_018).abs() < 1e-6);
        let sum: f64 = fb.iter().map(|&v| v as f64).sum();
        assert!((sum - 4.090_487_5).abs() < 1e-4, "sum {sum}");
    }

    #[test]
    fn fft_power_matches_naive_dft() {
        let fft = Fft::new(N_FFT);
        let x: Vec<f32> = (0..N_FFT).map(|i| ((i * 7919) % 101) as f32 / 50.0 - 1.0).collect();
        let (mut re, mut im, mut out) = (vec![0f32; N_FFT], vec![0f32; N_FFT], vec![0f32; N_BINS]);
        fft.power(&x, &mut re, &mut im, &mut out);
        for k in [0usize, 1, 37, 128, 256] {
            let (mut r, mut i) = (0f64, 0f64);
            for (n, &v) in x.iter().enumerate() {
                let a = -2.0 * std::f64::consts::PI * (k * n) as f64 / N_FFT as f64;
                r += v as f64 * a.cos();
                i += v as f64 * a.sin();
            }
            let want = r * r + i * i;
            assert!(((out[k] as f64) - want).abs() <= want * 1e-3 + 1e-2, "bin {k}: {} vs {want}", out[k]);
        }
    }

    #[test]
    fn detokenize_spacing() {
        let v: Vec<String> = ["<blk>", " Hola", ",", " qué", " tal", "?", " pull", "<unk>"].iter().map(|s| s.to_string()).collect();
        assert_eq!(detokenize(&v, &[1, 2, 3, 4, 5]), "Hola, qué tal?");
        assert_eq!(detokenize(&v, &[6, 7, 0]), "pull");
    }

    #[test]
    fn long_clips_are_chunked() {
        let mut s = vec![0.5f32; SAMPLE_RATE * 50];
        s[SAMPLE_RATE * 15..SAMPLE_RATE * 15 + 4000].iter_mut().for_each(|v| *v = 0.0);
        let b = chunk_bounds(&s);
        assert!(b.len() >= 3);
        assert!(b[0].1 > SAMPLE_RATE * 15 && b[0].1 < SAMPLE_RATE * 15 + 4000, "cut at {}", b[0].1);
        assert!(b.iter().all(|(a, z)| z - a <= WINDOW_SECS * SAMPLE_RATE));
        assert!(b.windows(2).all(|w| w[0].1 == w[1].0));
        assert_eq!(chunk_bounds(&s[..SAMPLE_RATE * 5]), vec![(0, SAMPLE_RATE * 5)]);
        assert_eq!(b.last().unwrap().1, s.len());
    }

    #[test]
    fn fp16_variant_install_and_status() {
        let ws = std::env::temp_dir().join(format!("relie-parakeet-fp16-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        let pdir = model_dir(&ws);
        let kdir = kokoro::model_dir(&ws);
        std::fs::create_dir_all(&pdir).unwrap();
        std::fs::create_dir_all(&kdir).unwrap();
        std::fs::write(kdir.join(kokoro::ORT_DLL_FILE), b"ort").unwrap();
        std::fs::write(pdir.join(VOCAB_FILE), b"<blk> 0\n").unwrap();
        std::fs::write(pdir.join(DECODER_FILE), b"dec").unwrap();

        assert!(!is_variant_installed(&ws, ModelVariant::Fp16));
        assert!(!is_installed(&ws));

        std::fs::write(pdir.join(ENCODER_FP16_FILE), b"enc_fp16").unwrap();
        assert!(is_variant_installed(&ws, ModelVariant::Fp16));
        assert!(is_installed(&ws));
        assert_eq!(resolve_variant(&ws, None), ModelVariant::Fp16);
        assert_eq!(resolve_variant(&ws, Some("fp16")), ModelVariant::Fp16);

        let st = status(&ws, None);
        assert_eq!(st["installed"], true);
        assert_eq!(st["activeVariant"], "fp16");
        assert_eq!(st["variants"]["fp16"]["installed"], true);
        assert_eq!(st["variants"]["fp32"]["installed"], false);
        assert_eq!(st["variants"]["int8"]["installed"], false);
        assert_eq!(st["files"]["encoder"], true);
        assert_eq!(st["files"]["decoder"], true);
        assert_eq!(st["files"]["vocab"], true);
        assert_eq!(st["files"]["runtime"], true);
        if kokoro::find_dedicated_gpu().is_some() {
            assert_eq!(st["recommendedVariant"], "fp16");
        }
        let _ = std::fs::remove_dir_all(&ws);
    }

    /// Needs the model under the workspace (`cargo test -- --ignored parakeet_live`).
    #[tokio::test]
    #[ignore]
    async fn parakeet_live_transcribes_workspace_clips() {
        let Ok(ws_dir) = std::env::var("PARAKEET_WS").or_else(|_| std::env::var("RELIE_WORKSPACE")) else {
            eprintln!("Set PARAKEET_WS or RELIE_WORKSPACE; skipping");
            return;
        };
        let ws = Path::new(&ws_dir);
        if !is_installed(ws) {
            eprintln!("Parakeet not installed; skipping");
            return;
        }
        let dir = std::env::var("PARAKEET_CLIPS").unwrap_or_default();
        for name in ["clip_es_short", "clip_en_long", "clip_en_med", "clip_es_med", "clip_en_short"] {
            let p = Path::new(&dir).join(format!("{name}_16k.f32"));
            let Ok(bytes) = std::fs::read(&p) else { continue };
            let samples: Vec<f32> = bytes.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
            for run in 0..2 {
                let t0 = std::time::Instant::now();
                let text = transcribe(ws, samples.clone(), None).await.expect("transcribe");
                eprintln!("{name} run{run} {:.1}s audio → {:?} in {:?}", samples.len() as f32 / 16000.0, text, t0.elapsed());
            }
        }
        eprintln!("status: {}", status(ws, None));
    }

    #[tokio::test]
    #[ignore]
    async fn live_fp16_transcribes_cleanly_with_lower_vram() {
        let Ok(ws_dir) = std::env::var("PARAKEET_WS")
            .or_else(|_| std::env::var("RELIE_WORKSPACE"))
            .or_else(|_| std::env::var("RELIE_WS"))
        else {
            eprintln!("Set PARAKEET_WS, RELIE_WORKSPACE, or RELIE_WS; skipping");
            return;
        };
        let ws = Path::new(&ws_dir);
        if !is_variant_installed(ws, ModelVariant::Fp16) {
            install(ws, Some("fp16"))
                .await
                .expect("Parakeet FP16 install should succeed");
        }

        if is_variant_installed(ws, ModelVariant::Fp32) {
            let _ = unload_if_idle(Duration::ZERO);
            std::thread::sleep(Duration::from_millis(500));
            let baseline = own_vram_mb();
            ensure_engine_loaded(ws, ModelVariant::Fp32).expect("FP32 load");
            let fp32_vram = own_vram_mb();
            eprintln!("Parakeet FP32 VRAM: baseline=({baseline}) -> loaded=({fp32_vram})");
            let _ = unload_if_idle(Duration::ZERO);
            std::thread::sleep(Duration::from_secs(1));
        }

        let before_fp16 = own_vram_mb();
        let t_load = Instant::now();
        ensure_engine_loaded(ws, ModelVariant::Fp16).expect("Parakeet FP16 load should succeed");
        let load_elapsed = t_load.elapsed();
        let fp16_vram = own_vram_mb();
        eprintln!(
            "Parakeet FP16 loaded in {:?}: before=({before_fp16}) -> loaded=({fp16_vram})",
            load_elapsed
        );

        let st = status(ws, Some("fp16"));
        eprintln!("Parakeet FP16 status: {st}");
        if kokoro::find_dedicated_gpu().is_some() {
            assert_eq!(st["executionProvider"], "DirectML", "Parakeet FP16 encoder must run on DirectML");
        }
        assert_eq!(st["loadedVariant"], "fp16");

        // Synthesize a clean English test phrase with Kokoro (24 kHz WAV -> 16 kHz f32) if available,
        // otherwise fall back to PARAKEET_CLIPS.
        let samples_16k: Vec<f32> = if kokoro::is_installed(ws) {
            let wav = kokoro::synthesize_kokoro_tts(
                ws,
                "Hello, testing Parakeet speech recognition in half precision.",
                None,
                1.0,
                Some("en"),
                None,
            )
            .await
            .expect("Kokoro TTS for Parakeet test input");
            let pcm_24k: Vec<f32> = wav[44..]
                .chunks_exact(2)
                .map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0)
                .collect();
            let out_len = pcm_24k.len() * 16_000 / 24_000;
            (0..out_len)
                .map(|i| {
                    let pos = i as f64 * 24_000.0 / 16_000.0;
                    let idx = (pos as usize).min(pcm_24k.len().saturating_sub(2));
                    let frac = (pos - idx as f64) as f32;
                    pcm_24k[idx] * (1.0 - frac) + pcm_24k[idx + 1] * frac
                })
                .collect()
        } else {
            let dir = std::env::var("PARAKEET_CLIPS").unwrap_or_default();
            let p = Path::new(&dir).join("clip_en_short_16k.f32");
            let bytes = std::fs::read(&p).expect("Need Kokoro installed or PARAKEET_CLIPS/clip_en_short_16k.f32");
            bytes
                .chunks_exact(4)
                .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                .collect()
        };

        let t0 = Instant::now();
        let text = transcribe(ws, samples_16k, Some("fp16"))
            .await
            .expect("Parakeet FP16 transcribe should succeed");
        let elapsed = t0.elapsed();
        eprintln!("Parakeet FP16 transcribed in {:?}: {:?}", elapsed, text);
        let lower = text.to_lowercase();
        assert!(
            lower.contains("hello") && (lower.contains("testing") || lower.contains("speech") || lower.contains("recognition")),
            "Unexpected Parakeet FP16 transcription: {text:?}"
        );
    }
}
