//! The insights module's handlers. Each checks the request, reads through
//! the functions the shell handed over and the module's own queries, and
//! answers what `model` works out. A mark, once written, is published as
//! `insights.feedback` (ids and the mark only).

use super::model::{self, Feedback, Mark, NewMark};
use super::{db, InsightsState};
use crate::pipeline::record::ReviewRecord;
use crate::server::http::{ApiError, ApiJson};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use chrono::{Duration, Utc};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;
use uuid::Uuid;

type AppState = State<Arc<InsightsState>>;
type Params = Query<HashMap<String, String>>;

fn review_id(text: &str) -> Result<Uuid, ApiError> {
    Uuid::parse_str(text).map_err(|_| ApiError::not_found("review"))
}

fn upstream(context: &str, e: anyhow::Error) -> ApiError {
    ApiError::internal(context, format!("{e:#}"))
}

/// The records of the reviews finished in the period, whether some were
/// left out, and their marks.
async fn period(state: &InsightsState, days: i64) -> Result<(Vec<ReviewRecord>, bool, Vec<Feedback>), ApiError> {
    let Some(reviews) = &state.reviews else { return Ok((Vec::new(), false, Vec::new())) };
    let since = model::period_start(Utc::now(), days);
    let (records, more) = (reviews.finished_since)(since).await.map_err(|e| upstream("reading the reviews", e))?;
    let ids: Vec<Uuid> = records.iter().map(|r| r.id).collect();
    let feedback = db::for_reviews(&state.pool, &ids).await?;
    Ok((records, more, feedback))
}

/// `GET /api/insights?days=30`: the dashboard.
pub async fn dashboard(State(state): AppState, Query(q): Params) -> Result<Json<model::Dashboard>, ApiError> {
    let days = model::days(q.get("days").map(String::as_str)).map_err(ApiError::bad_request)?;
    let (records, more, feedback) = period(&state, days).await?;
    Ok(Json(model::dashboard(&records, &feedback, days, Utc::now(), state.reviews.is_some(), more)))
}

/// The marks grouped by review, once.
fn by_review(feedback: &[Feedback]) -> HashMap<Uuid, Vec<&Feedback>> {
    let mut by: HashMap<Uuid, Vec<&Feedback>> = HashMap::new();
    for f in feedback {
        by.entry(f.review_id).or_default().push(f);
    }
    by
}

/// A record as answered: the record with its marks. A record that cannot
/// be written as JSON is an error, never a silent `null`.
fn with_marks(r: &ReviewRecord, marks: &[&Feedback]) -> Result<Value, ApiError> {
    let mut v = serde_json::to_value(r).map_err(|e| ApiError::internal("writing a review's record", e))?;
    let marks: Vec<Value> = marks.iter().map(|f| json!({"finding_id": f.finding_id, "mark": f.mark, "marked_at": f.marked_at})).collect();
    if let Value::Object(o) = &mut v {
        o.insert("feedback".into(), Value::Array(marks));
    }
    Ok(v)
}

/// `GET /api/insights/reviews?days=30`: each review finished in the
/// period, newest first, as its record with its marks.
pub async fn records(State(state): AppState, Query(q): Params) -> Result<Json<Value>, ApiError> {
    let days = model::days(q.get("days").map(String::as_str)).map_err(ApiError::bad_request)?;
    let (records, more, feedback) = period(&state, days).await?;
    let by = by_review(&feedback);
    let list = records.iter().rev().map(|r| with_marks(r, by.get(&r.id).map(Vec::as_slice).unwrap_or_default())).collect::<Result<Vec<Value>, ApiError>>()?;
    Ok(Json(json!({"days": days, "reviews_available": state.reviews.is_some(), "truncated": more, "reviews": list})))
}

async fn one(state: &InsightsState, id: Uuid) -> Result<Option<ReviewRecord>, ApiError> {
    let Some(reviews) = &state.reviews else { return Ok(None) };
    (reviews.finished_one)(id).await.map_err(|e| upstream("reading the review", e))
}

