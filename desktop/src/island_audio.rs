//! Native Windows audio for the GPUI island: queued TTS playback (`rodio`) and
//! `Ctrl+D` microphone dictation (`cpal` -> 16 kHz mono PCM -> `/api/transcribe`).

use async_channel::Sender;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use island_gpui::{IslandCommand, VoicePhase};
use rodio::{Decoder, OutputStream, Sink};
use serde_json::Value;
use std::io::Cursor;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const TOKEN_HEADER: &str = "x-relie-token";

/// Ordered, non-blocking client for `/api/voice/duck` so rapid duck/unduck edges
/// never race over independent HTTP requests.
#[derive(Clone)]
pub struct AudioDucker {
    tx: tokio::sync::mpsc::UnboundedSender<bool>,
}

impl AudioDucker {
    pub fn new(port: u16, token: String) -> Self {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<bool>();
        tauri::async_runtime::spawn(async move {
            let http = reqwest::Client::new();
            let url = format!("http://127.0.0.1:{port}/api/voice/duck");
            while let Some(active) = rx.recv().await {
                let _ = http
                    .post(&url)
                    .header(TOKEN_HEADER, &token)
                    .json(&serde_json::json!({ "active": active }))
                    .send()
                    .await;
            }
        });
        Self { tx }
    }

    pub fn set_ducked(&self, active: bool) {
        let _ = self.tx.send(active);
    }
}

enum TtsCmd {
    Play(Vec<u8>),
    Stop,
}

/// Queued, interruptible TTS player backed by a dedicated `rodio` thread and an ordered
/// HTTP fetcher task so sentences speak sequentially without blocking the bridge.
#[derive(Clone)]
pub struct TtsPlayer {
    audio_tx: mpsc::Sender<TtsCmd>,
    text_tx: tokio::sync::mpsc::UnboundedSender<(u64, String)>,
    generation: Arc<AtomicU64>,
}

impl TtsPlayer {
    pub fn new(port: u16, token: String, island_tx: Sender<IslandCommand>) -> Self {
        let (audio_tx, audio_rx) = mpsc::channel::<TtsCmd>();
        let tts_island_tx = island_tx.clone();
        let ducker = AudioDucker::new(port, token.clone());
        std::thread::Builder::new()
            .name("relie-island-tts".into())
            .spawn(move || run_tts_thread(audio_rx, tts_island_tx, ducker))
            .ok();

        let (text_tx, mut text_rx) = tokio::sync::mpsc::unbounded_channel::<(u64, String)>();
        let generation = Arc::new(AtomicU64::new(0));
        let gen_ref = generation.clone();
        let audio_tx_clone = audio_tx.clone();

        tauri::async_runtime::spawn(async move {
            let http = reqwest::Client::new();
            let url = format!("http://127.0.0.1:{port}/api/voice/speak");
            while let Some((gen_id, sentence)) = text_rx.recv().await {
                if gen_id != gen_ref.load(Ordering::Acquire) {
                    continue;
                }
                let res = http
                    .post(&url)
                    .header(TOKEN_HEADER, &token)
                    .json(&serde_json::json!({
                        "text": sentence,
                        "provider": "auto",
                    }))
                    .send()
                    .await;
                if gen_id != gen_ref.load(Ordering::Acquire) {
                    continue;
                }
                match res {
                    Ok(resp) if resp.status().is_success() => {
                        if let Ok(bytes) = resp.bytes().await {
                            if !bytes.is_empty() && gen_id == gen_ref.load(Ordering::Acquire) {
                                let _ = audio_tx_clone.send(TtsCmd::Play(bytes.to_vec()));
                            }
                        }
                    }
                    Ok(resp) => {
                        let status = resp.status();
                        let body = resp.text().await.unwrap_or_default();
                        eprintln!("[island-audio] /api/voice/speak {status}: {}", body.trim());
                    }
                    Err(e) => {
                        eprintln!("[island-audio] /api/voice/speak request error: {e}");
                    }
                }
            }
        });

        Self {
            audio_tx,
            text_tx,
            generation,
        }
    }

    /// Returns the current generation token; pass it to [`Self::speak`] so a later [`Self::stop`]
    /// cancels any in-flight sentence fetches from an older turn.
    pub fn current_generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    pub fn speak(&self, gen_id: u64, sentence: String) {
        let trimmed = sentence.trim();
        if trimmed.is_empty() || gen_id != self.generation.load(Ordering::Acquire) {
            return;
        }
        let _ = self.text_tx.send((gen_id, trimmed.to_string()));
    }

    pub fn stop(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
        let _ = self.audio_tx.send(TtsCmd::Stop);
    }
}

