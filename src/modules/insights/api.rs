//! The insights module's handlers. Each checks the request, reads through
//! the functions the shell handed over and the module's own queries, and
//! answers what `model` works out. A mark, once written, is published as
//! `insights.feedback` (ids and the mark only).

use super::model::{self, Feedback, Mark, NewMark, Reaction};
use super::outcomes::{self, pull_key, FindingOutcome, Outcomes, PullKey, PullState};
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

/// What is known about the findings of some records besides the records:
/// page marks, reactions read from the git host, outcomes.
struct Known {
    feedback: Vec<Feedback>,
    reactions: Vec<Reaction>,
    outcomes: Outcomes,
}

/// The pull requests' states as stored, for these records.
async fn states_for(state: &InsightsState, records: &[ReviewRecord]) -> Result<HashMap<PullKey, PullState>, ApiError> {
    let mut keys: Vec<PullKey> = records.iter().filter_map(|r| Some(pull_key(r.repository.as_deref()?, r.pull_number?))).collect();
    keys.sort();
    keys.dedup();
    Ok(db::pull_states(&state.pool, &keys).await?.into_iter().map(|s| (pull_key(&s.repository, s.number), s)).collect())
}

/// Marks, reactions and outcomes of `records`' findings; the outcomes are
/// worked out from `records` (which should hold the later reviews too).
async fn known(state: &InsightsState, records: &[ReviewRecord]) -> Result<Known, ApiError> {
    let ids: Vec<Uuid> = records.iter().map(|r| r.id).collect();
    let feedback = db::for_reviews(&state.pool, &ids).await?;
    let reactions = db::reactions_for(&state.pool, &ids).await?;
    let outcomes = outcomes::outcomes(records, &states_for(state, records).await?);
    Ok(Known { feedback, reactions, outcomes })
}

/// The records of the reviews finished in the period, whether some were
/// left out, and what is known of their findings.
async fn period(state: &InsightsState, days: i64) -> Result<(Vec<ReviewRecord>, bool, Known), ApiError> {
    let Some(reviews) = &state.reviews else { return Ok((Vec::new(), false, Known { feedback: Vec::new(), reactions: Vec::new(), outcomes: Outcomes::new() })) };
    let since = model::period_start(Utc::now(), days);
    let (records, more) = (reviews.finished_since)(since).await.map_err(|e| upstream("reading the reviews", e))?;
    let known = known(state, &records).await?;
    Ok((records, more, known))
}

fn reads(state: &InsightsState) -> Value {
    match &state.reads {
        Some(r) if state.reviews.is_some() => r.describe(),
        _ => json!({"reactions_mins": 0, "reactions_days": 0, "pull_states_mins": 0}),
    }
}

/// `GET /api/insights?days=30`: the dashboard, with how often GitHub is
/// read for outcomes and reactions (`github_reads`).
pub async fn dashboard(State(state): AppState, Query(q): Params) -> Result<Json<Value>, ApiError> {
    let days = model::days(q.get("days").map(String::as_str)).map_err(ApiError::bad_request)?;
    let (records, more, k) = period(&state, days).await?;
    let d = model::dashboard(&records, model::Facts { feedback: &k.feedback, reactions: &k.reactions, outcomes: &k.outcomes }, days, Utc::now(), state.reviews.is_some(), more);
    let mut v = serde_json::to_value(d).map_err(|e| ApiError::internal("writing the dashboard", e))?;
    if let Value::Object(o) = &mut v {
        o.insert("github_reads".into(), reads(&state));
    }
    Ok(Json(v))
}

/// The marks, reactions and outcomes grouped by review, once.
fn by_review<'a, T>(items: impl Iterator<Item = (Uuid, &'a T)>) -> HashMap<Uuid, Vec<&'a T>> {
    let mut by: HashMap<Uuid, Vec<&T>> = HashMap::new();
    for (id, item) in items {
        by.entry(id).or_default().push(item);
    }
    by
}

fn mark_json(f: &Feedback) -> Value {
    json!({"finding_id": f.finding_id, "mark": f.mark, "marked_at": f.marked_at, "source": "page"})
}

