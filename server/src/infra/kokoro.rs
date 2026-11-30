//! Pure-Rust Kokoro-82M TTS on the dedicated GPU via ONNX Runtime (`ort` load-dynamic): CUDA when its provider
//! DLL is present, else DirectML (on a rewritten model copy, see `kokoro_dml`), else CPU.
//! Model weights, voice embeddings, and `onnxruntime.dll` live under `workspace/models/kokoro/`
//! (downloaded on demand so `relie.exe` stays lightweight).
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{atomic::{AtomicBool, Ordering}, OnceLock};
use std::time::{Duration, Instant};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE};

const MODEL_FILE: &str = "kokoro-v1.0.onnx";
const MODEL_FP16_FILE: &str = "kokoro-v1.0.fp16.onnx";
const MODEL_INT8_FILE: &str = "kokoro-v1.0.int8.onnx";
const VOICES_FILE: &str = "voices-v1.0.bin";
pub(crate) const ORT_DLL_FILE: &str = "onnxruntime.dll";

const MODEL_URL: &str = "https://github.com/thewh1teagle/kokoro-onnx/releases/download/model-files-v1.0/kokoro-v1.0.onnx";
const MODEL_FP16_URL: &str = "https://github.com/thewh1teagle/kokoro-onnx/releases/download/model-files-v1.0/kokoro-v1.0.fp16.onnx";
const MODEL_INT8_URL: &str = "https://github.com/thewh1teagle/kokoro-onnx/releases/download/model-files-v1.0/kokoro-v1.0.int8.onnx";
const VOICES_URL: &str = "https://github.com/thewh1teagle/kokoro-onnx/releases/download/model-files-v1.0/voices-v1.0.bin";
const ORT_DML_NUGET_URL: &str = "https://www.nuget.org/api/v2/package/Microsoft.ML.OnnxRuntime.DirectML/1.20.1";
const ORT_DML_WIN_X64_SHA256: &str = "903c92c54acc57caa77d44d4c856c829eb82f5cf6755b47367a8153bd3fabeb6";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModelVariant {
    Fp32,
    Fp16,
    Int8,
}

impl ModelVariant {
    pub fn from_str_opt(s: Option<&str>) -> Option<Self> {
        match s.map(str::trim).filter(|v| !v.is_empty()) {
            Some(v) if v.eq_ignore_ascii_case("int8") => Some(Self::Int8),
            Some(v) if v.eq_ignore_ascii_case("fp16") => Some(Self::Fp16),
            Some(v) if v.eq_ignore_ascii_case("fp32") => Some(Self::Fp32),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fp32 => "fp32",
            Self::Fp16 => "fp16",
            Self::Int8 => "int8",
        }
    }

    fn kokoro_file(self) -> &'static str {
        match self {
            Self::Fp32 => MODEL_FILE,
            Self::Fp16 => MODEL_FP16_FILE,
            Self::Int8 => MODEL_INT8_FILE,
        }
    }

    fn kokoro_url(self) -> &'static str {
        match self {
            Self::Fp32 => MODEL_URL,
            Self::Fp16 => MODEL_FP16_URL,
            Self::Int8 => MODEL_INT8_URL,
        }
    }
}

const SAMPLE_RATE: u32 = 24_000;
const STYLE_DIM: usize = 256;
const MAX_PHONEME_TOKENS: usize = 510;

/// Popular Kokoro v1.0 voices and preset blends shown in Settings (id, display name, lang, gender).
pub const KOKORO_VOICES: &[(&str, &str, &str, &str)] = &[
    ("af_heart", "Heart (US warm, natural)", "en", "Female"),
    ("af_bella", "Bella (US expressive)", "en", "Female"),
    ("af_nicole", "Nicole (US soft, clear)", "en", "Female"),
    ("af_sarah", "Sarah (US steady)", "en", "Female"),
    ("af_sky", "Sky (US bright)", "en", "Female"),
    ("am_adam", "Adam (US deep)", "en", "Male"),
    ("am_michael", "Michael (US crisp)", "en", "Male"),
    ("bf_emma", "Emma (UK warm)", "en", "Female"),
    ("bf_isabella", "Isabella (UK clear)", "en", "Female"),
    ("bm_george", "George (UK calm)", "en", "Male"),
    ("bm_lewis", "Lewis (UK steady)", "en", "Male"),
    ("ef_dora", "Dora (Spanish natural)", "es", "Female"),
    ("em_alex", "Alex (Spanish clear)", "es", "Male"),
    ("em_santa", "Santa (Spanish deep)", "es", "Male"),
    ("af_heart:0.65,af_bella:0.35", "Blend: Heart + Bella (65/35 warm expressive)", "en", "Female"),
    ("af_heart:0.5,af_nicole:0.5", "Blend: Heart + Nicole (50/50 soft warm)", "en", "Female"),
    ("am_adam:0.6,am_michael:0.4", "Blend: Adam + Michael (60/40 deep crisp)", "en", "Male"),
    ("ef_dora:0.7,af_heart:0.3", "Blend: Dora + Heart (70/30 ES/EN bilingual)", "es", "Female"),
    ("em_alex:0.7,am_michael:0.3", "Blend: Alex + Michael (70/30 ES/EN bilingual)", "es", "Male"),
];

pub fn model_dir(ws: &Path) -> PathBuf {
    ws.join("models").join("kokoro")
}

#[derive(Clone, Debug)]
pub struct GpuAdapter {
    pub index: u32,
    pub name: String,
    pub vram_mb: u64,
}

/// Finds a dedicated hardware GPU adapter via DXGI (requires >= 1024 MB dedicated VRAM so integrated
/// graphics on non-GPU laptops don't get picked for DirectML and OOM/crash).
pub fn find_dedicated_gpu() -> Option<GpuAdapter> {
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1().ok()? };
    let mut best: Option<(i32, GpuAdapter)> = None;
    let mut i = 0u32;
    while let Ok(adapter) = unsafe { factory.EnumAdapters1(i) } {
        if let Ok(desc) = unsafe { adapter.GetDesc1() } {
            let is_sw = (desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0;
            let vram_mb = (desc.DedicatedVideoMemory as u64) / (1024 * 1024);
            if !is_sw && vram_mb >= 1024 {
                let end = desc.Description.iter().position(|&c| c == 0).unwrap_or(desc.Description.len());
                let name = String::from_utf16_lossy(&desc.Description[..end]).trim().to_string();
                let upper = name.to_ascii_uppercase();
                let vendor_bonus = if upper.contains("NVIDIA") || upper.contains("AMD") || upper.contains("RADEON") {
                    1_000_000i32
                } else {
                    0
                };
                let score = vendor_bonus + (vram_mb.min(500_000) as i32);
                if best.as_ref().is_none_or(|(s, _)| score > *s) {
                    best = Some((score, GpuAdapter { index: i, name, vram_mb }));
                }
            }
        }
        i += 1;
    }
    best.map(|(_, a)| a)
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadProgress {
    pub stage: String,
    pub bytes_done: u64,
    pub bytes_total: Option<u64>,
    pub percent: u8,
}

static DOWNLOADING: AtomicBool = AtomicBool::new(false);
static LAST_ERROR: OnceLock<Mutex<Option<String>>> = OnceLock::new();
static PROGRESS: OnceLock<Mutex<Option<DownloadProgress>>> = OnceLock::new();
static ORT_ENV: OnceLock<Mutex<Option<ort::environment::Environment>>> = OnceLock::new();
static ENGINE: OnceLock<Mutex<Option<KokoroEngine>>> = OnceLock::new();

fn last_error_lock() -> &'static Mutex<Option<String>> {
    LAST_ERROR.get_or_init(|| Mutex::new(None))
}

fn set_last_error(err: Option<String>) {
    *last_error_lock().lock() = err;
}

fn progress_lock() -> &'static Mutex<Option<DownloadProgress>> {
    PROGRESS.get_or_init(|| Mutex::new(None))
}

