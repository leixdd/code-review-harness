//! The code reviewer's handlers. Each checks the request, then calls the
//! pipeline or the module's queries; no review logic lives here.

use super::model::{self, Checked, NewReview, ReviewJson, StoredRequest};
use super::{db, ReviewerState};
use crate::pipeline::{self, Request, Source};
use crate::server::http::{ApiError, ApiJson};
use crate::tools::report;
use axum::extract::{Path, State};
use axum::http::{header, StatusCode};
use axum::response::IntoResponse;
use axum::Json;
use serde_json::json;
use std::sync::Arc;
use uuid::Uuid;

type AppState = State<Arc<ReviewerState>>;

/// `GET /api/repos`: the checkouts a review may name (folders directly in
/// the repos folder that are git working trees), by name.
pub async fn list_repos(State(state): AppState) -> Result<Json<serde_json::Value>, ApiError> {
    let dir = state.repos_dir.clone();
    let names = tokio::task::spawn_blocking(move || {
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
            .unwrap_or_default();
        names.retain(|n| model::repo_path(&dir, n).is_some_and(|p| crate::shared::git::is_work_tree(&p)));
        names.sort();
        names
    })
    .await
    .map_err(|e| ApiError::internal("listing the checkouts", e))?;
    Ok(Json(json!({ "repos": names })))
}

/// The pipeline's request for a checked one; a checkout must exist.
fn to_request(state: &ReviewerState, checked: Checked, guidelines: Option<String>, checks: bool) -> Result<Request, ApiError> {
    let source = match checked {
        Checked::Diff { text } => Source::Diff { text },
        Checked::Repo { name, base, head } => {
            let Some(path) = model::repo_path(&state.repos_dir, &name) else {
                return Err(ApiError::bad_request(format!("There is no checkout called \"{name}\".")));
            };
            Source::Repo { path, base, head }
        }
    };
    Ok(Request { source, guidelines, checks })
}

/// `POST /api/estimates`: what the review would cost and which guidelines
/// it would use (with the notice when the defaults apply), before anything
/// is paid for. Nothing is stored.
pub async fn estimate(State(state): AppState, ApiJson(new): ApiJson<NewReview>) -> Result<Json<serde_json::Value>, ApiError> {
    let (checked, guidelines, checks) = model::check(&new).map_err(ApiError::bad_request)?;
    let request = to_request(&state, checked, guidelines, checks)?;
    let config = state.config.clone();
    let (estimate, used) = tokio::task::spawn_blocking(move || pipeline::estimate(&request, &config))
        .await
        .map_err(|e| ApiError::internal("estimating", e))?
        .map_err(|e| ApiError::bad_request(format!("{e:#}")))?;
    Ok(Json(json!({ "estimate": estimate, "guidelines": used })))
}

/// `POST /api/reviews`: queues a review. A pasted diff waits in a file of
/// the module's own until its review ends; it is never put in the database.
pub async fn create(State(state): AppState, ApiJson(new): ApiJson<NewReview>) -> Result<impl IntoResponse, ApiError> {
    let (checked, guidelines, checks) = model::check(&new).map_err(ApiError::bad_request)?;
    let id = Uuid::new_v4();
    let stored = match checked {
        Checked::Repo { name, base, head } => {
            if model::repo_path(&state.repos_dir, &name).is_none() {
                return Err(ApiError::bad_request(format!("There is no checkout called \"{name}\".")));
            }
            StoredRequest { repo: Some(name), base: Some(base), head, diff_file: None, guidelines, checks }
        }
        Checked::Diff { text } => {
            let file = format!("{id}.diff");
            tokio::fs::write(state.diffs_dir.join(&file), text).await.map_err(|e| ApiError::internal("saving the diff", e))?;
            StoredRequest { repo: None, base: None, head: None, diff_file: Some(file), guidelines, checks }
        }
    };
    let row = db::insert(&state.pool, id, &stored).await?;
    state.queued.notify_one();
    Ok((StatusCode::CREATED, Json(ReviewJson::from_row(row, true))))
}

/// `GET /api/reviews`: the newest 50, without their findings.
pub async fn list(State(state): AppState) -> Result<Json<serde_json::Value>, ApiError> {
    let rows = db::newest(&state.pool, 50).await?;
    let reviews: Vec<ReviewJson> = rows.into_iter().map(|r| ReviewJson::from_row(r, false)).collect();
    Ok(Json(json!({ "reviews": reviews })))
}

async fn find(state: &ReviewerState, id: &str) -> Result<db::ReviewRow, ApiError> {
    let id = Uuid::parse_str(id).map_err(|_| ApiError::not_found("review"))?;
    db::get(&state.pool, id).await?.ok_or_else(|| ApiError::not_found("review"))
}

/// `GET /api/reviews/{id}`.
pub async fn one(State(state): AppState, Path(id): Path<String>) -> Result<Json<ReviewJson>, ApiError> {
    Ok(Json(ReviewJson::from_row(find(&state, &id).await?, true)))
}

/// `GET /api/reviews/{id}/report`: the finished review as Markdown.
pub async fn report(State(state): AppState, Path(id): Path<String>) -> Result<impl IntoResponse, ApiError> {
    let row = find(&state, &id).await?;
    let Some(review) = row.result else { return Err(ApiError::bad_request("This review has not finished, so it has no report yet.")) };
    Ok(([(header::CONTENT_TYPE, "text/markdown; charset=utf-8")], report::markdown(&review.0)))
}