/// `GET /api/insights/reviews/{id}`: one finished review's record.
pub async fn record(State(state): AppState, Path(id): Path<String>) -> Result<Json<Value>, ApiError> {
    let id = review_id(&id)?;
    let r = one(&state, id).await?.ok_or_else(|| ApiError::not_found("finished review"))?;
    let feedback = db::for_reviews(&state.pool, &[id]).await?;
    let marks: Vec<&Feedback> = feedback.iter().collect();
    Ok(Json(with_marks(&r, &marks)?))
}

/// `GET /api/insights/reviews/{id}/feedback`: the marks on a review's findings.
pub async fn feedback(State(state): AppState, Path(id): Path<String>) -> Result<Json<Value>, ApiError> {
    let id = review_id(&id)?;
    let marks = db::for_reviews(&state.pool, &[id]).await?;
    Ok(Json(json!({"review_id": id, "feedback": marks})))
}

fn event(review: Uuid, finding: &str, mark: Option<Mark>) -> Value {
    json!({"review_id": review, "finding_id": finding, "mark": mark})
}

/// `PUT /api/insights/reviews/{id}/findings/{finding}/feedback`
/// `{"mark": "useful"|"wrong"}`: marks a finding of a finished review.
pub async fn mark(State(state): AppState, Path((id, finding)): Path<(String, String)>, ApiJson(new): ApiJson<NewMark>) -> Result<Json<Feedback>, ApiError> {
    let id = review_id(&id)?;
    let Some(mark) = Mark::parse(new.mark.trim()) else { return Err(ApiError::bad_request("mark must be \"useful\" or \"wrong\".")) };
    if !model::finding_id_ok(&finding) {
        return Err(ApiError::not_found("finding"));
    }
    let r = one(&state, id).await?.ok_or_else(|| ApiError::not_found("finished review"))?;
    if !r.findings.iter().any(|f| f.id == finding) {
        return Err(ApiError::not_found("finding"));
    }
    let saved = db::set(&state.pool, id, &finding, mark).await?;
    state.events.publish("insights.feedback", event(id, &finding, Some(mark)));
    Ok(Json(saved))
}

/// `DELETE /api/insights/reviews/{id}/findings/{finding}/feedback`: takes
/// a mark back (204 whether or not there was one).
pub async fn unmark(State(state): AppState, Path((id, finding)): Path<(String, String)>) -> Result<impl IntoResponse, ApiError> {
    let id = review_id(&id)?;
    if !model::finding_id_ok(&finding) {
        return Err(ApiError::not_found("finding"));
    }
    if db::delete(&state.pool, id, &finding).await? {
        state.events.publish("insights.feedback", event(id, &finding, None));
    }
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/metrics`: the server's health now.
pub async fn metrics(State(state): AppState) -> Result<Json<Value>, ApiError> {
    let now = Utc::now();
    let (queue, hour, day, truncated) = match &state.reviews {
        Some(reviews) => {
            let queue = (reviews.queue_now)().await.map_err(|e| upstream("reading the queue", e))?;
            let (records, more) = (reviews.finished_since)(now - Duration::days(1)).await.map_err(|e| upstream("reading the reviews", e))?;
            (Some(queue), Some(model::window(&records, now - Duration::hours(1))), Some(model::window(&records, now - Duration::days(1))), more)
        }
        None => (None, None, None, false),
    };
    Ok(Json(json!({
        "at": now,
        "reviews_available": state.reviews.is_some(),
        "queue": queue,
        "last_hour": hour,
        "last_day": day,
        "truncated": truncated,
        "github": {"rate_limit": crate::shared::github::last_rate_limit()},
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_are_grouped_once_per_review() {
        let at = Utc::now();
        let f = |n: u128, id: &str| Feedback { review_id: Uuid::from_u128(n), finding_id: id.into(), mark: Mark::Useful, marked_at: at };
        let all = vec![f(1, "f-1"), f(2, "f-1"), f(1, "f-2")];
        let by = by_review(&all);
        assert_eq!(by[&Uuid::from_u128(1)].iter().map(|m| m.finding_id.as_str()).collect::<Vec<_>>(), ["f-1", "f-2"]);
        assert_eq!(by[&Uuid::from_u128(2)].len(), 1);
        assert!(!by.contains_key(&Uuid::from_u128(3)));
    }
}
