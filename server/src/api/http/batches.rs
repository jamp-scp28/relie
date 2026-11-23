use super::Answer;
use crate::app::{batches, AppState};
use axum::{
    extract::{Path, Query, State},
    Json,
};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListQuery {
    pub goal_id: Option<i64>,
}

pub async fn list(State(s): State<AppState>, Query(q): Query<ListQuery>) -> Answer {
    Ok(Json(batches::list(&s, q.goal_id)?))
}

pub async fn get(State(s): State<AppState>, Path(id): Path<i64>) -> Answer {
    Ok(Json(batches::get(&s, id)?))
}

pub async fn create(State(s): State<AppState>, Json(body): Json<batches::StartBatchRequest>) -> Answer {
    Ok(Json(batches::start_batch(&s, body).await?))
}

pub async fn merge(State(s): State<AppState>, Path(id): Path<i64>) -> Answer {
    Ok(Json(batches::merge_batch_to_base(&s, id).await?))
}

pub async fn cancel(State(s): State<AppState>, Path(id): Path<i64>) -> Answer {
    Ok(Json(batches::cancel_batch(&s, id).await?))
}

pub async fn resolve(State(s): State<AppState>, Path(id): Path<i64>) -> Answer {
    Ok(Json(batches::resolve_batch(&s, id).await?))
}
