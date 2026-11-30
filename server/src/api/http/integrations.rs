//! Integrations: Google Drive uploads, document conversion, speech-to-text, TTS, talking agent.
use super::Answer;
use crate::app::{files, talking, voice, AppState};
use crate::infra::google_drive;
use axum::{
    body::Bytes,
    extract::{Query, State},
    http::{header, StatusCode},
    response::{Html, IntoResponse, Response},
    Json,
};
use serde::Deserialize;
use serde_json::json;

pub async fn drive_status(State(s): State<AppState>) -> Answer {
    Ok(Json(google_drive::status(&s.ws)))
}

pub async fn drive_login(State(s): State<AppState>) -> Answer {
    google_drive::sign_in(&s.ws).await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct CallbackQ {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// Google redirects the browser here after consent.
pub async fn drive_callback(Query(q): Query<CallbackQ>) -> impl IntoResponse {
    let msg = escape_html(&google_drive::finish_login(q.state.as_deref(), q.code, q.error.as_deref()));
    (
        [(header::CONTENT_SECURITY_POLICY, "default-src 'none'; style-src 'unsafe-inline'")],
        Html(format!(
            "<!doctype html><meta charset=utf-8><title>Relie</title><body style=\"font:16px system-ui;padding:3em\"><h2>{msg}</h2>You can close this tab.</body>"
        )),
    )
}

#[derive(Deserialize)]
pub struct UploadReq {
    /// Relative to the linked folder, or to the workspace when there's no `link`.
    path: String,
    link: Option<String>,
    /// Drive folder path from My Drive, e.g. "Reports/Q1". Missing folders are created.
    #[serde(default)]
    folder: String,
}

/// Uploads as-is (no conversion to Google Docs/Slides). A file with the same name in that folder gets a new
/// version instead of a duplicate, so its link stays the same.
pub async fn drive_upload(State(s): State<AppState>, Json(r): Json<UploadReq>) -> Answer {
    let file = files::local_file(&s, r.link.as_deref(), &r.path)?;
    google_drive::upload(&s.ws, &file, &r.folder).await.map(Json)
}

#[derive(Deserialize)]
pub struct ConvertReq {
    /// Relative to the linked folder, or to the workspace when there's no `link`.
    path: String,
    link: Option<String>,
    /// docx (default), odt, md or html
    to: Option<String>,
    #[serde(default)]
    overwrite: bool,
}

pub async fn convert(State(s): State<AppState>, Json(r): Json<ConvertReq>) -> Answer {
    files::convert(&s, r.link.as_deref(), &r.path, r.to.as_deref(), r.overwrite).await.map(Json)
}

#[derive(Deserialize)]
pub struct VoiceQ {
    /// "es", "en", ... default: detect
    lang: Option<String>,
    /// "auto", "groq", "gemini", "openai", "agy", "browser"
    provider: Option<String>,
}

/// POST /transcribe?lang=es with the recording as raw 16 kHz mono 16-bit little-endian PCM.
/// (16-bit, not float: 5 minutes is 9.6 MB, under the UI proxy's 10 MB body limit.)
pub async fn transcribe(State(s): State<AppState>, Query(q): Query<VoiceQ>, body: Bytes) -> Answer {
    voice::transcribe(&s, &body, q.lang, q.provider).await.map(Json)
}

pub async fn voice_status(State(s): State<AppState>) -> Answer {
    Ok(Json(talking::status(&s)))
}

#[derive(Deserialize)]
pub struct VoiceAskReq {
    text: String,
}

pub async fn voice_ask(State(s): State<AppState>, Json(r): Json<VoiceAskReq>) -> Answer {
    talking::ask(&s, &r.text).await.map(Json)
}

pub async fn voice_ask_stream(
    State(s): State<AppState>,
    Json(r): Json<VoiceAskReq>,
) -> axum::response::Sse<impl tokio_stream::Stream<Item = std::result::Result<axum::response::sse::Event, std::convert::Infallible>>> {
    use axum::response::sse::Event;
    use tokio_stream::StreamExt;
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        talking::ask_stream(&s, &r.text, tx).await;
    });
    let stream = tokio_stream::wrappers::UnboundedReceiverStream::new(rx).map(|ev| {
        let sse = match ev {
            talking::StreamEvent::Sentence(text) => {
                Event::default().event("sentence").data(serde_json::json!({ "text": text }).to_string())
            }
            talking::StreamEvent::Done(val) => {
                Event::default().event("done").data(val.to_string())
            }
            talking::StreamEvent::Error(msg) => {
                Event::default().event("error").data(serde_json::json!({ "error": msg }).to_string())
            }
        };
        Ok(sse)
    });
    axum::response::Sse::new(stream)
}

#[derive(Deserialize)]
pub struct VoiceVoicesQ {
    provider: Option<String>,
}

pub async fn voice_voices(Query(q): Query<VoiceVoicesQ>) -> Answer {
    voice::list_voices(q.provider).await.map(Json)
}

#[derive(Deserialize)]
pub struct VoiceDuckReq {
    active: bool,
    factor: Option<f32>,
}

