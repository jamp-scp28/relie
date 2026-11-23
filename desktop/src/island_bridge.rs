//! Bridges the native GPUI island (`island-gpui`) with the local Relie server (`islandclient`).
//!
//! - Feeds initial state (`/api/approvals`, `/api/guide`, `/api/voice/status`) and `/api/events` SSE
//!   updates into `IslandCommand`s.
//! - Translates `IslandEvent`s (approval answers, guide feedback/clear, DND toggle, Point & Ask
//!   context capture and `/api/voice/ask/stream`) back into HTTP calls and streamed `AppendAnswer`s.

use crate::islandclient::{self, action_for_event, IslandAction, IslandClient, ScreenContext};
use async_channel::{Receiver, Sender};
use island_gpui::{ActiveGuide, IslandCommand, IslandEvent, PendingApproval, VoicePhase};
use serde_json::Value;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::Duration;

const TOKEN_HEADER: &str = "x-relie-token";

pub fn convert_phase(p: islandclient::VoicePhase) -> VoicePhase {
    match p {
        islandclient::VoicePhase::Idle => VoicePhase::Idle,
        islandclient::VoicePhase::Listening => VoicePhase::Listening,
        islandclient::VoicePhase::Thinking => VoicePhase::Thinking,
        islandclient::VoicePhase::Speaking => VoicePhase::Speaking,
        islandclient::VoicePhase::PointAsk => VoicePhase::PointAsk,
    }
}

pub fn convert_approval(a: islandclient::PendingApproval) -> PendingApproval {
    PendingApproval {
        id: a.id,
        session_id: a.session_id,
        tool: a.tool,
        summary: a.summary,
        prompt: a.prompt,
    }
}

