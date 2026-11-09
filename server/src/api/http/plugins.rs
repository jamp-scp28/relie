//! Plugins API: listing plugins, enabling/disabling, inspecting, installing from git or local folder, and deleting.
use super::Answer;
use crate::app::{plugins, AppState};
use axum::{
    extract::{Path, State},
    Json,
};
use serde::Deserialize;

pub async fn list(State(s): State<AppState>) -> Answer {
    Ok(Json(plugins::list(&s)))
}

#[derive(Deserialize)]
pub struct ToggleReq {
    pub enabled: bool,
}

pub async fn toggle(State(s): State<AppState>, Path(name): Path<String>, Json(r): Json<ToggleReq>) -> Answer {
    plugins::set_enabled(&s, &name, r.enabled).map(Json)
}

#[derive(Deserialize)]
pub struct InstallReq {
    pub source: String, // "git" | "folder"
    pub target: String, // URL or folder path
    pub name: Option<String>,
}

pub async fn install(State(s): State<AppState>, Json(r): Json<InstallReq>) -> Answer {
    plugins::install(&s, &r.source, &r.target, r.name.as_deref()).await.map(Json)
}

#[derive(Deserialize)]
pub struct InspectReq {
    pub source: String,
    pub target: String,
}

pub async fn inspect(State(s): State<AppState>, Json(r): Json<InspectReq>) -> Answer {
    plugins::inspect(&s, &r.source, &r.target).await.map(Json)
}

pub async fn delete_plugin(State(s): State<AppState>, Path(name): Path<String>) -> Answer {
    plugins::delete(&s, &name).map(Json)
}

pub async fn get_config(State(s): State<AppState>, Path(name): Path<String>) -> Answer {
    plugins::get_config(&s, &name).map(Json)
}

pub async fn save_config(State(s): State<AppState>, Path(name): Path<String>, Json(body): Json<serde_json::Value>) -> Answer {
    plugins::save_config(&s, &name, &body).await.map(Json)
}

pub async fn delete_config(State(s): State<AppState>, Path(name): Path<String>) -> Answer {
    plugins::delete_config(&s, &name).map(Json)
}