pub async fn voice_duck(State(s): State<AppState>, Json(r): Json<VoiceDuckReq>) -> Answer {
    talking::set_duck_active(&s, r.active);
    // Ducking starts a voice turn (mic open or reply playing): reload any voice model the idle unloader freed.
    if r.active {
        voice::warm_local_models(&s);
    }
    crate::infra::audio_duck::set_ducked(r.active, r.factor)
        .await
        .map(|()| Json(serde_json::json!({ "ok": true })))
        .map_err(crate::app::Error::Bad)
}

#[derive(Deserialize)]
pub struct VoiceSpeakReq {
    text: String,
    rate: Option<f32>,
    voice: Option<String>,
    provider: Option<String>,
    lang: Option<String>,
}

pub async fn voice_speak(State(s): State<AppState>, Json(r): Json<VoiceSpeakReq>) -> Response {
    match voice::speak_audio(&s, &r.text, r.rate, r.voice, r.provider, r.lang).await {
        Ok((bytes, mime, fallback, used_provider)) => {
            let mut res = (StatusCode::OK, [(header::CONTENT_TYPE, mime)], bytes).into_response();
            if let Ok(v) = header::HeaderValue::from_str(&used_provider) {
                res.headers_mut().insert("x-relie-tts-provider", v);
            }
            // Why a fallback voice answered instead of the primary one (header values are ASCII only).
            let why: String = fallback
                .iter()
                .flat_map(|w| w.chars())
                .map(|c| if c.is_ascii_graphic() { c } else { ' ' })
                .take(240)
                .collect();
            if let Some(v) = header::HeaderValue::from_str(why.trim()).ok().filter(|v| !v.is_empty()) {
                res.headers_mut().insert("x-relie-tts-fallback", v);
            }
            res
        }
        Err(e) => e.into_response(),
    }
}

#[derive(Deserialize)]
pub struct LocalModelInstallQ {
    variant: Option<String>,
}

pub async fn voice_kokoro_status(State(s): State<AppState>) -> Answer {
    Ok(Json(voice::kokoro_status(&s)))
}

pub async fn voice_kokoro_install(State(s): State<AppState>, Query(q): Query<LocalModelInstallQ>) -> Answer {
    voice::kokoro_install(&s, q.variant).await.map(Json)
}

pub async fn voice_parakeet_status(State(s): State<AppState>) -> Answer {
    Ok(Json(voice::parakeet_status(&s)))
}

pub async fn voice_parakeet_install(State(s): State<AppState>, Query(q): Query<LocalModelInstallQ>) -> Answer {
    voice::parakeet_install(&s, q.variant).await.map(Json)
}

/// POST /voice/warm when push-to-talk starts: the talking engine boots while the user is still speaking.
pub async fn voice_warm(State(s): State<AppState>) -> Answer {
    talking::warm(&s);
    voice::warm_local_models(&s);
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct DndReq {
    on: bool,
}

/// POST /voice/dnd `{on}`: do-not-disturb holds narrations back; turning it off speaks one digest of them.
pub async fn voice_dnd(State(s): State<AppState>, Json(r): Json<DndReq>) -> Answer {
    Ok(Json(talking::set_dnd(&s, r.on)))
}

#[derive(Deserialize)]
pub struct VoiceStateReq {
    state: String,
    text: Option<String>,
}

pub async fn voice_state(State(s): State<AppState>, Json(r): Json<VoiceStateReq>) -> Answer {
    talking::set_client_voice_state(&s, &r.state);
    crate::app::emit(&s, json!({ "type": "voice_state", "state": r.state, "text": r.text }));
    Ok(Json(json!({ "ok": true })))
}

pub async fn screen_context() -> Answer {
    let ctx = tokio::task::spawn_blocking(crate::app::screen::capture_context)
        .await
        .map_err(crate::app::e500)?;
    Ok(Json(serde_json::to_value(ctx).unwrap_or_else(|_| json!({}))))
}

pub async fn guide_get() -> Answer {
    Ok(Json(json!({ "guide": crate::app::guide::current() })))
}

#[derive(Deserialize)]
pub struct GuideFeedbackReq {
    keep: bool,
}

pub async fn guide_feedback(State(s): State<AppState>, Json(r): Json<GuideFeedbackReq>) -> Answer {
    let next_level = crate::app::guide::feedback(&s, r.keep);
    Ok(Json(json!({ "ok": true, "nextLevel": next_level })))
}

pub async fn guide_clear(State(s): State<AppState>) -> Answer {
    crate::app::guide::clear(&s);
    Ok(Json(json!({ "ok": true })))
}

pub async fn routines_list(State(s): State<AppState>) -> Answer {
    let list = crate::app::routines::list(&s).map_err(crate::app::Error::Bad)?;
    Ok(Json(json!({ "routines": list })))
}

pub async fn routines_run(State(s): State<AppState>, axum::extract::Path(name): axum::extract::Path<String>) -> Answer {
    let res = crate::app::routines::run(&s, &name).await.map_err(crate::app::Error::Bad)?;
    Ok(Json(res))
}

pub async fn routines_delete(State(s): State<AppState>, axum::extract::Path(name): axum::extract::Path<String>) -> Answer {
    let deleted = crate::app::routines::delete(&s, &name).map_err(crate::app::Error::Bad)?;
    Ok(Json(json!({ "ok": true, "deleted": deleted })))
}