fn set_progress(p: Option<DownloadProgress>) {
    *progress_lock().lock() = p;
}

fn engine_lock() -> &'static Mutex<Option<KokoroEngine>> {
    ENGINE.get_or_init(|| Mutex::new(None))
}

struct KokoroEngine {
    session: ort::session::Session,
    voices: HashMap<String, Vec<f32>>,
    gpu_name: String,
    ep_name: &'static str,
    variant: ModelVariant,
    /// Last load, warm or synthesis; [`unload_if_idle`] frees an engine that sat unused.
    last_used: Instant,
}

pub fn is_variant_installed(ws: &Path, variant: ModelVariant) -> bool {
    let dir = model_dir(ws);
    dir.join(variant.kokoro_file()).is_file()
        && dir.join(VOICES_FILE).is_file()
        && dir.join(ORT_DLL_FILE).is_file()
}

pub fn is_installed(ws: &Path) -> bool {
    is_variant_installed(ws, ModelVariant::Fp32)
        || is_variant_installed(ws, ModelVariant::Fp16)
        || is_variant_installed(ws, ModelVariant::Int8)
}

pub fn recommended_variant() -> ModelVariant {
    if find_dedicated_gpu().is_some() {
        ModelVariant::Fp16
    } else {
        ModelVariant::Int8
    }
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
        _ => recommended_variant(),
    }
}

pub fn status(ws: &Path, preferred: Option<&str>) -> Value {
    let dir = model_dir(ws);
    let fp32_ok = is_variant_installed(ws, ModelVariant::Fp32);
    let fp16_ok = is_variant_installed(ws, ModelVariant::Fp16);
    let int8_ok = is_variant_installed(ws, ModelVariant::Int8);
    let active_variant = resolve_variant(ws, preferred);
    let model_ok = dir.join(active_variant.kokoro_file()).is_file();
    let voices_ok = dir.join(VOICES_FILE).is_file();
    let ort_ok = dir.join(ORT_DLL_FILE).is_file();
    let gpu = find_dedicated_gpu();
    let (loaded, ep, loaded_variant) = match engine_lock().try_lock() {
        Some(guard) => (
            guard.is_some(),
            guard.as_ref().map(|e| e.ep_name),
            guard.as_ref().map(|e| e.variant.as_str()),
        ),
        None => (true, None, None),
    };
    let err = last_error_lock().lock().clone();
    let progress = progress_lock().lock().clone();
    json!({
        "installed": model_ok && voices_ok && ort_ok,
        "loaded": loaded,
        "executionProvider": ep,
        "activeVariant": active_variant.as_str(),
        "loadedVariant": loaded_variant,
        "recommendedVariant": recommended_variant().as_str(),
        "variants": {
            "fp32": { "installed": fp32_ok },
            "fp16": { "installed": fp16_ok },
            "int8": { "installed": int8_ok },
        },
        "downloading": DOWNLOADING.load(Ordering::Relaxed),
        "progress": progress,
        "gpuName": gpu.as_ref().map(|g| g.name.as_str()),
        "gpuIndex": gpu.as_ref().map(|g| g.index),
        "gpuVramMb": gpu.as_ref().map(|g| g.vram_mb),
        "modelDir": dir.to_string_lossy(),
        "files": { "model": model_ok, "voices": voices_ok, "runtime": ort_ok },
        "error": err,
    })
}

fn calc_percent(done: u64, total: Option<u64>, base: u8, span: u8) -> u8 {
    match total.filter(|&t| t > 0) {
        Some(t) => base.saturating_add(((done.min(t) * span as u64) / t) as u8).min(100),
        None => base,
    }
}

/// Streams `url` into `dest` (via `dest.tmp`, resuming a partial `.tmp` with an HTTP Range request),
/// reporting progress through `report`. Skips the download when `dest` already exists.
pub(crate) async fn download_to_file(
    client: &reqwest::Client,
    url: &str,
    dest: &Path,
    stage: &str,
    base_pct: u8,
    span_pct: u8,
    report: fn(Option<DownloadProgress>),
) -> Result<(), String> {
    let set_progress = report;
    if dest.is_file() && std::fs::metadata(dest).map(|m| m.len() > 1024).unwrap_or(false) {
        set_progress(Some(DownloadProgress {
            stage: stage.into(),
            bytes_done: 1,
            bytes_total: Some(1),
            percent: base_pct.saturating_add(span_pct),
        }));
        return Ok(());
    }
    let tmp = PathBuf::from(format!("{}.tmp", dest.display()));
    let partial = std::fs::metadata(&tmp).map(|m| m.len()).unwrap_or(0);
    let mut req = client.get(url);
    if partial > 0 {
        req = req.header(reqwest::header::RANGE, format!("bytes={partial}-"));
    }
    let mut res = req.send().await.map_err(|e| format!("Download failed ({url}): {e}"))?;
    if !res.status().is_success() {
        return Err(format!("Download HTTP {} for {url}", res.status()));
    }
    let resumed = partial > 0 && res.status() == reqwest::StatusCode::PARTIAL_CONTENT;
    let mut done: u64 = if resumed { partial } else { 0 };
    let total = res.content_length().map(|n| n + done);
    let mut file = if resumed {
        std::fs::OpenOptions::new().append(true).open(&tmp)
    } else {
        std::fs::File::create(&tmp)
    }
    .map_err(|e| format!("Write {}: {e}", tmp.display()))?;
    set_progress(Some(DownloadProgress {
        stage: stage.into(),
        bytes_done: 0,
        bytes_total: total,
        percent: base_pct,
    }));
    while let Some(chunk) = res.chunk().await.map_err(|e| format!("Download read failed ({url}): {e}"))? {
        file.write_all(&chunk).map_err(|e| format!("Write {}: {e}", tmp.display()))?;
        done += chunk.len() as u64;
        set_progress(Some(DownloadProgress {
            stage: stage.into(),
            bytes_done: done,
            bytes_total: total,
            percent: calc_percent(done, total, base_pct, span_pct),
        }));
    }
    file.flush().map_err(|e| format!("Flush {}: {e}", tmp.display()))?;
    drop(file);
    std::fs::rename(&tmp, dest).map_err(|e| format!("Rename {}: {e}", dest.display()))?;
    Ok(())
}

/// Verifies that `bytes` matches `expected_hex` (case-insensitive SHA-256 hex digest).
pub(crate) fn verify_sha256(bytes: &[u8], expected_hex: &str) -> Result<(), String> {
    let actual = ring::digest::digest(&ring::digest::SHA256, bytes);
    let mut actual_hex = String::with_capacity(actual.as_ref().len() * 2);
    for b in actual.as_ref() {
        use std::fmt::Write;
        let _ = write!(&mut actual_hex, "{b:02x}");
    }
    let expected = expected_hex.trim();
    if !actual_hex.eq_ignore_ascii_case(expected) {
        return Err(format!("SHA-256 mismatch: expected {expected}, got {actual_hex}"));
    }
    Ok(())
}

/// Extracts `runtimes/win-x64/native/onnxruntime.dll` from a NuGet zip archive after rejecting
/// any path-traversal entries (`..`) and verifying its SHA-256 against `expected_sha256`.
fn extract_verified_ort_dll(nupkg: &[u8], expected_sha256: &str) -> Result<Vec<u8>, String> {
    let cursor = std::io::Cursor::new(nupkg);
    let mut archive = zip::ZipArchive::new(cursor).map_err(|e| format!("ONNX Runtime zip error: {e}"))?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| format!("Zip entry error: {e}"))?;
        let name = entry.name().replace('\\', "/");
        if name.contains("..") {
            return Err(format!("Unsafe zip entry path: {name}"));
        }
        if name.ends_with("runtimes/win-x64/native/onnxruntime.dll") {
            let mut buf = Vec::with_capacity(entry.size() as usize);
            entry.read_to_end(&mut buf).map_err(|e| format!("Extract onnxruntime.dll: {e}"))?;
            verify_sha256(&buf, expected_sha256)?;
            return Ok(buf);
        }
    }
    Err("onnxruntime.dll not found inside Microsoft.ML.OnnxRuntime.DirectML package".into())
}

