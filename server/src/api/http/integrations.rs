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

/// Google redirects the browser here after consent.
pub async fn drive_callback(Query(q): Query<CallbackQ>) -> Html<String> {
    let msg = google_drive::finish_login(q.state.as_deref(), q.code, q.error.as_deref());
    Html(format!(
        "<!doctype html><meta charset=utf-8><title>Relie</title><body style=\"font:16px system-ui;padding:3em\"><h2>{msg}</h2>You can close this tab.</body>"
    ))
}

#[derive(Deserialize)]
pub struct UploadReq {
    /// Relative to the linked folder, or to the workspace when there's no `link`.
    path: String,
    link: Option<String>,
    /// Drive folder path from My Drive, e.g. "Courses/2026-2/Big-Data/3". Missing folders are created.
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
    /// "auto", "groq", "gemini", "openai", "agy", "whisper", "browser"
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

#[derive(Deserialize)]
pub struct VoiceVoicesQ {
    provider: Option<String>,
}

pub async fn voice_voices(Query(q): Query<VoiceVoicesQ>) -> Answer {
    voice::list_voices(q.provider).await.map(Json)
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
        Ok((bytes, mime)) => (StatusCode::OK, [(header::CONTENT_TYPE, mime)], bytes).into_response(),
        Err(e) => e.into_response(),
    }
}