fn reaction_json(r: &Reaction) -> Value {
    json!({"finding_id": r.finding_id, "up": r.up, "down": r.down, "read_at": r.read_at, "source": "github"})
}

/// A record as answered: the record with its marks (`feedback`, source
/// `page`), the reactions read on its posted comments (`reactions`, source
/// `github`) and its findings' outcomes. A record that cannot be written
/// as JSON is an error, never a silent `null`.
fn with_known(r: &ReviewRecord, marks: &[&Feedback], reactions: &[&Reaction], outcomes: &Outcomes) -> Result<Value, ApiError> {
    let mut v = serde_json::to_value(r).map_err(|e| ApiError::internal("writing a review's record", e))?;
    let found: Vec<&FindingOutcome> = r.findings.iter().filter_map(|f| outcomes.get(&(r.id, f.id.clone()))).collect();
    if let Value::Object(o) = &mut v {
        o.insert("feedback".into(), Value::Array(marks.iter().map(|f| mark_json(f)).collect()));
        o.insert("reactions".into(), Value::Array(reactions.iter().map(|x| reaction_json(x)).collect()));
        o.insert("outcomes".into(), serde_json::to_value(found).map_err(|e| ApiError::internal("writing outcomes", e))?);
    }
    Ok(v)
}

/// `GET /api/insights/reviews?days=30`: each review finished in the
/// period, newest first, as its record with its marks, reactions and outcomes.
pub async fn records(State(state): AppState, Query(q): Params) -> Result<Json<Value>, ApiError> {
    let days = model::days(q.get("days").map(String::as_str)).map_err(ApiError::bad_request)?;
    let (records, more, k) = period(&state, days).await?;
    let marks = by_review(k.feedback.iter().map(|f| (f.review_id, f)));
    let reacted = by_review(k.reactions.iter().map(|x| (x.review_id, x)));
    let list = records
        .iter()
        .rev()
        .map(|r| with_known(r, marks.get(&r.id).map(Vec::as_slice).unwrap_or_default(), reacted.get(&r.id).map(Vec::as_slice).unwrap_or_default(), &k.outcomes))
        .collect::<Result<Vec<Value>, ApiError>>()?;
    Ok(Json(json!({"days": days, "reviews_available": state.reviews.is_some(), "truncated": more, "reviews": list})))
}

/// One finished review and every finished review of its pull request (for
/// a pull request review), what its outcomes are worked out from.
async fn with_its_pull(state: &InsightsState, id: Uuid) -> Result<(ReviewRecord, Vec<ReviewRecord>), ApiError> {
    let r = one(state, id).await?.ok_or_else(|| ApiError::not_found("finished review"))?;
    let all = match (&state.reviews, &r.repository, r.pull_number) {
        (Some(reviews), Some(repo), Some(n)) if r.source == "pull" => (reviews.of_pull)(repo.clone(), n).await.map_err(|e| upstream("reading the pull request's reviews", e))?,
        _ => Vec::new(),
    };
    Ok((r, all))
}

/// `GET /api/insights/findings?days=30`: each finding of the reviews
/// finished in the period, by ids only, with the decision model's chance,
/// the second look's verdict, the page mark, the reactions and the outcome
/// (for calibrating on real pull requests later). No model text.
pub async fn findings(State(state): AppState, Query(q): Params) -> Result<Json<Value>, ApiError> {
    let days = model::days(q.get("days").map(String::as_str)).map_err(ApiError::bad_request)?;
    let (records, more, k) = period(&state, days).await?;
    let marks = model::marks(&k.feedback);
    let reacted = model::reactions(&k.reactions);
    let mut list = Vec::new();
    for r in records.iter().rev() {
        for f in &r.findings {
            let key = (r.id, f.id.clone());
            let o = k.outcomes.get(&key);
            list.push(json!({
                "review_id": r.id,
                "finding_id": f.id,
                "finished_at": r.finished_at,
                "repository": r.repository,
                "pull_number": r.pull_number,
                "severity": f.severity,
                "tool": f.tool,
                "verdict": f.verdict,
                "chance": f.probability,
                "mark": marks.get(&key),
                "reactions": reacted.get(&key).map(|(up, down)| json!({"up": up, "down": down})),
                "outcome": o.map(|o| o.outcome),
                "first": o.and_then(|o| o.first.clone()),
            }));
        }
    }
    Ok(Json(json!({"days": days, "reviews_available": state.reviews.is_some(), "truncated": more, "findings": list})))
}