/// Fetches `onnxruntime.dll` (DirectML build) into `dir` unless it is already there.
pub(crate) async fn download_ort_directml(
    client: &reqwest::Client,
    dir: &Path,
    report: fn(Option<DownloadProgress>),
) -> Result<(), String> {
    let set_progress = report;
    let dll_dest = dir.join(ORT_DLL_FILE);
    if dll_dest.is_file() {
        set_progress(Some(DownloadProgress {
            stage: "ONNX Runtime ready".into(),
            bytes_done: 1,
            bytes_total: Some(1),
            percent: 10,
        }));
        return Ok(());
    }
    let mut res = client
        .get(ORT_DML_NUGET_URL)
        .send()
        .await
        .map_err(|e| format!("ONNX Runtime download failed: {e}"))?;
    if !res.status().is_success() {
        return Err(format!("ONNX Runtime download HTTP {}", res.status()));
    }
    let total = res.content_length();
    let mut nupkg = Vec::with_capacity(total.unwrap_or(0) as usize);
    set_progress(Some(DownloadProgress {
        stage: "Downloading ONNX Runtime (DirectML)…".into(),
        bytes_done: 0,
        bytes_total: total,
        percent: 0,
    }));
    while let Some(chunk) = res.chunk().await.map_err(|e| format!("ONNX Runtime read failed: {e}"))? {
        nupkg.extend_from_slice(&chunk);
        let done = nupkg.len() as u64;
        set_progress(Some(DownloadProgress {
            stage: "Downloading ONNX Runtime (DirectML)…".into(),
            bytes_done: done,
            bytes_total: total,
            percent: calc_percent(done, total, 0, 10),
        }));
    }
    let buf = extract_verified_ort_dll(&nupkg, ORT_DML_WIN_X64_SHA256)?;
    let tmp = dll_dest.with_extension("tmp");
    std::fs::write(&tmp, &buf).map_err(|e| format!("Write onnxruntime.dll: {e}"))?;
    std::fs::rename(&tmp, &dll_dest).map_err(|e| format!("Rename onnxruntime.dll: {e}"))?;
    Ok(())
}

/// Downloads Kokoro-82M ONNX model (`fp32`, `fp16`, or `int8`), voices, and ONNX Runtime into `workspace/models/kokoro/`.
pub async fn install(ws: &Path, preferred: Option<&str>) -> Result<Value, String> {
    if DOWNLOADING.swap(true, Ordering::SeqCst) {
        return Err("Kokoro download already in progress".into());
    }
    let variant = ModelVariant::from_str_opt(preferred).unwrap_or_else(recommended_variant);
    set_last_error(None);
    let dir = model_dir(ws);
    let res = async {
        std::fs::create_dir_all(&dir).map_err(|e| format!("Create {}: {e}", dir.display()))?;
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(300))
            .build()
            .map_err(|e| e.to_string())?;
        download_ort_directml(&client, &dir, set_progress).await?;
        download_to_file(&client, VOICES_URL, &dir.join(VOICES_FILE), "Downloading Kokoro voices…", 10, 10, set_progress).await?;
        let model_stage = match variant {
            ModelVariant::Int8 => "Downloading Kokoro-82M INT8 model (88 MB)…",
            ModelVariant::Fp16 => "Downloading Kokoro-82M FP16 model (169 MB)…",
            ModelVariant::Fp32 => "Downloading Kokoro-82M FP32 model (311 MB)…",
        };
        download_to_file(&client, variant.kokoro_url(), &dir.join(variant.kokoro_file()), model_stage, 20, 75, set_progress).await?;
        set_progress(Some(DownloadProgress {
            stage: match variant {
                ModelVariant::Int8 => "Loading Kokoro-82M INT8 onto CPU…".into(),
                ModelVariant::Fp16 => "Loading Kokoro-82M FP16 onto GPU…".into(),
                ModelVariant::Fp32 => "Loading Kokoro-82M onto GPU…".into(),
            },
            bytes_done: 0,
            bytes_total: None,
            percent: 96,
        }));
        let ws_owned = ws.to_path_buf();
        tokio::task::spawn_blocking(move || ensure_engine_loaded(&ws_owned, variant))
            .await
            .map_err(|e| format!("Kokoro load task join: {e}"))??;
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

/// Parses a `.npy` buffer of float32 values into a flat `Vec<f32>`.
/// Loads the model in the background (if downloaded) so the first spoken reply doesn't wait for it.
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

pub(crate) fn parse_npy_f32(data: &[u8]) -> Result<Vec<f32>, String> {
    if data.len() < 10 || &data[..6] != b"\x93NUMPY" {
        return Err("Invalid NPY header".into());
    }
    let major = data[6];
    let (hdr_len, hdr_start) = match major {
        1 => (u16::from_le_bytes([data[8], data[9]]) as usize, 10usize),
        2 | 3 => {
            if data.len() < 12 {
                return Err("Truncated NPY v2 header".into());
            }
            (u32::from_le_bytes([data[8], data[9], data[10], data[11]]) as usize, 12usize)
        }
        _ => return Err(format!("Unsupported NPY version {major}")),
    };
    let body_start = hdr_start + hdr_len;
    if body_start > data.len() {
        return Err("Truncated NPY data".into());
    }
    let raw = &data[body_start..];
    if !raw.len().is_multiple_of(4) {
        return Err("NPY float32 byte length not divisible by 4".into());
    }
    Ok(raw
        .chunks_exact(4)
        .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .collect())
}

fn load_voices_npz(path: &Path) -> Result<HashMap<String, Vec<f32>>, String> {
    let file = std::fs::File::open(path).map_err(|e| format!("Open {}: {e}", path.display()))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| format!("Read voices archive: {e}"))?;
    let mut voices = HashMap::with_capacity(archive.len());
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| format!("Voices entry: {e}"))?;
        let name = entry.name().trim_end_matches(".npy").to_string();
        let mut buf = Vec::with_capacity(entry.size() as usize);
        entry.read_to_end(&mut buf).map_err(|e| format!("Read voice {name}: {e}"))?;
        let floats = parse_npy_f32(&buf)?;
        if floats.len() >= STYLE_DIM {
            voices.insert(name, floats);
        }
    }
    if voices.is_empty() {
        return Err("No voices found in voices-v1.0.bin".into());
    }
    Ok(voices)
}

fn build_session(
    env: &ort::environment::Environment,
    dir: &Path,
    variant: ModelVariant,
    gpu: Option<&GpuAdapter>,
    force_cpu: bool,
) -> Result<(ort::session::Session, &'static str, String), String> {
    let model_path = dir.join(variant.kokoro_file());
    // INT8 quantized models use CPU-optimized ops (DynamicQuantizeLinear/ConvInteger) and run best on CPU.
    let force_cpu = force_cpu || variant == ModelVariant::Int8;
    let cuda_dll = dir.join("onnxruntime_providers_cuda.dll").is_file();

    if !force_cpu && cuda_dll {
        let session = ort::session::Session::builder(env)
            .map_err(|e| format!("ORT session builder: {e}"))?
            .with_memory_pattern(false)
            .map_err(|e| format!("ORT memory_pattern: {e}"))?
            .with_parallel_execution(false)
            .map_err(|e| format!("ORT parallel_execution: {e}"))?
            .with_config_entry("session.use_device_allocator_for_initializers", "1")
            .map_err(|e| format!("ORT config_entry: {e}"))?
            .with_execution_providers([
                ort::ep::CUDA::default().with_device_id(0).build().error_on_failure(),
                ort::ep::CPU::default().with_arena_allocator(false).build(),
            ])
            .map_err(|e| format!("CUDA GPU execution provider failed: {e}"))?
            .commit_from_file(&model_path)
            .map_err(|e| format!("Load Kokoro ONNX (CUDA): {e}"))?;
        let label = gpu.map(|g| g.name.clone()).unwrap_or_else(|| "CUDA GPU".into());
        return Ok((session, "CUDA", label));
    }

    if !force_cpu {
        if let Some(g) = gpu {
            match build_dml_session(env, &model_path, g) {
                Ok(session) => return Ok((session, "DirectML", g.name.clone())),
                Err(e) => eprintln!("[relie] Kokoro: {e}; falling back to CPU"),
            }
        }
    }

    let threads = std::thread::available_parallelism()
        .map(|n| n.get().clamp(2, 8))
        .unwrap_or(4);
    let session = ort::session::Session::builder(env)
        .map_err(|e| format!("ORT session builder: {e}"))?
        .with_intra_threads(threads)
        .map_err(|e| format!("ORT intra_threads: {e}"))?
        .with_execution_providers([ort::ep::CPU::default().with_arena_allocator(false).build()])
        .map_err(|e| format!("ORT CPU execution provider: {e}"))?
        .commit_from_file(&model_path)
        .map_err(|e| format!("Load Kokoro ONNX (CPU): {e}"))?;
    Ok((session, "CPU", "CPU".into()))
}