pub fn convert_guide(g: islandclient::ActiveGuide) -> ActiveGuide {
    ActiveGuide {
        step_key: g.step_key,
        caption: g.caption,
        detail: g.detail,
        step: g.step,
        total: g.total,
        level: g.level.max(0) as u32,
        force: g.force,
    }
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
    hwnd_slot: &'static AtomicIsize,
) {
    let client = IslandClient::new(port, token.clone());

    // 1. Initial state + /api/events SSE subscription.
    let sse_client = client.clone();
    let sse_tx = cmd_tx.clone();
    let sse_token = token.clone();
    tauri::async_runtime::spawn(async move {
        sync_initial(&sse_client, &sse_tx).await;
        run_sse_loop(port, sse_token, sse_client, sse_tx).await;
    });

    // 2. GPUI IslandEvent -> HTTP API / ask stream.
    tauri::async_runtime::spawn(async move {
        while let Ok(ev) = events.recv().await {
            match ev {
                IslandEvent::Ready { hwnd } => {
                    hwnd_slot.store(hwnd, Ordering::Release);
                }
                IslandEvent::Failed(err) => {
                    eprintln!("[island-gpui] failed: {err}");
                    hwnd_slot.store(0, Ordering::Release);
                    break;
                }
                IslandEvent::ApprovalAnswered { id, allow } => {
                    let c = client.clone();
                    let tx = cmd_tx.clone();
                    tauri::async_runtime::spawn(async move {
                        let _ = c.answer_approval(&id, allow).await;
                        if let Ok(list) = c.approvals().await {
                            let _ = tx.try_send(IslandCommand::SetApprovals(
                                list.into_iter().map(convert_approval).collect(),
                            ));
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
                    let prompt = match context {
                        Some(ctx) => format!("{ctx}\n\nUser question: {question}"),
                        None => question,
                    };
                    let tx = cmd_tx.clone();
                    let tok = token.clone();
                    tauri::async_runtime::spawn(async move {
                        stream_point_ask(port, &tok, &prompt, &tx).await;
                    });
                }
                IslandEvent::Exited => {
                    hwnd_slot.store(0, Ordering::Release);
                    break;
                }
                IslandEvent::PointAskClosed
                | IslandEvent::DictationToggle
                | IslandEvent::VisibilityChanged(_) => {}
            }
        }
    });
}

async fn sync_initial(client: &IslandClient, cmd_tx: &Sender<IslandCommand>) {
    if let Ok(list) = client.approvals().await {
        let _ = cmd_tx.try_send(IslandCommand::SetApprovals(
            list.into_iter().map(convert_approval).collect(),
        ));
    }
    if let Ok(guide) = client.guide().await {
        let _ = cmd_tx.try_send(IslandCommand::SetGuide(guide.map(convert_guide)));
    }
    if let Ok((on, missed)) = client.voice_status().await {
        let _ = cmd_tx.try_send(IslandCommand::SetDnd { on, missed });
    }
}

async fn run_sse_loop(
    port: u16,
    token: String,
    client: IslandClient,
    cmd_tx: Sender<IslandCommand>,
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
                        handle_sse_event(&block, &client, &cmd_tx).await;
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

async fn handle_sse_event(block: &str, client: &IslandClient, cmd_tx: &Sender<IslandCommand>) {
    let (_, data) = parse_sse_fields(block);
    let Some(data) = data else { return };
    let Ok(val) = serde_json::from_str::<Value>(&data) else { return };

    if let Some(speaking) = val.get("speaking").and_then(Value::as_bool) {
        let _ = cmd_tx.try_send(IslandCommand::SetSpeaking(speaking));
    }

    match action_for_event(&val) {
        Some(IslandAction::VoiceState(phase)) => {
            let _ = cmd_tx.try_send(IslandCommand::SetPhase(convert_phase(phase)));
        }
        Some(IslandAction::ApprovalsChanged) => {
            if let Ok(list) = client.approvals().await {
                let _ = cmd_tx.try_send(IslandCommand::SetApprovals(
                    list.into_iter().map(convert_approval).collect(),
                ));
            }
        }
        Some(IslandAction::GuideLoaded(g)) => {
            let _ = cmd_tx.try_send(IslandCommand::SetGuide(g.map(convert_guide)));
        }
        Some(IslandAction::VoiceStatusChanged) => {
            if let Ok((on, missed)) = client.voice_status().await {
                let _ = cmd_tx.try_send(IslandCommand::SetDnd { on, missed });
            }
        }
        _ => {}
    }
}

async fn stream_point_ask(
    port: u16,
    token: &str,
    prompt: &str,
    cmd_tx: &Sender<IslandCommand>,
) {
    let http = reqwest::Client::new();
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
            let _ = cmd_tx.try_send(IslandCommand::AppendAnswer(format!(
                "Request failed ({})",
                r.status()
            )));
            let _ = cmd_tx.try_send(IslandCommand::FinishAnswer);
            return;
        }
        Err(e) => {
            let _ = cmd_tx.try_send(IslandCommand::AppendAnswer(format!("Request error: {e}")));
            let _ = cmd_tx.try_send(IslandCommand::FinishAnswer);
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
                                let chunk_str = if first_sentence {
                                    first_sentence = false;
                                    text.to_string()
                                } else {
                                    format!(" {text}")
                                };
                                let _ = cmd_tx.try_send(IslandCommand::AppendAnswer(chunk_str));
                            }
                        }
                        Some("error") => {
                            if let Some(err) = val.get("error").and_then(Value::as_str) {
                                let _ = cmd_tx.try_send(IslandCommand::AppendAnswer(err.to_string()));
                            }
                        }
                        Some("done") => {
                            let _ = cmd_tx.try_send(IslandCommand::FinishAnswer);
                            return;
                        }
                        _ => {}
                    }
                }
            }
            buf = rest;
        }
    }

    let _ = cmd_tx.try_send(IslandCommand::FinishAnswer);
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
    fn converts_types_accurately() {
        assert_eq!(convert_phase(islandclient::VoicePhase::PointAsk), VoicePhase::PointAsk);
        let ap = convert_approval(islandclient::PendingApproval {
            id: "ap-1".into(),
            session_id: Some("s-1".into()),
            tool: Some("Bash".into()),
            summary: Some("Run test".into()),
            prompt: None,
            project: Some("Relie".into()),
        });
        assert_eq!(ap.id, "ap-1");
        assert_eq!(ap.summary.as_deref(), Some("Run test"));

        let g = convert_guide(islandclient::ActiveGuide {
            step_key: "k".into(),
            caption: "Click".into(),
            detail: "Here".into(),
            step: 1,
            total: 2,
            level: -1,
            force: true,
        });
        assert_eq!(g.level, 0);
        assert!(g.force);
    }

    #[test]
    fn parses_sse_blocks_and_fields() {
        let input = "event: sentence\r\ndata: {\"text\":\"Hello\"}\r\n\r\nrest";
        let (block, rest) = split_sse_block(input).unwrap();
        assert_eq!(rest, "rest");
        let (ev, data) = parse_sse_fields(&block);
        assert_eq!(ev.as_deref(), Some("sentence"));
        assert_eq!(data.as_deref(), Some("{\"text\":\"Hello\"}"));
    }
}
