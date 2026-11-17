//! Settings, setup checks and the optional connections (Telegram, Google Drive).
use super::Answer;
use crate::app::{connections, settings, AppState};
use axum::{body::Bytes, extract::{Path, State}, Json};
use serde::Deserialize;
use serde_json::Value;

pub async fn get(State(s): State<AppState>) -> Answer {
    Ok(Json(settings::get(&s)))
}

/// GET /models: {claude: [{id, label}], agy: [...], agyRefreshedAt} (the menus; "Default (CLI)" isn't included).
pub async fn models(State(s): State<AppState>) -> Answer {
    Ok(Json(crate::app::models::get(&s)))
}

/// POST /models/refresh: re-reads `agy models` now.
pub async fn refresh_models(State(s): State<AppState>) -> Answer {
    crate::app::models::refresh_agy(&s).await.map(Json)
}

/// PATCH /settings {workMin: 25, ...}; `{}` finishes the setup wizard.
pub async fn update(State(s): State<AppState>, Json(patch): Json<Value>) -> Answer {
    settings::update(&s, &patch).map(Json)
}

#[derive(Deserialize)]
pub struct WorkspaceReq {
    path: String,
}

pub async fn choose_workspace(State(s): State<AppState>, Json(r): Json<WorkspaceReq>) -> Answer {
    settings::choose_workspace(&s, &r.path).map(Json)
}

pub async fn checks() -> Answer {
    Ok(Json(settings::checks().await))
}

pub async fn test_claude() -> Answer {
    settings::test_claude().await.map(Json)
}

pub async fn telegram(State(s): State<AppState>) -> Answer {
    Ok(Json(connections::telegram_status(&s)))
}

#[derive(Deserialize)]
pub struct TokenReq {
    token: String,
}

pub async fn telegram_token(State(s): State<AppState>, Json(r): Json<TokenReq>) -> Answer {
    connections::telegram_set_token(&s, &r.token).await.map(Json)
}

pub async fn telegram_forget(State(s): State<AppState>) -> Answer {
    connections::telegram_forget(&s).map(Json)
}

/// POST /settings/drive/client with the OAuth client JSON file as the body.
pub async fn drive_client(State(s): State<AppState>, body: Bytes) -> Answer {
    connections::drive_set_client(&s, &body).map(Json)
}

pub async fn drive_sign_out(State(s): State<AppState>) -> Answer {
    connections::drive_sign_out(&s).map(Json)
}

pub async fn voice_keys(State(s): State<AppState>) -> Answer {
    Ok(Json(connections::voice_keys_status(&s)))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceKeyReq {
    provider: String,
    api_key: String,
}

pub async fn voice_key_save(State(s): State<AppState>, Json(r): Json<VoiceKeyReq>) -> Answer {
    connections::voice_set_key(&s, &r.provider, &r.api_key).map(Json)
}

pub async fn voice_key_delete(State(s): State<AppState>, Path(provider): Path<String>) -> Answer {
    connections::voice_delete_key(&s, &provider).map(Json)
}