/// Kokoro on the GPU through DirectML. The stock kokoro-v1.0.onnx fails on DirectML at its depthwise
/// `ConvTranspose` nodes (E_INVALIDARG on the first run), so this loads the rewritten copy from
/// [`kokoro_dml::ensure_dml_model`], then does one short warm-up run so a GPU failure shows up here,
/// at load time, instead of mid-reply.
fn build_dml_session(
    env: &ort::environment::Environment,
    model_path: &Path,
    g: &GpuAdapter,
) -> Result<ort::session::Session, String> {
    let dml_model = super::kokoro_dml::ensure_dml_model(model_path)
        .map_err(|e| format!("prepare DirectML model: {e}"))?;
    let mut session = ort::session::Session::builder(env)
        .map_err(|e| format!("ORT session builder: {e}"))?
        .with_memory_pattern(false)
        .map_err(|e| format!("ORT memory_pattern: {e}"))?
        .with_parallel_execution(false)
        .map_err(|e| format!("ORT parallel_execution: {e}"))?
        .with_config_entry("session.use_device_allocator_for_initializers", "1")
        .map_err(|e| format!("ORT config_entry: {e}"))?
        .with_execution_providers([
            ort::ep::DirectML::default()
                .with_device_id(g.index as i32)
                .build()
                .error_on_failure(),
            ort::ep::CPU::default().with_arena_allocator(false).build(),
        ])
        .map_err(|e| format!("DirectML GPU ({}) execution provider failed: {e}", g.name))?
        .commit_from_file(&dml_model)
        .map_err(|e| format!("Load Kokoro ONNX on {} (DirectML): {e}", g.name))?;
    let warm_tokens = [0i64, 50, 83, 54, 156, 0];
    if let Err(e) = run_kokoro_chunk(&mut session, &warm_tokens, &[0.0; STYLE_DIM], 1.0) {
        // Never release a DirectML session whose run failed: tearing down a faulted execution provider
        // access-violated inside onnxruntime.dll's ReleaseSession and killed the app (Nov 20 crashes).
        std::mem::forget(session);
        return Err(format!("DirectML warm-up on {} failed: {e}", g.name));
    }
    Ok(session)
}

pub(crate) fn ensure_ort_env(dll_path: &Path) -> Result<ort::environment::Environment, String> {
    let env_lock = ORT_ENV.get_or_init(|| Mutex::new(None));
    let mut env_guard = env_lock.lock();
    if env_guard.is_none() {
        let env = ort::init_from(dll_path)
            .map_err(|e| format!("Load onnxruntime.dll failed: {e}"))?
            .with_name("relie-ort")
            .build()
            .map_err(|e| format!("Init ONNX Runtime failed: {e}"))?;
        *env_guard = Some(env);
    }
    Ok(env_guard.as_ref().unwrap().clone())
}

fn ensure_engine_loaded(ws: &Path, variant: ModelVariant) -> Result<(), String> {
    {
        let mut guard = engine_lock().lock();
        if let Some(e) = guard.as_mut().filter(|e| e.variant == variant) {
            e.last_used = Instant::now();
            return Ok(());
        }
    }
    if !is_variant_installed(ws, variant) {
        return Err(format!(
            "Kokoro-82M ({}) is not downloaded yet. Click Download in Settings → Voice.",
            variant.as_str()
        ));
    }
    let dir = model_dir(ws);
    let dll_path = dir.join(ORT_DLL_FILE);

    // Clone the Environment and drop ORT_ENV before acquiring ENGINE so lock order is always leaf-only.
    let env = ensure_ort_env(&dll_path)?;

    let mut guard = engine_lock().lock();
    if guard.as_ref().is_some_and(|e| e.variant == variant) {
        return Ok(());
    }
    // Drop any previously loaded variant before allocating the new session.
    *guard = None;

    let gpu = find_dedicated_gpu();
    let (session, ep_name, gpu_name) = match build_session(&env, &dir, variant, gpu.as_ref(), false) {
        Ok(res) => res,
        Err(_) => build_session(&env, &dir, variant, gpu.as_ref(), true)?,
    };
    let voices = load_voices_npz(&dir.join(VOICES_FILE))?;

    *guard = Some(KokoroEngine {
        session,
        voices,
        gpu_name,
        ep_name,
        variant,
        last_used: Instant::now(),
    });
    set_last_error(None);
    Ok(())
}

/// Drops the engine when nothing used it for `idle`. An open GPU session pins its model in VRAM and
/// keeps a laptop's discrete GPU powered on, and a CPU session holds the loaded model weights and ORT
/// buffers in RAM. The next [`warm`] or synthesis reloads it. A busy engine (lock held by a synthesis)
/// is left alone.
pub fn unload_if_idle(idle: Duration) -> bool {
    let Some(mut guard) = engine_lock().try_lock() else { return false };
    let stale = guard.as_ref().is_some_and(|e| e.last_used.elapsed() >= idle);
    if stale {
        *guard = None;
    }
    stale
}

/// Kokoro v1.0 IPA character -> token ID table (matches `config.json` vocab).
fn vocab_id(c: char) -> Option<i64> {
    let id = match c {
        ';' => 1,
        ':' => 2,
        ',' => 3,
        '.' => 4,
        '!' => 5,
        '?' => 6,
        '—' => 9,
        '…' => 10,
        '"' => 11,
        '(' => 12,
        ')' => 13,
        '“' => 14,
        '”' => 15,
        ' ' => 16,
        '\u{0303}' => 17,
        'ʣ' => 18,
        'ʥ' => 19,
        'ʦ' => 20,
        'ʨ' => 21,
        'ᵝ' => 22,
        'ꭧ' => 23,
        'A' => 24,
        'I' => 25,
        'O' => 31,
        'Q' => 33,
        'S' => 35,
        'T' => 36,
        'W' => 39,
        'Y' => 41,
        'ᵊ' => 42,
        'a' => 43,
        'b' => 44,
        'c' => 45,
        'd' => 46,
        'e' => 47,
        'f' => 48,
        'h' => 50,
        'i' => 51,
        'j' => 52,
        'k' => 53,
        'l' => 54,
        'm' => 55,
        'n' => 56,
        'o' => 57,
        'p' => 58,
        'q' => 59,
        'r' => 60,
        's' => 61,
        't' => 62,
        'u' => 63,
        'v' => 64,
        'w' => 65,
        'x' => 66,
        'y' => 67,
        'z' => 68,
        'ɑ' => 69,
        'ɐ' => 70,
        'ɒ' => 71,
        'æ' => 72,
        'β' => 75,
        'ɔ' => 76,
        'ɕ' => 77,
        'ç' => 78,
        'ɖ' => 80,
        'ð' => 81,
        'ʤ' => 82,
        'ə' => 83,
        'ɚ' => 85,
        'ɛ' => 86,
        'ɜ' => 87,
        'ɟ' => 90,
        'ɡ' => 92,
        'ɥ' => 99,
        'ɨ' => 101,
        'ɪ' => 102,
        'ʝ' => 103,
        'ɯ' => 110,
        'ɰ' => 111,
        'ŋ' => 112,
        'ɳ' => 113,
        'ɲ' => 114,
        'ɴ' => 115,
        'ø' => 116,
        'ɸ' => 118,
        'θ' => 119,
        'œ' => 120,
        'ɹ' => 123,
        'ɾ' => 125,
        'ɻ' => 126,
        'ʁ' => 128,
        'ɽ' => 129,
        'ʂ' => 130,
        'ʃ' => 131,
        'ʈ' => 132,
        'ʧ' => 133,
        'ʊ' => 135,
        'ʋ' => 136,
        'ʌ' => 138,
        'ɣ' => 139,
        'ɤ' => 140,
        'χ' => 142,
        'ʎ' => 143,
        'ʒ' => 147,
        'ʔ' => 148,
        'ˈ' => 156,
        'ˌ' => 157,
        'ː' => 158,
        'ʰ' => 162,
        'ʲ' => 164,
        '↓' => 169,
        '→' => 171,
        '↗' => 172,
        '↘' => 173,
        'ᵻ' => 177,
        _ => return None,
    };
    Some(id)
}

