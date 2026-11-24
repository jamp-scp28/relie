//! Bridges the native GPUI island (`island-gpui`) with the local Relie server (`islandclient`).
//!
//! - Feeds initial state (`/api/approvals`, `/api/guide`, `/api/voice/status`) and `/api/events` SSE
//!   updates into `IslandCommand`s.
//! - Translates `IslandEvent`s (approval answers, guide feedback/clear, DND toggle, Point & Ask
//!   context capture and `/api/voice/ask/stream`) back into HTTP calls and streamed `AppendAnswer`s.

use crate::island_audio::{
    collect_recording, resample_to_16k_public, transcribe_16k, DictationRecorder, TtsPlayer,
};
use crate::islandclient::{action_for_event, IslandAction, IslandClient, ScreenContext};
use async_channel::{Receiver, Sender};
use island_gpui::{IslandCommand, IslandEvent, VoicePhase};
use serde_json::Value;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const TOKEN_HEADER: &str = "x-relie-token";

/// Push-to-talk hotkey edge from `main.rs`, handled natively without WebView2 `main`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PttEdge {
    Down,
    Up,
    Cancel,
}

/// Captures the foreground Windows screen context formatted for Point & Ask prompts.
pub fn capture_prompt_context() -> Option<String> {
    let val = relie_server::capture_screen_context();
    ScreenContext::from_value(&val).map(|ctx| ctx.prompt_prefix())
}