async fn one(state: &InsightsState, id: Uuid) -> Result<Option<ReviewRecord>, ApiError> {
    let Some(reviews) = &state.reviews else { return Ok(None) };
    (reviews.finished_one)(id).await.map_err(|e| upstream("reading the review", e))
}

/// `GET /api/insights/reviews/{id}`: one finished review's record, with
/// its marks, reactions and outcomes.
pub async fn record(State(state): AppState, Path(id): Path<String>) -> Result<Json<Value>, ApiError> {
    let id = review_id(&id)?;
    let (r, pull) = with_its_pull(&state, id).await?;
    let all = if pull.iter().any(|x| x.id == id) { pull } else { vec![r.clone()] };
    let k = known(&state, &all).await?;
    let marks: Vec<&Feedback> = k.feedback.iter().filter(|f| f.review_id == id).collect();
    let reactions: Vec<&Reaction> = k.reactions.iter().filter(|x| x.review_id == id).collect();
    Ok(Json(with_known(&r, &marks, &reactions, &k.outcomes)?))
}

/// `GET /api/insights/reviews/{id}/feedback`: the marks on a review's
/// findings given in the page, and apart, the reactions read on its posted
/// comments.
pub async fn feedback(State(state): AppState, Path(id): Path<String>) -> Result<Json<Value>, ApiError> {
    let id = review_id(&id)?;
    let marks = db::for_reviews(&state.pool, &[id]).await?;
    let reactions = db::reactions_for(&state.pool, &[id]).await?;
    Ok(Json(json!({"review_id": id, "feedback": marks, "reactions": reactions.iter().map(reaction_json).collect::<Vec<_>>()})))
}

/// `GET /api/insights/reviews/{id}/outcomes`: what happened to each of a
/// finished review's findings afterwards, how that is known, its pull
/// request's state as last read, and the reactions read.
pub async fn review_outcomes(State(state): AppState, Path(id): Path<String>) -> Result<Json<Value>, ApiError> {
    let id = review_id(&id)?;
    let (r, pull) = with_its_pull(&state, id).await?;
    let states = states_for(&state, std::slice::from_ref(&r)).await?;
    let all = if pull.iter().any(|x| x.id == id) { pull } else { vec![r.clone()] };
    let found = outcomes::outcomes(&all, &states);
    let list: Vec<&FindingOutcome> = r.findings.iter().filter_map(|f| found.get(&(id, f.id.clone()))).collect();
    let reactions = db::reactions_for(&state.pool, &[id]).await?;
    let pull = match (&r.repository, r.pull_number) {
        (Some(repo), Some(n)) if r.source == "pull" => json!({"repository": repo, "number": n, "state": states.get(&pull_key(repo, n))}),
        _ => Value::Null,
    };
    Ok(Json(json!({
        "review_id": id,
        "pull": pull,
        "outcomes": list,
        "reactions": reactions.iter().map(reaction_json).collect::<Vec<_>>(),
        "github_reads": reads(&state),
    })))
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
        let all = [f(1, "f-1"), f(2, "f-1"), f(1, "f-2")];
        let by = by_review(all.iter().map(|x| (x.review_id, x)));
        assert_eq!(by[&Uuid::from_u128(1)].iter().map(|m| m.finding_id.as_str()).collect::<Vec<_>>(), ["f-1", "f-2"]);
        assert_eq!(by[&Uuid::from_u128(2)].len(), 1);
        assert!(!by.contains_key(&Uuid::from_u128(3)));
        // Each source says which it is.
        assert_eq!(mark_json(&all[0])["source"], "page");
        assert_eq!(reaction_json(&Reaction { review_id: Uuid::nil(), finding_id: "f-1".into(), up: 1, down: 0, read_at: at })["source"], "github");
    }
}