/// Pure-Rust rule-based Spanish-to-IPA phonemizer for Kokoro's vocab.
pub(crate) fn spanish_to_phonemes(text: &str) -> String {
    let chars: Vec<char> = text.to_lowercase().chars().collect();
    let mut out = String::with_capacity(chars.len() * 2);
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        let next2 = chars.get(i + 2).copied();
        let prev = if i > 0 { Some(chars[i - 1]) } else { None };
        match c {
            'a' | 'á' => out.push('a'),
            'e' | 'é' => out.push('e'),
            'i' | 'í' => out.push('i'),
            'o' | 'ó' => out.push('o'),
            'u' | 'ú' | 'ü' => out.push('u'),
            'b' | 'v' => out.push('b'),
            'd' => out.push('d'),
            'f' => out.push('f'),
            'h' => {}
            'j' => out.push('x'),
            'k' => out.push('k'),
            'm' => out.push('m'),
            'n' => out.push('n'),
            'ñ' => out.push('ɲ'),
            'p' => out.push('p'),
            's' => out.push('s'),
            't' => out.push('t'),
            'w' => out.push('w'),
            'x' => {
                out.push('k');
                out.push('s');
            }
            'z' => out.push('s'),
            'c' => {
                if next == Some('h') {
                    out.push('ʧ');
                    i += 1;
                } else if matches!(next, Some('e' | 'é' | 'i' | 'í')) {
                    out.push('s');
                } else {
                    out.push('k');
                }
            }
            'g' => {
                if matches!(next, Some('e' | 'é' | 'i' | 'í')) {
                    out.push('x');
                } else if next == Some('u') && matches!(next2, Some('e' | 'é' | 'i' | 'í')) {
                    out.push('ɡ');
                    i += 1;
                } else {
                    out.push('ɡ');
                }
            }
            'q' => {
                out.push('k');
                if next == Some('u') {
                    i += 1;
                }
            }
            'l' => {
                if next == Some('l') {
                    out.push('ʝ');
                    i += 1;
                } else {
                    out.push('l');
                }
            }
            'r' => {
                if next == Some('r') {
                    out.push('r');
                    i += 1;
                } else if prev.is_none_or(|p| !p.is_alphabetic()) {
                    out.push('r');
                } else {
                    out.push('ɾ');
                }
            }
            'y' => {
                let word_end = next.is_none_or(|n| !n.is_alphabetic());
                let word_start = prev.is_none_or(|p| !p.is_alphabetic());
                if word_start && word_end {
                    out.push('i');
                } else {
                    out.push('ʝ');
                }
            }
            ';' | ':' | ',' | '.' | '!' | '?' | ' ' | '"' | '(' | ')' => out.push(c),
            '\n' | '\r' | '\t' => out.push(' '),
            _ => {}
        }
        i += 1;
    }
    out
}

pub(crate) fn phonemes_to_token_chunks(phonemes: &str) -> Vec<Vec<i64>> {
    let ids: Vec<i64> = phonemes.chars().filter_map(vocab_id).collect();
    if ids.is_empty() {
        return Vec::new();
    }
    let mut chunks = Vec::new();
    let mut start = 0;
    while start < ids.len() {
        let end = (start + MAX_PHONEME_TOKENS).min(ids.len());
        let split_at = if end < ids.len() {
            // Prefer splitting at sentence/clause punctuation or space (token 16).
            ids[start..end]
                .iter()
                .rposition(|&t| matches!(t, 4 | 5 | 6 | 3 | 1 | 2 | 16))
                .map(|rel| start + rel + 1)
                .filter(|&pos| pos > start)
                .unwrap_or(end)
        } else {
            end
        };
        chunks.push(ids[start..split_at].to_vec());
        start = split_at;
    }
    chunks
}

fn default_voice_for_lang(lang: Option<&str>, text: &str) -> &'static str {
    let is_es = lang.is_some_and(|l| l.eq_ignore_ascii_case("es"))
        || (lang.is_none_or(|l| l == "auto") && text.chars().any(|c| matches!(c, 'á' | 'é' | 'í' | 'ó' | 'ú' | 'ñ' | '¿' | '¡')));
    if is_es { "ef_dora" } else { "af_heart" }
}

fn run_kokoro_chunk(
    session: &mut ort::session::Session,
    tokens: &[i64],
    style_slice: &[f32],
    speed: f32,
) -> Result<Vec<f32>, String> {
    let tokens_tensor = ort::value::Tensor::from_array(([1usize, tokens.len()], tokens.to_vec()))
        .map_err(|e| format!("ORT tokens tensor: {e}"))?;
    let style_tensor = ort::value::Tensor::from_array(([1usize, STYLE_DIM], style_slice.to_vec()))
        .map_err(|e| format!("ORT style tensor: {e}"))?;
    let speed_tensor = ort::value::Tensor::from_array(([1usize], vec![speed]))
        .map_err(|e| format!("ORT speed tensor: {e}"))?;

    let outputs = session
        .run(ort::inputs![
            "tokens" => tokens_tensor,
            "style" => style_tensor,
            "speed" => speed_tensor,
        ])
        .map_err(|e| e.to_string())?;

    let (_, audio_slice) = outputs[0]
        .try_extract_tensor::<f32>()
        .map_err(|e| format!("Kokoro audio output: {e}"))?;
    Ok(audio_slice.to_vec())
}

/// Applies a second-order IIR notch (band-stop) filter in place.
fn apply_notch_biquad(samples: &mut [f32], freq_hz: f64, q: f64) {
    let w0 = 2.0 * std::f64::consts::PI * freq_hz / f64::from(SAMPLE_RATE);
    let alpha = w0.sin() / (2.0 * q);
    let cw = w0.cos();
    let a0 = 1.0 + alpha;
    let b0 = 1.0 / a0;
    let b1 = (-2.0 * cw) / a0;
    let b2 = b0;
    let a1 = b1;
    let a2 = (1.0 - alpha) / a0;

    let (mut x1, mut x2, mut y1, mut y2) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
    for s in samples.iter_mut() {
        let x0 = f64::from(*s);
        let y0 = b0 * x0 + b1 * x1 + b2 * x2 - a1 * y1 - a2 * y2;
        x2 = x1;
        x1 = x0;
        y2 = y1;
        y1 = y0;
        *s = y0 as f32;
    }
}

