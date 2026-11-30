use super::Answer;
use crate::app::{batches, review, AppState};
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

pub async fn list_reviews(State(s): State<AppState>, Path(id): Path<i64>) -> Answer {
    Ok(Json(review::list_reviews(&s, id)?))
}

pub async fn start_review(
    State(s): State<AppState>,
    Path(id): Path<i64>,
    body: Option<Json<review::StartReviewRequest>>,
) -> Answer {
    let req = body.map(|b| b.0).unwrap_or_default();
    Ok(Json(review::start_review(&s, id, req).await?))
}

pub async fn fix(
    State(s): State<AppState>,
    Path(id): Path<i64>,
    body: Option<Json<review::FixWaveRequest>>,
) -> Answer {
    let review_id = body.and_then(|b| b.0.review_id);
    Ok(Json(review::spawn_fix_wave(&s, id, review_id).await?))
}

pub async fn review_profiles(State(s): State<AppState>) -> Answer {
    Ok(Json(review::list_profiles(&s)))
}