fn update_speaking(
    speaking: &mut bool,
    next: bool,
    island_tx: &Sender<IslandCommand>,
    ducker: &AudioDucker,
) {
    if *speaking != next {
        *speaking = next;
        let _ = island_tx.try_send(IslandCommand::SetSpeaking(next));
        ducker.set_ducked(next);
    }
}

fn run_tts_thread(
    rx: mpsc::Receiver<TtsCmd>,
    island_tx: Sender<IslandCommand>,
    ducker: AudioDucker,
) {
    let mut output: Option<(OutputStream, Sink)> = None;
    let mut speaking = false;

    loop {
        let msg = if speaking {
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(cmd) => Some(cmd),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        } else {
            match rx.recv() {
                Ok(cmd) => Some(cmd),
                Err(_) => break,
            }
        };

        if let Some(cmd) = msg {
            match cmd {
                TtsCmd::Play(bytes) => {
                    if output.is_none() {
                        if let Ok((stream, handle)) = OutputStream::try_default() {
                            if let Ok(sink) = Sink::try_new(&handle) {
                                output = Some((stream, sink));
                            }
                        }
                    }
                    if let Some((_, sink)) = &output {
                        if let Ok(source) = Decoder::new(Cursor::new(bytes)) {
                            sink.append(source);
                            update_speaking(&mut speaking, true, &island_tx, &ducker);
                        }
                    }
                }
                TtsCmd::Stop => {
                    if let Some((stream, sink)) = output.take() {
                        sink.stop();
                        drop(sink);
                        drop(stream);
                    }
                    update_speaking(&mut speaking, false, &island_tx, &ducker);
                }
            }
        }

        if speaking {
            let done = output.as_ref().is_none_or(|(_, sink)| sink.empty());
            if done {
                output = None;
                update_speaking(&mut speaking, false, &island_tx, &ducker);
            }
        }
    }

    update_speaking(&mut speaking, false, &island_tx, &ducker);
}

pub struct ActiveRecording {
    stop_flag: Arc<AtomicBool>,
    handle: JoinHandle<(Vec<f32>, u32)>,
}

/// Toggles `Ctrl+D` microphone dictation for Point & Ask.
pub struct DictationRecorder {
    port: u16,
    token: String,
    island_tx: Sender<IslandCommand>,
    ducker: AudioDucker,
    active: Mutex<Option<ActiveRecording>>,
    transcribing: Arc<AtomicBool>,
}