/// Removes the DC offset and the 4800 / 9600 Hz iSTFT hop-5 carrier whine amplified on DirectML.
fn clean_vocoder_artifacts(samples: &mut [f32]) {
    // First-order DC blocker (~19 Hz cutoff at 24 kHz).
    let (mut x1, mut y1) = (0.0f64, 0.0f64);
    for s in samples.iter_mut() {
        let x0 = f64::from(*s);
        let y0 = x0 - x1 + 0.995 * y1;
        x1 = x0;
        y1 = y0;
        *s = y0 as f32;
    }
    // Narrow notches (Q=25) at 24000/5 = 4800 Hz and its 9600 Hz harmonic.
    apply_notch_biquad(samples, 4800.0, 25.0);
    apply_notch_biquad(samples, 9600.0, 25.0);
}

/// Parses a single voice id (`"af_heart"`) or a weighted blend (`"af_heart:0.65,af_bella:0.35"`),
/// returning normalized `(voice_id, weight)` pairs whose weights sum to `1.0`.
fn parse_voice_spec(spec: &str) -> Result<Vec<(&str, f32)>, String> {
    let mut parts = Vec::new();
    for raw in spec.split(',') {
        let item = raw.trim();
        if item.is_empty() {
            return Err(format!("Invalid Kokoro voice spec '{spec}': empty entry"));
        }
        let (id, weight) = match item.split_once(':') {
            Some((name, w_str)) => {
                let name = name.trim();
                let w: f32 = w_str
                    .trim()
                    .parse()
                    .map_err(|_| format!("Invalid Kokoro voice weight in '{item}'"))?;
                if !w.is_finite() || w <= 0.0 {
                    return Err(format!("Kokoro voice weight must be > 0 in '{item}'"));
                }
                (name, w)
            }
            None => (item, 1.0),
        };
        if id.is_empty() {
            return Err(format!("Invalid Kokoro voice spec '{spec}': empty voice name"));
        }
        parts.push((id, weight));
    }
    if parts.is_empty() {
        return Err("Empty Kokoro voice spec".into());
    }
    let total: f32 = parts.iter().map(|(_, w)| *w).sum();
    if !total.is_finite() || total <= 0.0 {
        return Err(format!("Invalid total weight in Kokoro voice spec '{spec}'"));
    }
    for (_, w) in &mut parts {
        *w /= total;
    }
    Ok(parts)
}

/// Builds the 256-dim style vector for each phoneme chunk from a parsed single voice or weighted blend.
fn build_chunk_styles(
    voices: &HashMap<String, Vec<f32>>,
    parsed: &[(&str, f32)],
    chunks: &[Vec<i64>],
) -> Result<Vec<[f32; STYLE_DIM]>, String> {
    let mut resolved: Vec<(&[f32], f32)> = Vec::with_capacity(parsed.len());
    if parsed.len() == 1 {
        let id = parsed[0].0;
        let vec = voices
            .get(id)
            .or_else(|| voices.get("af_heart"))
            .ok_or_else(|| format!("Kokoro voice '{id}' not found"))?;
        resolved.push((vec.as_slice(), 1.0));
    } else {
        for &(id, weight) in parsed {
            let vec = voices
                .get(id)
                .ok_or_else(|| format!("Kokoro voice '{id}' not found"))?;
            resolved.push((vec.as_slice(), weight));
        }
    }

    let mut out = Vec::with_capacity(chunks.len());
    for chunk in chunks {
        let mut style = [0.0f32; STYLE_DIM];
        for &(vec, weight) in &resolved {
            let max_idx = (vec.len() / STYLE_DIM).saturating_sub(1);
            let style_idx = chunk.len().min(max_idx);
            let slice = &vec[style_idx * STYLE_DIM..(style_idx + 1) * STYLE_DIM];
            for (dst, &src) in style.iter_mut().zip(slice.iter()) {
                *dst += src * weight;
            }
        }
        out.push(style);
    }
    Ok(out)
}

/// Synthesizes `text` to 24 kHz mono WAV using Kokoro-82M (GPU with automatic CPU fallback, or INT8 on CPU).
pub async fn synthesize_kokoro_tts(
    ws: &Path,
    text: &str,
    voice: Option<&str>,
    rate: f32,
    lang: Option<&str>,
    preferred_variant: Option<&str>,
) -> Result<Vec<u8>, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("Nothing to speak".into());
    }
    let variant = resolve_variant(ws, preferred_variant);
    let ws = ws.to_path_buf();
    let text = trimmed.to_string();
    let voice = voice.map(str::to_string);
    let lang = lang.map(str::to_string);

    tokio::task::spawn_blocking(move || -> Result<Vec<u8>, String> {
        ensure_engine_loaded(&ws, variant)?;

        let chosen_voice = voice
            .as_deref()
            .filter(|v| !v.is_empty() && *v != "auto")
            .unwrap_or_else(|| default_voice_for_lang(lang.as_deref(), &text));
        let parsed_voice = parse_voice_spec(chosen_voice)?;
        let primary_voice = parsed_voice
            .iter()
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(id, _)| *id)
            .unwrap_or(chosen_voice);

        let use_es = lang.as_deref().is_some_and(|l| l.eq_ignore_ascii_case("es"))
            || primary_voice.starts_with("e");
        let spoken_text = super::tts_norm::normalize_tts_text(&text, use_es);
        let phonemes = if use_es {
            spanish_to_phonemes(&spoken_text)
        } else {
            voice_g2p::english_to_phonemes(&spoken_text).map_err(|e| format!("Kokoro G2P failed: {e}"))?
        };

        let chunks = phonemes_to_token_chunks(&phonemes);
        if chunks.is_empty() {
            return Err("Kokoro produced no speakable phonemes".into());
        }

        let speed = rate.clamp(0.5, 2.0);
        let mut guard = engine_lock().lock();
        let engine = guard.as_mut().ok_or_else(|| "Kokoro engine not loaded".to_string())?;
        engine.last_used = Instant::now();
        let chunk_styles = build_chunk_styles(&engine.voices, &parsed_voice, &chunks)?;

        let mut all_samples: Vec<f32> = Vec::new();
        for (chunk, style_slice) in chunks.into_iter().zip(chunk_styles.iter()) {
            let mut tokens = Vec::with_capacity(chunk.len() + 2);
            tokens.push(0i64);
            tokens.extend_from_slice(&chunk);
            tokens.push(0i64);

            let samples = match run_kokoro_chunk(&mut engine.session, &tokens, style_slice, speed) {
                Ok(s) => s,
                Err(gpu_err) if engine.ep_name != "CPU" => {
                    // A GPU run failed: fall back transparently to CPU ONNX Runtime so local Kokoro keeps working.
                    let dir = model_dir(&ws);
                    let env = ensure_ort_env(&dir.join(ORT_DLL_FILE))?;
                    let (cpu_session, ep_name, gpu_name) = build_session(&env, &dir, engine.variant, None, true)
                        .map_err(|cpu_err| format!("Kokoro GPU ({gpu_err}) and CPU fallback ({cpu_err}) failed"))?;
                    // Never release a GPU session whose run just failed: tearing down a faulted execution
                    // provider can access-violate inside onnxruntime.dll and kill the process. Leaking it
                    // happens at most once per process (the engine stays on CPU afterwards).
                    std::mem::forget(std::mem::replace(&mut engine.session, cpu_session));
                    engine.ep_name = ep_name;
                    engine.gpu_name = gpu_name;
                    run_kokoro_chunk(&mut engine.session, &tokens, style_slice, speed)
                        .map_err(|e| format!("Kokoro CPU inference: {e}"))?
                }
                Err(e) => return Err(format!("Kokoro inference ({} / {}): {e}", engine.gpu_name, engine.ep_name)),
            };
            all_samples.extend_from_slice(&samples);
        }

        clean_vocoder_artifacts(&mut all_samples);

        let mut pcm16 = Vec::with_capacity(all_samples.len() * 2);
        for s in all_samples {
            let v = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
            pcm16.extend_from_slice(&v.to_le_bytes());
        }
        Ok(crate::infra::voice::wav_from_pcm16(&pcm16, SAMPLE_RATE))
    })
    .await
    .map_err(|e| format!("Kokoro task join: {e}"))?
    .map_err(|e| {
        set_last_error(Some(e.clone()));
        e
    })
}