/// Spawns the bidirectional bridge tasks on Tauri's async runtime.
pub fn start_bridge(
    port: u16,
    token: String,
    cmd_tx: Sender<IslandCommand>,
    events: Receiver<IslandEvent>,
    ptt_rx: Receiver<PttEdge>,
    hwnd_slot: &'static AtomicIsize,
) {
    let client = IslandClient::new(port, token.clone());
    let tts = TtsPlayer::new(port, token.clone(), cmd_tx.clone());
    let dictation = Arc::new(DictationRecorder::new(port, token.clone(), cmd_tx.clone()));

    // 1. Initial state + /api/events SSE subscription.
    let sse_client = client.clone();
    let sse_tx = cmd_tx.clone();
    let sse_token = token.clone();
    let sse_audio = SseAudioState {
        tts: tts.clone(),
        dictation: dictation.clone(),
        tts_enabled: Arc::new(AtomicBool::new(true)),
        seen_speaks: Arc::new(Mutex::new(SpeakDeduper::default())),
    };
    tauri::async_runtime::spawn(async move {
        sync_initial(&sse_client, &sse_tx, &sse_audio.tts_enabled).await;
        run_sse_loop(port, sse_token, sse_client, sse_tx, sse_audio).await;
    });

    // 2. Native push-to-talk edges (independent of WebView2 `main`).
    let ptt_rec = dictation.clone();
    let ptt_tts = tts.clone();
    let ptt_cmd = cmd_tx.clone();
    let ptt_tok = token.clone();
    tauri::async_runtime::spawn(async move {
        while let Ok(edge) = ptt_rx.recv().await {
            match edge {
                PttEdge::Down => {
                    ptt_rec.start(&ptt_tts);
                    let tok = ptt_tok.clone();
                    tauri::async_runtime::spawn(async move {
                        report_voice_state(port, &tok, "listening").await;
                    });
                }
                PttEdge::Cancel => {
                    ptt_rec.cancel();
                    let tok = ptt_tok.clone();
                    tauri::async_runtime::spawn(async move {
                        report_voice_state(port, &tok, "idle").await;
                    });
                }
                PttEdge::Up => {
                    let Some(rec) = ptt_rec.take_active() else {
                        let _ = ptt_cmd.try_send(IslandCommand::SetPhase(VoicePhase::Idle));
                        continue;
                    };
                    ptt_rec.set_ducked(false);
                    let tx = ptt_cmd.clone();
                    let tok = ptt_tok.clone();
                    let tts_c = ptt_tts.clone();
                    tauri::async_runtime::spawn(async move {
                        let (samples, rate) = collect_recording(rec).await;
                        let resampled = resample_to_16k_public(&samples, rate);
                        if resampled.len() < 4000 {
                            let _ = tx.try_send(IslandCommand::SetPhase(VoicePhase::Idle));
                            report_voice_state(port, &tok, "idle").await;
                            return;
                        }
                        let _ = tx.try_send(IslandCommand::SetPhase(VoicePhase::Thinking));
                        report_voice_state(port, &tok, "thinking").await;
                        if let Some(text) = transcribe_16k(port, &tok, &resampled).await {
                            let gen_id = tts_c.current_generation();
                            stream_ask_and_speak(port, &tok, &text, None, &tts_c, gen_id).await;
                        }
                        report_voice_state(port, &tok, "idle").await;
                        let _ = tx.try_send(IslandCommand::SetPhase(VoicePhase::Idle));
                    });
                }
            }
        }
    });

    // 3. GPUI IslandEvent -> HTTP API / ask stream.
    tauri::async_runtime::spawn(async move {
        let mut clean_end = false;
        while let Ok(ev) = events.recv().await {
            match ev {
                IslandEvent::Ready { hwnd } => {
                    crate::log_island(&format!("ready hwnd=0x{hwnd:x}"));
                    hwnd_slot.store(hwnd, Ordering::Release);
                }
                IslandEvent::Failed(err) => {
                    crate::log_island(&format!("runtime failed: {err}"));
                    hwnd_slot.store(0, Ordering::Release);
                    clean_end = true;
                    break;
                }
                IslandEvent::ApprovalAnswered { id, allow } => {
                    let c = client.clone();
                    let tx = cmd_tx.clone();
                    tauri::async_runtime::spawn(async move {
                        let _ = c.answer_approval(&id, allow).await;
                        if let Ok(list) = c.approvals().await {
                            let _ = tx.try_send(IslandCommand::SetApprovals(list));
                        }
                    });
                }
                IslandEvent::GuideFeedback { keep } => {
                    let c = client.clone();
                    tauri::async_runtime::spawn(async move {
                        let _ = c.guide_feedback(keep).await;
                    });
                }
                IslandEvent::GuideClear => {
                    let c = client.clone();
                    tauri::async_runtime::spawn(async move {
                        let _ = c.clear_guide().await;
                    });
                }
                IslandEvent::DndToggled { on } => {
                    let c = client.clone();
                    let tx = cmd_tx.clone();
                    tauri::async_runtime::spawn(async move {
                        if let Ok((on, missed)) = c.set_dnd(on).await {
                            let _ = tx.try_send(IslandCommand::SetDnd { on, missed });
                        }
                    });
                }
                IslandEvent::PointAskOpened => {
                    let ctx = capture_prompt_context();
                    let _ = cmd_tx.try_send(IslandCommand::SetPointAskContext(ctx));
                }
                IslandEvent::PointAskSubmit { question, context } => {
                    tts.stop();
                    let gen_id = tts.current_generation();
                    let prompt = match context {
                        Some(ctx) => format!("{ctx}\n\nUser question: {question}"),
                        None => question,
                    };
                    let tx = cmd_tx.clone();
                    let tok = token.clone();
                    let tts_clone = tts.clone();
                    tauri::async_runtime::spawn(async move {
                        stream_ask_and_speak(port, &tok, &prompt, Some(&tx), &tts_clone, gen_id).await;
                    });
                }
                IslandEvent::PointAskClosed => {
                    dictation.cancel();
                    tts.stop();
                }
                IslandEvent::DictationToggle => {
                    dictation.toggle(&tts);
                }
                IslandEvent::DictationStop => {
                    dictation.stop();
                }
                IslandEvent::StopSpeaking => {
                    tts.stop();
                    let _ = cmd_tx.try_send(IslandCommand::SetSpeaking(false));
                    let _ = cmd_tx.try_send(IslandCommand::SetPhase(VoicePhase::Idle));
                }
                IslandEvent::Exited => {
                    crate::log_island("exited");
                    dictation.cancel();
                    tts.stop();
                    hwnd_slot.store(0, Ordering::Release);
                    clean_end = true;
                    break;
                }
                IslandEvent::VisibilityChanged(_) => {}
            }
        }
        if !clean_end {
            crate::log_island("event channel closed unexpectedly");
        }
    });
}

const SEEN_SPEAK_CAP: usize = 64;

#[derive(Default)]
struct SpeakDeduper {
    ids: VecDeque<String>,
}

impl SpeakDeduper {
    /// Returns `true` if this event should be spoken (no id, or an id not recently seen).
    fn claim(&mut self, id: Option<&str>) -> bool {
        let Some(id) = id.map(str::trim).filter(|s| !s.is_empty()) else {
            return true;
        };
        if self.ids.iter().any(|seen| seen == id) {
            return false;
        }
        if self.ids.len() >= SEEN_SPEAK_CAP {
            self.ids.pop_front();
        }
        self.ids.push_back(id.to_string());
        true
    }
}

#[derive(Clone)]
struct SseAudioState {
    tts: TtsPlayer,
    dictation: Arc<DictationRecorder>,
    tts_enabled: Arc<AtomicBool>,
    seen_speaks: Arc<Mutex<SpeakDeduper>>,
}

