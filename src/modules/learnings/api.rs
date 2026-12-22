//! The learnings module's handlers. Each checks the request, reads or
//! writes the module's table, and answers what `model` builds. A change,
//! once written, is published as `learnings.changed` `{id, repository,
//! change}`, and noted for the audit log: the repository, the learning's id
//! and what was changed, never a text.

use super::model::{self, Change, New, NewLearning, View};
use super::{db, Applied, LearningsState, Reviews};
use crate::server::access::{Actor, Note, Role};
use crate::server::http::{ApiError, ApiJson};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;
use uuid::Uuid;

type AppState = State<Arc<LearningsState>>;

fn learning_id(raw: &str) -> Result<Uuid, ApiError> {
    raw.parse().map_err(|_| ApiError::not_found("learning"))
}

fn changed(state: &LearningsState, note: &Note, id: Uuid, repository: &str, change: &str, detail: &str) {
    note.target(repository);
    note.detail(format!("learning {id}: {detail}"));
    state.events.publish("learnings.changed", json!({"id": id, "repository": repository, "change": change}));
}

/// The code reviewer's functions, or a 409: what a new learning is about
/// cannot be known without them.
fn reviews(state: &LearningsState) -> Result<&Reviews, ApiError> {
    state.reviews.as_ref().ok_or_else(|| ApiError::new(StatusCode::CONFLICT, "The code reviewer is off, so its reviews and repositories are not known and nothing can be dismissed now. Switch it on (REVIEWER_MODULES) and try again."))
}

/// What the learnings of these repositories did; `None` when not known.
async fn applied(state: &LearningsState, mut repositories: Vec<String>) -> Result<Option<Vec<Applied>>, ApiError> {
    repositories.sort();
    repositories.dedup();
    match &state.reviews {
        Some(_) if repositories.is_empty() => Ok(Some(Vec::new())),
        Some(r) => (r.applied)(repositories).await.map(Some).map_err(|e| ApiError::internal("reading what the learnings held back", format!("{e:#}"))),
        None => Ok(None),
    }
}

/// The answer to a change that is written: never an error, which would read
/// as a change that was not made. Without the counts when they cannot be read.
async fn written(state: &LearningsState, row: db::Row) -> Json<View> {
    let did = applied(state, vec![row.repository.to_lowercase()]).await.unwrap_or_default();
    Json(model::view(row, did.as_deref()))
}

async fn viewed(state: &LearningsState, row: db::Row) -> Result<Json<View>, ApiError> {
    let did = applied(state, vec![row.repository.to_lowercase()]).await?;
    Ok(Json(model::view(row, did.as_deref())))
}

/// `GET /api/learnings?repository=owner/name&review_id=`: the learnings
/// (all, or a repository's, or those made from a review's findings), newest
/// first, with what each held back; the repositories one can be added for.
pub async fn list(State(state): AppState, Query(q): Query<HashMap<String, String>>) -> Result<Json<Value>, ApiError> {
    let given = |k: &str| q.get(k).map(|v| v.trim()).filter(|v| !v.is_empty());
    let repository = given("repository");
    if let Some(r) = repository.filter(|r| !model::repository_ok(r)) {
        return Err(ApiError::bad_request(format!("\"{}\" is not a repository's full name (owner/name).", r.chars().take(80).collect::<String>())));
    }
    let review = given("review_id").map(|v| v.parse::<Uuid>()).transpose().map_err(|_| ApiError::bad_request("review_id is not a review's id."))?;
    let rows = db::list(&state.pool, repository, review).await?;
    let did = applied(&state, rows.iter().map(|r| r.repository.to_lowercase()).collect()).await?;
    let connected = match &state.reviews {
        Some(r) => Some((r.connected)().await.map_err(|e| ApiError::internal("reading the connected repositories", format!("{e:#}")))?),
        None => None,
    };
    let known = connected.is_some();
    let mut repositories = connected.unwrap_or_default();
    repositories.sort_by_key(|n| n.to_lowercase());
    let learnings: Vec<View> = rows.into_iter().map(|r| model::view(r, did.as_deref())).collect();
    Ok(Json(json!({
        "learnings": learnings,
        "repositories": repositories,
        "repositories_known": known,
        "limit_reason_chars": crate::shared::learnings::MAX_REASON,
        "limit_per_repository": db::MAX_PER_REPOSITORY,
    })))
}

/// `GET /api/learnings/{id}`.
pub async fn one(State(state): AppState, Path(id): Path<String>) -> Result<Json<View>, ApiError> {
    let row = db::one(&state.pool, learning_id(&id)?).await?.ok_or_else(|| ApiError::not_found("learning"))?;
    viewed(&state, row).await
}