#[cfg(test)]
pub(crate) fn ensure_engine_loaded_for_test(ws: &Path) {
    let v = resolve_variant(ws, None);
    ensure_engine_loaded(ws, v).unwrap();
    let ep = engine_lock().lock().as_ref().map(|e| e.ep_name);
    println!("kokoro {} on {ep:?}", v.as_str());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dxgi_finds_gpu_and_g2p_works() {
        let gpu = find_dedicated_gpu();
        // Headless CI VMs (e.g. GitHub Actions `windows-latest`) only expose Microsoft Basic Render Driver.
        if std::env::var_os("CI").is_none() {
            assert!(gpu.is_some(), "Expected at least one hardware GPU adapter");
        }

        let en = voice_g2p::english_to_phonemes("Hello world, Relie is ready.").unwrap();
        assert!(!en.is_empty());
        let chunks = phonemes_to_token_chunks(&en);
        assert_eq!(chunks.len(), 1);
        assert!(chunks[0].len() <= MAX_PHONEME_TOKENS);

        let es = spanish_to_phonemes("Hola mundo, ¿cómo estás hoy? Niño, perro, queso.");
        assert!(es.contains('ɲ'));
        assert!(es.contains('r'));
        assert!(!phonemes_to_token_chunks(&es).is_empty());
    }

    #[test]
    fn parses_npy_v1_f32() {
        let hdr = b"{'descr': '<f4', 'fortran_order': False, 'shape': (2,), }\n";
        let mut buf = Vec::from(&b"\x93NUMPY\x01\x00"[..]);
        buf.extend_from_slice(&(hdr.len() as u16).to_le_bytes());
        buf.extend_from_slice(hdr);
        buf.extend_from_slice(&1.5f32.to_le_bytes());
        buf.extend_from_slice(&(-2.25f32).to_le_bytes());
        assert_eq!(parse_npy_f32(&buf).unwrap(), vec![1.5, -2.25]);
    }

    #[test]
    fn model_variant_parsing() {
        assert_eq!(ModelVariant::from_str_opt(Some("int8")), Some(ModelVariant::Int8));
        assert_eq!(ModelVariant::from_str_opt(Some("fp16")), Some(ModelVariant::Fp16));
        assert_eq!(ModelVariant::from_str_opt(Some("FP16")), Some(ModelVariant::Fp16));
        assert_eq!(ModelVariant::from_str_opt(Some("FP32")), Some(ModelVariant::Fp32));
        assert_eq!(ModelVariant::from_str_opt(Some("auto")), None);
        assert_eq!(ModelVariant::from_str_opt(None), None);
        assert_eq!(ModelVariant::Fp16.as_str(), "fp16");
        assert_eq!(ModelVariant::Fp16.kokoro_file(), "kokoro-v1.0.fp16.onnx");
        assert_eq!(
            ModelVariant::Fp16.kokoro_url(),
            "https://github.com/thewh1teagle/kokoro-onnx/releases/download/model-files-v1.0/kokoro-v1.0.fp16.onnx"
        );
    }

    #[test]
    fn fp16_variant_install_and_status() {
        let ws = std::env::temp_dir().join(format!("relie-kokoro-fp16-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        let mdir = model_dir(&ws);
        std::fs::create_dir_all(&mdir).unwrap();
        std::fs::write(mdir.join(VOICES_FILE), b"v").unwrap();
        std::fs::write(mdir.join(ORT_DLL_FILE), b"o").unwrap();

        assert!(!is_variant_installed(&ws, ModelVariant::Fp16));
        assert!(!is_installed(&ws));

        std::fs::write(mdir.join(MODEL_FP16_FILE), b"fp16").unwrap();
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
        if find_dedicated_gpu().is_some() {
            assert_eq!(recommended_variant(), ModelVariant::Fp16);
            assert_eq!(st["recommendedVariant"], "fp16");
        }
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[test]
    fn clean_vocoder_artifacts_removes_whine_and_preserves_speech() {
        let n = 24_000;
        let tau = std::f64::consts::TAU;
        let sr = f64::from(SAMPLE_RATE);
        // 440 Hz speech-band tone + DC offset + 4800 Hz & 9600 Hz whine.
        let mut buf: Vec<f32> = (0..n)
            .map(|i| {
                let t = i as f64 / sr;
                (0.2 * (tau * 440.0 * t).sin() - 0.01 + 0.05 * (tau * 4800.0 * t).sin() + 0.05 * (tau * 9600.0 * t).sin())
                    as f32
            })
            .collect();
        clean_vocoder_artifacts(&mut buf);

        // Measure steady-state tail (second half) via single-bin DFT.
        let tail = &buf[n / 2..];
        let amp = |freq: f64| -> f64 {
            let (mut re, mut im) = (0.0f64, 0.0f64);
            for (k, &s) in tail.iter().enumerate() {
                let ph = tau * freq * k as f64 / sr;
                re += f64::from(s) * ph.cos();
                im -= f64::from(s) * ph.sin();
            }
            2.0 * re.hypot(im) / tail.len() as f64
        };
        let dc = (tail.iter().map(|&s| f64::from(s)).sum::<f64>() / tail.len() as f64).abs();
        assert!(dc < 1e-4, "expected DC removed, got {dc}");
        assert!(amp(4800.0) < 1e-4, "expected 4800 Hz notched, got {}", amp(4800.0));
        assert!(amp(9600.0) < 1e-4, "expected 9600 Hz notched, got {}", amp(9600.0));
        assert!((amp(440.0) - 0.2).abs() < 0.005, "expected 440 Hz preserved, got {}", amp(440.0));
    }

    #[test]
    fn parses_voice_blend_specs_and_normalizes_weights() {
        let single = parse_voice_spec("af_heart").unwrap();
        assert_eq!(single, vec![("af_heart", 1.0)]);

        let weighted = parse_voice_spec(" af_heart : 0.65 , af_bella : 0.35 ").unwrap();
        assert_eq!(weighted.len(), 2);
        assert_eq!(weighted[0].0, "af_heart");
        assert_eq!(weighted[1].0, "af_bella");
        assert!((weighted[0].1 - 0.65).abs() < 1e-6);
        assert!((weighted[1].1 - 0.35).abs() < 1e-6);

        let unnormalized = parse_voice_spec("af_heart:2,af_bella:1,af_nicole:1").unwrap();
        assert!((unnormalized[0].1 - 0.5).abs() < 1e-6);
        assert!((unnormalized[1].1 - 0.25).abs() < 1e-6);
        assert!((unnormalized[2].1 - 0.25).abs() < 1e-6);

        let equal = parse_voice_spec("af_heart,af_bella").unwrap();
        assert!((equal[0].1 - 0.5).abs() < 1e-6);
        assert!((equal[1].1 - 0.5).abs() < 1e-6);

        assert!(parse_voice_spec("").is_err());
        assert!(parse_voice_spec("af_heart:0").is_err());
        assert!(parse_voice_spec("af_heart:-0.5,af_bella:1").is_err());
        assert!(parse_voice_spec("af_heart:abc").is_err());
        assert!(parse_voice_spec("af_heart:0.5,").is_err());
    }

    #[test]
    fn builds_weighted_blended_style_slices() {
        let mut voices = HashMap::new();
        voices.insert("v1".to_string(), vec![1.0; STYLE_DIM * 3]);
        let mut v2 = vec![0.0; STYLE_DIM * 2];
        v2[STYLE_DIM..STYLE_DIM * 2].fill(3.0);
        voices.insert("v2".to_string(), v2);

        let parsed = parse_voice_spec("v1:0.75,v2:0.25").unwrap();
        let chunks = vec![vec![1, 2], vec![1]];
        let styles = build_chunk_styles(&voices, &parsed, &chunks).unwrap();
        assert_eq!(styles.len(), 2);
        // Chunk 0 has len 2 -> v1[2] = 1.0, v2 clamped to max_idx=1 -> 3.0; 0.75*1 + 0.25*3 = 1.5
        assert!((styles[0][0] - 1.5).abs() < 1e-6);
        assert!((styles[0][STYLE_DIM - 1] - 1.5).abs() < 1e-6);
        // Chunk 1 has len 1 -> v1[1] = 1.0, v2[1] = 3.0; 1.5
        assert!((styles[1][0] - 1.5).abs() < 1e-6);

        let missing = parse_voice_spec("v1:0.5,missing:0.5").unwrap();
        assert!(build_chunk_styles(&voices, &missing, &chunks).is_err());
    }

    #[tokio::test]
    #[ignore]
    async fn live_synthesizes_wav_from_workspace_models() {
        let Ok(ws_dir) = std::env::var("RELIE_WORKSPACE") else {
            return;
        };
        let ws = Path::new(&ws_dir);
        if !is_installed(ws) {
            return;
        }
        let t0 = std::time::Instant::now();
        let (r1, r2) = tokio::join!(
            synthesize_kokoro_tts(ws, "Hello, testing Kokoro text to speech.", None, 1.0, Some("en"), None),
            synthesize_kokoro_tts(ws, "Parallel sentence should not deadlock.", None, 1.0, Some("en"), None),
        );
        let wav = r1.expect("Kokoro synthesis 1 should succeed");
        let wav_par = r2.expect("Kokoro parallel synthesis 2 should succeed");
        assert!(wav_par.starts_with(b"RIFF"));
        let elapsed1 = t0.elapsed();
        assert!(wav.starts_with(b"RIFF"));
        assert!(wav.len() > 10_000, "Expected non-trivial WAV, got {} bytes", wav.len());

        let t1 = std::time::Instant::now();
        let wav2 = synthesize_kokoro_tts(ws, "Second sentence should reuse the loaded session.", None, 1.0, Some("en"), None)
            .await
            .expect("Second Kokoro synthesis should succeed");
        let elapsed2 = t1.elapsed();
        assert!(wav2.starts_with(b"RIFF"));
        let st = status(ws, None);
        eprintln!(
            "Kokoro live test: first={:?} ({} bytes), second={:?} ({} bytes), ep={}",
            elapsed1,
            wav.len(),
            elapsed2,
            wav2.len(),
            st["executionProvider"]
        );
        if find_dedicated_gpu().is_some() {
            assert_eq!(st["executionProvider"], "DirectML", "Kokoro must run on the dedicated GPU");
        }
    }

    #[tokio::test]
    #[ignore]
    async fn live_fp16_synthesizes_wav_without_nan() {
        let Ok(ws_dir) = std::env::var("RELIE_WORKSPACE").or_else(|_| std::env::var("RELIE_WS")) else {
            eprintln!("Set RELIE_WORKSPACE or RELIE_WS; skipping");
            return;
        };
        let ws = Path::new(&ws_dir);
        if !is_variant_installed(ws, ModelVariant::Fp16) {
            install(ws, Some("fp16"))
                .await
                .expect("Kokoro FP16 install should succeed");
        }
        let t0 = std::time::Instant::now();
        let wav = synthesize_kokoro_tts(
            ws,
            "Hello, testing Kokoro FP16 text to speech.",
            None,
            1.0,
            Some("en"),
            Some("fp16"),
        )
        .await
        .expect("Kokoro FP16 synthesis should succeed");
        let elapsed = t0.elapsed();
        assert!(wav.starts_with(b"RIFF"), "Expected RIFF WAV header");
        assert!(wav.len() > 10_000, "Expected non-trivial WAV, got {} bytes", wav.len());
        let pcm = &wav[44..];
        let mut peak: i32 = 0;
        let mut sum_sq: f64 = 0.0;
        let count = pcm.len() / 2;
        for chunk in pcm.chunks_exact(2) {
            let s = i16::from_le_bytes([chunk[0], chunk[1]]) as i32;
            peak = peak.max(s.abs());
            sum_sq += (s as f64) * (s as f64);
        }
        let rms = (sum_sq / count.max(1) as f64).sqrt();
        let st = status(ws, Some("fp16"));
        eprintln!(
            "Kokoro FP16 live test: {:?}, {} bytes, peak={}, rms={:.1}, ep={}, loadedVariant={}",
            elapsed,
            wav.len(),
            peak,
            rms,
            st["executionProvider"],
            st["loadedVariant"]
        );
        assert!(peak > 500, "Kokoro FP16 output appears silent/NaN-collapsed (peak={peak})");
        assert!(rms > 50.0, "Kokoro FP16 output RMS too low (rms={rms:.1})");
        if find_dedicated_gpu().is_some() {
            assert_eq!(st["executionProvider"], "DirectML", "Kokoro FP16 must run on DirectML");
        }
        assert_eq!(st["loadedVariant"], "fp16");
    }

    fn build_test_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut cursor = std::io::Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut cursor);
            let options = zip::write::SimpleFileOptions::default();
            for (name, data) in entries {
                writer.start_file(*name, options).unwrap();
                writer.write_all(data).unwrap();
            }
            writer.finish().unwrap();
        }
        cursor.into_inner()
    }

    #[test]
    fn verify_sha256_accepts_matching_hex_and_rejects_mismatch() {
        // SHA-256("abc") = ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad
        let expected = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert!(verify_sha256(b"abc", expected).is_ok());
        assert!(verify_sha256(b"abc", &expected.to_uppercase()).is_ok());
        assert!(verify_sha256(b"abc", &format!("  {expected}  ")).is_ok());

        let err = verify_sha256(b"abcd", expected).unwrap_err();
        assert!(err.contains("SHA-256 mismatch"), "unexpected error: {err}");
    }

    #[test]
    fn extract_verified_ort_dll_rejects_path_traversal() {
        let payload = b"fake-dll";
        let expected = "2468b44c9a2e98bb997f2cf6c4c63c9be14d43a210f31932e59429c8fd614896";
        let zip_with_dotdot_dll = build_test_zip(&[("../runtimes/win-x64/native/onnxruntime.dll", payload)]);
        let err = extract_verified_ort_dll(&zip_with_dotdot_dll, expected).unwrap_err();
        assert!(err.contains("Unsafe zip entry path"), "unexpected error: {err}");

        let zip_with_other_dotdot = build_test_zip(&[
            ("foo/../bar.txt", b"x"),
            ("runtimes/win-x64/native/onnxruntime.dll", payload),
        ]);
        let err2 = extract_verified_ort_dll(&zip_with_other_dotdot, expected).unwrap_err();
        assert!(err2.contains("Unsafe zip entry path"), "unexpected error: {err2}");
    }

    #[test]
    fn extract_verified_ort_dll_verifies_hash_and_extracts_valid_entry() {
        let payload = b"abc";
        let sha_abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let valid_zip = build_test_zip(&[
            ("lib/net8.0/readme.txt", b"hello"),
            ("runtimes/win-x64/native/onnxruntime.dll", payload),
        ]);

        let extracted = extract_verified_ort_dll(&valid_zip, sha_abc).unwrap();
        assert_eq!(extracted, payload);

        let err = extract_verified_ort_dll(&valid_zip, ORT_DML_WIN_X64_SHA256).unwrap_err();
        assert!(err.contains("SHA-256 mismatch"), "unexpected error: {err}");
    }

    #[test]
    fn extract_verified_ort_dll_errors_when_missing() {
        let zip = build_test_zip(&[("runtimes/linux-x64/native/libonnxruntime.so", b"elf")]);
        let err = extract_verified_ort_dll(&zip, ORT_DML_WIN_X64_SHA256).unwrap_err();
        assert!(err.contains("not found"), "unexpected error: {err}");
    }
}