async fn sync_initial(client: &IslandClient, cmd_tx: &Sender<IslandCommand>, tts_enabled: &AtomicBool) {
    if let Ok(list) = client.approvals().await {
        let _ = cmd_tx.try_send(IslandCommand::SetApprovals(list));
    }
    if let Ok(guide) = client.guide().await {
        let _ = cmd_tx.try_send(IslandCommand::SetGuide(guide));
    }
    if let Ok(info) = client.voice_status_info().await {
        tts_enabled.store(info.tts_enabled, Ordering::Release);
        let _ = cmd_tx.try_send(IslandCommand::SetDnd {
            on: info.dnd,
            missed: info.missed,
        });
    }
}

async fn run_sse_loop(
    port: u16,
    token: String,
    client: IslandClient,
    cmd_tx: Sender<IslandCommand>,
    audio: SseAudioState,
) {
    let http = reqwest::Client::new();
    let url = format!("http://127.0.0.1:{port}/api/events");

    loop {
        if cmd_tx.is_closed() {
            break;
        }
        match http.get(&url).header(TOKEN_HEADER, &token).send().await {
            Ok(mut resp) if resp.status().is_success() => {
                let mut buf = String::new();
                while let Ok(Some(chunk)) = resp.chunk().await {
                    buf.push_str(&String::from_utf8_lossy(&chunk));
                    while let Some((block, rest)) = split_sse_block(&buf) {
                        handle_sse_event(&block, &client, &cmd_tx, &audio).await;
                        buf = rest;
                    }
                }
            }
            _ => {}
        }
        if cmd_tx.is_closed() {
            break;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

async fn handle_sse_event(
    block: &str,
    client: &IslandClient,
    cmd_tx: &Sender<IslandCommand>,
    audio: &SseAudioState,
) {
    let (_, data) = parse_sse_fields(block);
    let Some(data) = data else { return };
    let Ok(val) = serde_json::from_str::<Value>(&data) else { return };

    if let Some(speaking) = val.get("speaking").and_then(Value::as_bool) {
        let _ = cmd_tx.try_send(IslandCommand::SetSpeaking(speaking));
    }

    match action_for_event(&val) {
        Some(IslandAction::VoiceState(phase)) => {
            if phase == VoicePhase::Listening {
                audio.tts.stop();
            }
            let _ = cmd_tx.try_send(IslandCommand::SetPhase(phase));
        }
        Some(IslandAction::ApprovalsChanged) => {
            if let Ok(list) = client.approvals().await {
                let _ = cmd_tx.try_send(IslandCommand::SetApprovals(list));
            }
        }
        Some(IslandAction::GuideLoaded(g)) => {
            let _ = cmd_tx.try_send(IslandCommand::SetGuide(g));
        }
        Some(IslandAction::VoiceStatusChanged) => {
            if let Ok(info) = client.voice_status_info().await {
                audio.tts_enabled.store(info.tts_enabled, Ordering::Release);
                let _ = cmd_tx.try_send(IslandCommand::SetDnd {
                    on: info.dnd,
                    missed: info.missed,
                });
            }
        }
        Some(IslandAction::Speak { id, text }) => {
            let can_speak = audio.tts_enabled.load(Ordering::Acquire)
                && !audio.dictation.is_recording()
                && audio
                    .seen_speaks
                    .lock()
                    .map(|mut d| d.claim(id.as_deref()))
                    .unwrap_or(true);
            if can_speak {
                let gen_id = audio.tts.current_generation();
                audio.tts.speak(gen_id, text);
            }
        }
        _ => {}
    }
}

async fn report_voice_state(port: u16, token: &str, state: &str) {
    let http = reqwest::Client::new();
    let url = format!("http://127.0.0.1:{port}/api/voice/state");
    let _ = http
        .post(&url)
        .header(TOKEN_HEADER, token)
        .json(&serde_json::json!({ "state": state }))
        .send()
        .await;
}

async fn is_tts_enabled(http: &reqwest::Client, port: u16, token: &str) -> bool {
    let url = format!("http://127.0.0.1:{port}/api/voice/status");
    let Ok(resp) = http.get(&url).header(TOKEN_HEADER, token).send().await else {
        return true;
    };
    let Ok(val) = resp.json::<Value>().await else {
        return true;
    };
    val.get("ttsProvider").and_then(Value::as_str) != Some("off")
}

async fn stream_ask_and_speak(
    port: u16,
    token: &str,
    prompt: &str,
    cmd_tx: Option<&Sender<IslandCommand>>,
    tts: &TtsPlayer,
    gen_id: u64,
) {
    let http = reqwest::Client::new();
    let speak_enabled = is_tts_enabled(&http, port, token).await;
    let url = format!("http://127.0.0.1:{port}/api/voice/ask/stream");
    let res = http
        .post(&url)
        .header(TOKEN_HEADER, token)
        .json(&serde_json::json!({ "text": prompt }))
        .send()
        .await;

    let mut resp = match res {
        Ok(r) if r.status().is_success() => r,
        Ok(r) => {
            if let Some(tx) = cmd_tx {
                let _ = tx.try_send(IslandCommand::AppendAnswer(format!(
                    "Request failed ({})",
                    r.status()
                )));
                let _ = tx.try_send(IslandCommand::FinishAnswer);
            }
            return;
        }
        Err(e) => {
            if let Some(tx) = cmd_tx {
                let _ = tx.try_send(IslandCommand::AppendAnswer(format!("Request error: {e}")));
                let _ = tx.try_send(IslandCommand::FinishAnswer);
            }
            return;
        }
    };

    let mut buf = String::new();
    let mut first_sentence = true;
    while let Ok(Some(chunk)) = resp.chunk().await {
        buf.push_str(&String::from_utf8_lossy(&chunk));
        while let Some((block, rest)) = split_sse_block(&buf) {
            let (ev_name, data) = parse_sse_fields(&block);
            if let Some(data_str) = data {
                if let Ok(val) = serde_json::from_str::<Value>(&data_str) {
                    match ev_name.as_deref() {
                        Some("sentence") => {
                            if let Some(text) = val.get("text").and_then(Value::as_str) {
                                let trimmed = text.trim();
                                if !trimmed.is_empty() {
                                    let chunk_str = if first_sentence {
                                        first_sentence = false;
                                        trimmed.to_string()
                                    } else {
                                        format!(" {trimmed}")
                                    };
                                    if let Some(tx) = cmd_tx {
                                        let _ = tx.try_send(IslandCommand::AppendAnswer(chunk_str));
                                    }
                                    if speak_enabled {
                                        tts.speak(gen_id, trimmed.to_string());
                                    }
                                }
                            }
                        }
                        Some("error") => {
                            if let (Some(tx), Some(err)) = (cmd_tx, val.get("error").and_then(Value::as_str)) {
                                let _ = tx.try_send(IslandCommand::AppendAnswer(err.to_string()));
                            }
                        }
                        Some("done") => {
                            if first_sentence {
                                if let Some(reply) = val.get("reply").and_then(Value::as_str) {
                                    let trimmed = reply.trim();
                                    if !trimmed.is_empty() {
                                        if let Some(tx) = cmd_tx {
                                            let _ = tx.try_send(IslandCommand::AppendAnswer(trimmed.to_string()));
                                        }
                                        if speak_enabled {
                                            tts.speak(gen_id, trimmed.to_string());
                                        }
                                    }
                                }
                            }
                            if let Some(tx) = cmd_tx {
                                let _ = tx.try_send(IslandCommand::FinishAnswer);
                            }
                            return;
                        }
                        _ => {}
                    }
                }
            }
            buf = rest;
        }
    }

    if let Some(tx) = cmd_tx {
        let _ = tx.try_send(IslandCommand::FinishAnswer);
    }
}

fn split_sse_block(buf: &str) -> Option<(String, String)> {
    let normalized;
    let s = if buf.contains("\r\n") {
        normalized = buf.replace("\r\n", "\n");
        normalized.as_str()
    } else {
        buf
    };
    let idx = s.find("\n\n")?;
    let block = s[..idx].to_string();
    let rest = s[idx + 2..].to_string();
    Some((block, rest))
}

fn parse_sse_fields(block: &str) -> (Option<String>, Option<String>) {
    let mut event = None;
    let mut data_lines = Vec::new();
    for line in block.lines() {
        if let Some(ev) = line.strip_prefix("event:") {
            event = Some(ev.trim().to_string());
        } else if let Some(d) = line.strip_prefix("data:") {
            data_lines.push(d.trim_start().to_string());
        }
    }
    let data = if data_lines.is_empty() {
        None
    } else {
        Some(data_lines.join("\n"))
    };
    (event, data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sse_blocks_and_fields() {
        let input = "event: sentence\r\ndata: {\"text\":\"Hello\"}\r\n\r\nrest";
        let (block, rest) = split_sse_block(input).unwrap();
        assert_eq!(rest, "rest");
        let (ev, data) = parse_sse_fields(&block);
        assert_eq!(ev.as_deref(), Some("sentence"));
        assert_eq!(data.as_deref(), Some("{\"text\":\"Hello\"}"));
    }

    #[test]
    fn speak_deduper_claims_unique_and_bounded_ids() {
        let mut d = SpeakDeduper::default();
        assert!(d.claim(None));
        assert!(d.claim(Some("")));
        assert!(d.claim(Some("spk-1")));
        assert!(!d.claim(Some("spk-1")));
        assert!(d.claim(Some("spk-2")));
        for i in 0..SEEN_SPEAK_CAP {
            assert!(d.claim(Some(&format!("extra-{i}"))));
        }
        // Oldest ID was evicted once capacity was exceeded.
        assert!(d.claim(Some("spk-1")));
    }
}