impl DictationRecorder {
    pub fn new(port: u16, token: String, island_tx: Sender<IslandCommand>) -> Self {
        let ducker = AudioDucker::new(port, token.clone());
        Self {
            port,
            token,
            island_tx,
            ducker,
            active: Mutex::new(None),
            transcribing: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn toggle(&self, tts: &TtsPlayer) {
        if self.transcribing.load(Ordering::Acquire) {
            return;
        }
        let existing = self.active.lock().ok().and_then(|mut g| g.take());
        if let Some(rec) = existing {
            self.finish_recording(rec);
        } else {
            self.start(tts);
        }
    }

    pub fn start(&self, tts: &TtsPlayer) -> bool {
        if self.transcribing.load(Ordering::Acquire) {
            return false;
        }
        if self.active.lock().map(|g| g.is_some()).unwrap_or(false) {
            return false;
        }
        tts.stop();
        self.start_recording()
    }

    /// Hold-to-talk release: stops and transcribes only if a recording is live (never starts one).
    pub fn stop(&self) {
        if let Some(rec) = self.take_active() {
            self.finish_recording(rec);
        }
    }

    pub fn take_active(&self) -> Option<ActiveRecording> {
        self.active.lock().ok().and_then(|mut g| g.take())
    }

    pub fn is_recording(&self) -> bool {
        self.active.lock().map(|g| g.is_some()).unwrap_or(false)
    }

    pub fn cancel(&self) {
        if let Some(rec) = self.take_active() {
            rec.stop_flag.store(true, Ordering::Release);
            let _ = rec.handle.join();
            self.set_ducked(false);
        }
    }

    fn start_recording(&self) -> bool {
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_clone = stop_flag.clone();
        let tx = self.island_tx.clone();

        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
        let handle = std::thread::Builder::new()
            .name("relie-island-mic".into())
            .spawn(move || capture_mic_loop(stop_clone, tx, ready_tx))
            .ok();

        let Some(handle) = handle else { return false };
        match ready_rx.recv_timeout(Duration::from_secs(2)) {
            Ok(Ok(())) => {
                if let Ok(mut g) = self.active.lock() {
                    *g = Some(ActiveRecording { stop_flag, handle });
                }
                let _ = self.island_tx.try_send(IslandCommand::SetPhase(VoicePhase::Listening));
                self.set_ducked(true);
                true
            }
            Ok(Err(e)) => {
                eprintln!("[island-audio] mic start failed: {e}");
                let _ = handle.join();
                false
            }
            Err(_) => {
                stop_flag.store(true, Ordering::Release);
                let _ = handle.join();
                false
            }
        }
    }

    fn finish_recording(&self, rec: ActiveRecording) {
        self.transcribing.store(true, Ordering::Release);
        let port = self.port;
        let token = self.token.clone();
        let island_tx = self.island_tx.clone();
        let transcribing = self.transcribing.clone();
        self.set_ducked(false);
        let _ = island_tx.try_send(IslandCommand::SetPhase(VoicePhase::Thinking));

        tauri::async_runtime::spawn(async move {
            let (samples, sample_rate) = collect_recording(rec).await;
            let resampled = if !samples.is_empty() && sample_rate > 0 {
                resample_to_16k(&samples, sample_rate)
            } else {
                Vec::new()
            };
            if let Some(text) = transcribe_16k(port, &token, &resampled).await {
                let _ = island_tx.try_send(IslandCommand::SetPointAskQuestion(text));
            }
            let _ = island_tx.try_send(IslandCommand::SetPhase(VoicePhase::PointAsk));
            transcribing.store(false, Ordering::Release);
        });
    }

    pub fn set_ducked(&self, active: bool) {
        self.ducker.set_ducked(active);
    }
}

pub async fn collect_recording(rec: ActiveRecording) -> (Vec<f32>, u32) {
    tauri::async_runtime::spawn_blocking(move || {
        rec.stop_flag.store(true, Ordering::Release);
        rec.handle.join().unwrap_or_default()
    })
    .await
    .unwrap_or_default()
}

pub fn resample_to_16k_public(samples: &[f32], src_rate: u32) -> Vec<f32> {
    if samples.is_empty() || src_rate == 0 {
        return Vec::new();
    }
    resample_to_16k(samples, src_rate)
}

pub async fn transcribe_16k(port: u16, token: &str, samples_16k: &[f32]) -> Option<String> {
    if samples_16k.is_empty() {
        return None;
    }
    let pcm = to_pcm16(samples_16k);
    let http = reqwest::Client::new();
    let url = format!("http://127.0.0.1:{port}/api/transcribe");
    let resp = http
        .post(&url)
        .header(TOKEN_HEADER, token)
        .header("content-type", "application/octet-stream")
        .body(pcm)
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let val = resp.json::<Value>().await.ok()?;
    let text = val.get("text").and_then(Value::as_str)?.trim();
    if text.is_empty() {
        None
    } else {
        Some(text.to_string())
    }
}

fn capture_mic_loop(
    stop: Arc<AtomicBool>,
    island_tx: Sender<IslandCommand>,
    ready: mpsc::Sender<Result<(), String>>,
) -> (Vec<f32>, u32) {
    let host = cpal::default_host();
    let Some(device) = host.default_input_device() else {
        let _ = ready.send(Err("no default input device".into()));
        return (Vec::new(), 0);
    };
    let config = match device.default_input_config() {
        Ok(c) => c,
        Err(e) => {
            let _ = ready.send(Err(e.to_string()));
            return (Vec::new(), 0);
        }
    };

    let sample_rate = config.sample_rate().0;
    let channels = config.channels().max(1) as usize;
    let samples = Arc::new(Mutex::new(Vec::<f32>::new()));
    let samples_cb = samples.clone();
    let last_level = Arc::new(Mutex::new(Instant::now()));

    let err_fn = |err| eprintln!("[island-audio] mic stream error: {err}");

    let push_mono = move |mono: Vec<f32>| {
        if mono.is_empty() {
            return;
        }
        let sum_sq: f32 = mono.iter().map(|s| s * s).sum();
        let rms = (sum_sq / mono.len() as f32).sqrt();
        let level = (rms * 5.0).clamp(0.0, 1.0);
        if let Ok(mut guard) = samples_cb.lock() {
            guard.extend_from_slice(&mono);
        }
        if let Ok(mut t) = last_level.lock() {
            if t.elapsed() >= Duration::from_millis(60) {
                *t = Instant::now();
                let _ = island_tx.try_send(IslandCommand::SetLevel(level));
            }
        }
    };

    let stream = match config.sample_format() {
        cpal::SampleFormat::F32 => device.build_input_stream(
            &config.into(),
            move |data: &[f32], _| {
                let mono: Vec<f32> = data
                    .chunks(channels)
                    .map(|frame| frame.iter().sum::<f32>() / channels as f32)
                    .collect();
                push_mono(mono);
            },
            err_fn,
            None,
        ),
        cpal::SampleFormat::I16 => device.build_input_stream(
            &config.into(),
            move |data: &[i16], _| {
                let mono: Vec<f32> = data
                    .chunks(channels)
                    .map(|frame| {
                        frame.iter().map(|&s| s as f32 / 32768.0).sum::<f32>() / channels as f32
                    })
                    .collect();
                push_mono(mono);
            },
            err_fn,
            None,
        ),
        cpal::SampleFormat::U16 => device.build_input_stream(
            &config.into(),
            move |data: &[u16], _| {
                let mono: Vec<f32> = data
                    .chunks(channels)
                    .map(|frame| {
                        frame
                            .iter()
                            .map(|&s| (s as f32 - 32768.0) / 32768.0)
                            .sum::<f32>()
                            / channels as f32
                    })
                    .collect();
                push_mono(mono);
            },
            err_fn,
            None,
        ),
        other => {
            let _ = ready.send(Err(format!("unsupported sample format: {other:?}")));
            return (Vec::new(), 0);
        }
    };

    let stream = match stream {
        Ok(s) => s,
        Err(e) => {
            let _ = ready.send(Err(e.to_string()));
            return (Vec::new(), 0);
        }
    };
    if let Err(e) = stream.play() {
        let _ = ready.send(Err(e.to_string()));
        return (Vec::new(), 0);
    }

    let _ = ready.send(Ok(()));
    while !stop.load(Ordering::Acquire) {
        std::thread::sleep(Duration::from_millis(25));
    }
    drop(stream);

    let out = samples.lock().map(|mut g| std::mem::take(&mut *g)).unwrap_or_default();
    (out, sample_rate)
}

/// Linearly resamples mono audio from `from_rate` Hz to 16,000 Hz (matching `ui/lib/voice.ts`).
pub fn resample_to_16k(samples: &[f32], from_rate: u32) -> Vec<f32> {
    if samples.is_empty() || from_rate == 0 || from_rate == 16_000 {
        return samples.to_vec();
    }
    let ratio = from_rate as f64 / 16_000.0;
    let out_len = ((samples.len() as f64 / ratio).round() as usize).max(1);
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let pos = i as f64 * ratio;
        let i0 = pos.floor() as usize;
        let i1 = (i0 + 1).min(samples.len() - 1);
        let frac = (pos - i0 as f64) as f32;
        out.push(samples[i0] * (1.0 - frac) + samples[i1] * frac);
    }
    out
}

/// Converts float samples in `[-1.0, 1.0]` to 16-bit little-endian PCM bytes.
pub fn to_pcm16(samples: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(samples.len() * 2);
    for &s in samples {
        let clamped = s.clamp(-1.0, 1.0);
        let v = (clamped * 32767.0).round() as i16;
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resamples_48k_to_16k_and_encodes_pcm16() {
        let src = vec![0.0, 0.25, 0.5, 0.75, 1.0, 0.5];
        let resampled = resample_to_16k(&src, 48_000);
        assert_eq!(resampled.len(), 2);
        assert!((resampled[0] - 0.0).abs() < 1e-6);
        assert!((resampled[1] - 0.75).abs() < 1e-6);

        let pcm = to_pcm16(&[0.0, 1.0, -1.0, 2.0]);
        assert_eq!(pcm.len(), 8);
        assert_eq!(i16::from_le_bytes([pcm[0], pcm[1]]), 0);
        assert_eq!(i16::from_le_bytes([pcm[2], pcm[3]]), 32767);
        assert_eq!(i16::from_le_bytes([pcm[4], pcm[5]]), -32767);
        assert_eq!(i16::from_le_bytes([pcm[6], pcm[7]]), 32767);
    }

    #[test]
    fn update_speaking_ducks_and_unducks_only_on_transitions() {
        let (island_tx, island_rx) = async_channel::unbounded();
        let (duck_tx, mut duck_rx) = tokio::sync::mpsc::unbounded_channel();
        let ducker = AudioDucker { tx: duck_tx };
        let mut speaking = false;

        update_speaking(&mut speaking, false, &island_tx, &ducker);
        assert!(!speaking);
        assert!(island_rx.try_recv().is_err());
        assert!(duck_rx.try_recv().is_err());

        update_speaking(&mut speaking, true, &island_tx, &ducker);
        update_speaking(&mut speaking, true, &island_tx, &ducker);
        assert!(speaking);
        assert!(matches!(island_rx.try_recv(), Ok(IslandCommand::SetSpeaking(true))));
        assert!(island_rx.try_recv().is_err());
        assert_eq!(duck_rx.try_recv(), Ok(true));
        assert!(duck_rx.try_recv().is_err());

        update_speaking(&mut speaking, false, &island_tx, &ducker);
        update_speaking(&mut speaking, false, &island_tx, &ducker);
        assert!(!speaking);
        assert!(matches!(island_rx.try_recv(), Ok(IslandCommand::SetSpeaking(false))));
        assert!(island_rx.try_recv().is_err());
        assert_eq!(duck_rx.try_recv(), Ok(false));
        assert!(duck_rx.try_recv().is_err());
    }
}