/// The finding named, turned down.
async fn from_finding(state: &LearningsState, review: Uuid, finding: &str, n: &NewLearning) -> Result<New, ApiError> {
    let mut found = (reviews(state)?.finding)(review, finding.to_string())
        .await
        .map_err(|e| ApiError::internal("reading the review", format!("{e:#}")))?
        .ok_or_else(|| ApiError::not_found("finished review"))?;
    let finding = found.finding.take().ok_or_else(|| ApiError::not_found("finding"))?;
    model::from_finding(review, found, finding, n).map_err(ApiError::bad_request)
}

/// One typed by hand, for a connected repository: an admin's, since it can
/// hold back what no review has shown yet.
async fn by_hand(state: &LearningsState, actor: &Actor, n: &NewLearning) -> Result<New, ApiError> {
    if actor.role < Role::Admin {
        return Err(ApiError::new(StatusCode::FORBIDDEN, format!("Adding a learning by hand needs an admin: {} is {}. A reviewer dismisses a finding of a review.", actor.name, actor.role.a())));
    }
    let name = n.repository.as_deref().unwrap_or_default().trim();
    if !model::repository_ok(name) {
        return Err(ApiError::bad_request("Give review_id and finding_id, or repository (owner/name) and title."));
    }
    let connected = (reviews(state)?.connected)().await.map_err(|e| ApiError::internal("reading the connected repositories", format!("{e:#}")))?;
    let Some(name) = connected.into_iter().find(|r| r.eq_ignore_ascii_case(name)) else {
        return Err(ApiError::new(StatusCode::NOT_FOUND, format!("{name} is not a connected repository: connect it on the Repositories page first.")));
    };
    model::by_hand(name, n).map_err(ApiError::bad_request)
}

/// `POST /api/learnings`: a finding turned down for its repository
/// (`{review_id, finding_id, reason?, scope?}`), or a kind typed by hand
/// (`{repository, title, comment?, owasp?, cwe?, reason?, scope?}`). 201.
pub async fn add(State(state): AppState, actor: Actor, note: Note, ApiJson(n): ApiJson<NewLearning>) -> Result<impl IntoResponse, ApiError> {
    let new = match (n.review_id, n.finding_id.as_deref()) {
        (Some(review), Some(finding)) => from_finding(&state, review, finding, &n).await?,
        (None, None) => by_hand(&state, &actor, &n).await?,
        _ => return Err(ApiError::bad_request("Give both review_id and finding_id.")),
    };
    let row = match db::add(&state.pool, &new, actor.recorded()).await? {
        db::Added::Made(row) => *row,
        db::Added::Already => return Err(ApiError::new(StatusCode::CONFLICT, "This finding was dismissed for the repository already: change it on the Learnings page.")),
        db::Added::Full => return Err(ApiError::new(StatusCode::CONFLICT, format!("{} has {} learnings, the most a repository may have: remove some that no longer hold anything back.", new.repository, db::MAX_PER_REPOSITORY))),
    };
    let from = match (row.review_id, &row.finding_id) {
        (Some(review), Some(finding)) => format!("{finding} of review {review} dismissed"),
        _ => "added by hand".to_string(),
    };
    changed(&state, &note, row.id, &row.repository, "added", &from);
    Ok((StatusCode::CREATED, written(&state, row).await))
}

/// `PUT /api/learnings/{id}` `{reason?, scope?, enabled?}`: what is not
/// given stays.
pub async fn change(State(state): AppState, note: Note, Path(id): Path<String>, ApiJson(c): ApiJson<Change>) -> Result<Json<View>, ApiError> {
    let id = learning_id(&id)?;
    if c.reason.is_none() && c.scope.is_none() && c.enabled.is_none() {
        return Err(ApiError::bad_request("Give reason, scope or enabled to change."));
    }
    let reason = c.reason.as_deref().map(model::reason).transpose().map_err(ApiError::bad_request)?;
    let scope = c.scope.as_deref().map(crate::shared::learnings::check_scope).transpose().map_err(ApiError::bad_request)?;
    let row = db::change(&state.pool, id, reason.as_deref(), scope.as_deref(), c.enabled).await?.ok_or_else(|| ApiError::not_found("learning"))?;
    let what = [c.enabled.map(|on| if on { "switched on" } else { "switched off" }), reason.map(|_| "reason given"), scope.map(|_| "paths given")];
    changed(&state, &note, id, &row.repository, "updated", &what.into_iter().flatten().collect::<Vec<_>>().join(", "));
    Ok(written(&state, row).await)
}

/// `DELETE /api/learnings/{id}`: 204. The reviews it was applied in keep
/// its id.
pub async fn remove(State(state): AppState, note: Note, Path(id): Path<String>) -> Result<impl IntoResponse, ApiError> {
    let id = learning_id(&id)?;
    let repository = db::remove(&state.pool, id).await?.ok_or_else(|| ApiError::not_found("learning"))?;
    changed(&state, &note, id, &repository, "removed", "removed");
    Ok(StatusCode::NO_CONTENT)
}
