//! The insights module's handlers. Each checks the request, reads through
//! the functions the shell handed over and the module's own queries, and
//! answers what `model` works out. A mark, once written, is published as
//! `insights.feedback` (ids and the mark only).

use super::model::{self, Feedback, Mark, NewMark, Reaction};
use super::outcomes::{self, pull_key, FindingOutcome, Outcomes, PullKey, PullState};
use super::{db, InsightsState};
use crate::pipeline::record::ReviewRecord;
use crate::server::access::{Actor, Note};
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

/// The pull requests these records are of.
fn pulls_of(records: &[ReviewRecord]) -> Vec<(String, u64)> {
    let mut keys: Vec<(String, u64)> = records.iter().filter(|r| r.source == "pull").filter_map(|r| Some(pull_key(r.repository.as_deref()?, r.pull_number?))).collect();
    keys.sort();
    keys.dedup();
    keys
}

/// `records` with every other finished review of their pull requests
/// (`history`), each once: what outcomes are worked out from, so a finding
/// reads the same in a period's list as on its own, whatever the period,
/// and a record the history lacks is still there.
fn merged(records: &[ReviewRecord], history: Vec<ReviewRecord>) -> Vec<ReviewRecord> {
    let mut all = history;
    let seen: std::collections::HashSet<Uuid> = all.iter().map(|r| r.id).collect();
    all.extend(records.iter().filter(|r| !seen.contains(&r.id)).cloned());
    all
}

/// The records with every finished review of their pull requests (one
/// read for all of them), and whether that read left some out.
async fn with_history(state: &InsightsState, records: &[ReviewRecord]) -> Result<(Vec<ReviewRecord>, bool), ApiError> {
    let keys = pulls_of(records);
    let (history, more) = match &state.reviews {
        Some(reviews) if !keys.is_empty() => (reviews.of_pulls)(keys).await.map_err(|e| upstream("reading the pull requests' reviews", e))?,
        _ => (Vec::new(), false),
    };
    Ok((merged(records, history), more))
}

/// Marks and reactions of `records`' findings, and the outcomes worked out
/// from their pull requests' whole history; whether that history was cut.
async fn known(state: &InsightsState, records: &[ReviewRecord]) -> Result<(Known, bool), ApiError> {
    let ids: Vec<Uuid> = records.iter().map(|r| r.id).collect();
    let feedback = db::for_reviews(&state.pool, &ids).await?;
    let reactions = db::reactions_for(&state.pool, &ids).await?;
    let (all, cut) = with_history(state, records).await?;
    let outcomes = outcomes::outcomes(&all, &states_for(state, &all).await?);
    Ok((Known { feedback, reactions, outcomes }, cut))
}

/// The records of the reviews finished in the period, whether some were
/// left out (of the period, or of their pull requests' history), and what
/// is known of their findings.
async fn period(state: &InsightsState, days: i64) -> Result<(Vec<ReviewRecord>, bool, Known), ApiError> {
    let Some(reviews) = &state.reviews else { return Ok((Vec::new(), false, Known { feedback: Vec::new(), reactions: Vec::new(), outcomes: Outcomes::new() })) };
    let since = model::period_start(Utc::now(), days);
    let (records, more) = (reviews.finished_since)(since).await.map_err(|e| upstream("reading the reviews", e))?;
    let (known, cut) = known(state, &records).await?;
    Ok((records, more || cut, known))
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
    json!({"review_id": f.review_id, "finding_id": f.finding_id, "mark": f.mark, "marked_at": f.marked_at, "marked_by": f.marked_by, "source": "page"})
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

/// The rows of `GET /insights/findings`: each finding of `records`, newest
/// review first, by ids only.
fn finding_rows(records: &[ReviewRecord], k: &Known) -> Vec<Value> {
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
                "held_back": f.held_back,
                "withdrawn": f.withdrawn,
                "posted_by_hand": f.posted_by_hand,
                "mark": marks.get(&key),
                "reactions": reacted.get(&key).map(|(up, down)| json!({"up": up, "down": down})),
                "outcome": o.map(|o| o.outcome),
                "first": o.and_then(|o| o.first.clone()),
            }));
        }
    }
    list
}

/// `GET /api/insights/findings?days=30`: each finding of the reviews
/// finished in the period, by ids only, with the decision model's chance,
/// the second look's verdict, the page mark, the reactions and the outcome
/// (for calibrating on real pull requests later). No model text.
pub async fn findings(State(state): AppState, Query(q): Params) -> Result<Json<Value>, ApiError> {
    let days = model::days(q.get("days").map(String::as_str)).map_err(ApiError::bad_request)?;
    let (records, more, k) = period(&state, days).await?;
    Ok(Json(json!({"days": days, "reviews_available": state.reviews.is_some(), "truncated": more, "findings": finding_rows(&records, &k)})))
}

async fn one(state: &InsightsState, id: Uuid) -> Result<Option<ReviewRecord>, ApiError> {
    let Some(reviews) = &state.reviews else { return Ok(None) };
    (reviews.finished_one)(id).await.map_err(|e| upstream("reading the review", e))
}

/// One finished review, or 404.
async fn finished(state: &InsightsState, id: Uuid) -> Result<ReviewRecord, ApiError> {
    one(state, id).await?.ok_or_else(|| ApiError::not_found("finished review"))
}

/// `GET /api/insights/reviews/{id}`: one finished review's record, with
/// its marks, reactions and outcomes (from its pull request's history, as
/// in the lists).
pub async fn record(State(state): AppState, Path(id): Path<String>) -> Result<Json<Value>, ApiError> {
    let id = review_id(&id)?;
    let r = finished(&state, id).await?;
    let (k, _) = known(&state, std::slice::from_ref(&r)).await?;
    let marks: Vec<&Feedback> = k.feedback.iter().collect();
    let reactions: Vec<&Reaction> = k.reactions.iter().collect();
    Ok(Json(with_known(&r, &marks, &reactions, &k.outcomes)?))
}

/// `GET /api/insights/reviews/{id}/feedback`: the marks on a review's
/// findings given in the page, and apart, the reactions read on its posted
/// comments.
pub async fn feedback(State(state): AppState, Path(id): Path<String>) -> Result<Json<Value>, ApiError> {
    let id = review_id(&id)?;
    let marks = db::for_reviews(&state.pool, &[id]).await?;
    let reactions = db::reactions_for(&state.pool, &[id]).await?;
    Ok(Json(json!({"review_id": id, "feedback": marks.iter().map(mark_json).collect::<Vec<_>>(), "reactions": reactions.iter().map(reaction_json).collect::<Vec<_>>()})))
}

/// The answer of `GET /insights/reviews/{id}/outcomes` from what is known.
fn outcomes_json(r: &ReviewRecord, k: &Known, states: &HashMap<PullKey, PullState>, reads: Value) -> Value {
    let list: Vec<&FindingOutcome> = r.findings.iter().filter_map(|f| k.outcomes.get(&(r.id, f.id.clone()))).collect();
    let pull = match (&r.repository, r.pull_number) {
        (Some(repo), Some(n)) if r.source == "pull" => json!({"repository": repo, "number": n, "state": states.get(&pull_key(repo, n))}),
        _ => Value::Null,
    };
    json!({
        "review_id": r.id,
        "pull": pull,
        "outcomes": list,
        "reactions": k.reactions.iter().filter(|x| x.review_id == r.id).map(reaction_json).collect::<Vec<_>>(),
        "github_reads": reads,
    })
}

/// `GET /api/insights/reviews/{id}/outcomes`: what happened to each of a
/// finished review's findings afterwards, how that is known, its pull
/// request's state as last read, and the reactions read.
pub async fn review_outcomes(State(state): AppState, Path(id): Path<String>) -> Result<Json<Value>, ApiError> {
    let id = review_id(&id)?;
    let r = finished(&state, id).await?;
    let (k, _) = known(&state, std::slice::from_ref(&r)).await?;
    let states = states_for(&state, std::slice::from_ref(&r)).await?;
    Ok(Json(outcomes_json(&r, &k, &states, reads(&state))))
}

fn event(review: Uuid, finding: &str, mark: Option<Mark>, by: Option<&str>) -> Value {
    json!({"review_id": review, "finding_id": finding, "mark": mark, "marked_by": by})
}

/// `PUT /api/insights/reviews/{id}/findings/{finding}/feedback`
/// `{"mark": "useful"|"wrong"}`: marks a finding of a finished review.
pub async fn mark(State(state): AppState, actor: Actor, note: Note, Path((id, finding)): Path<(String, String)>, ApiJson(new): ApiJson<NewMark>) -> Result<Json<Feedback>, ApiError> {
    let id = review_id(&id)?;
    let Some(mark) = Mark::parse(new.mark.trim()) else { return Err(ApiError::bad_request("mark must be \"useful\" or \"wrong\".")) };
    if !model::finding_id_ok(&finding) {
        return Err(ApiError::not_found("finding"));
    }
    let r = one(&state, id).await?.ok_or_else(|| ApiError::not_found("finished review"))?;
    if !r.findings.iter().any(|f| f.id == finding) {
        return Err(ApiError::not_found("finding"));
    }
    let saved = db::set(&state.pool, id, &finding, mark, actor.recorded()).await?;
    note.target(format!("review {id}"));
    note.detail(format!("{finding}: {}", mark.name()));
    state.events.publish("insights.feedback", event(id, &finding, Some(mark), saved.marked_by.as_deref()));
    Ok(Json(saved))
}

/// `DELETE /api/insights/reviews/{id}/findings/{finding}/feedback`: takes
/// a mark back (204 whether or not there was one).
pub async fn unmark(State(state): AppState, note: Note, Path((id, finding)): Path<(String, String)>) -> Result<impl IntoResponse, ApiError> {
    let id = review_id(&id)?;
    if !model::finding_id_ok(&finding) {
        return Err(ApiError::not_found("finding"));
    }
    if db::delete(&state.pool, id, &finding).await? {
        state.events.publish("insights.feedback", event(id, &finding, None, None));
        note.target(format!("review {id}"));
        note.detail(&finding);
    } else {
        note.nothing();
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
        let f = |n: u128, id: &str| Feedback { review_id: Uuid::from_u128(n), finding_id: id.into(), mark: Mark::Useful, marked_at: at, marked_by: None };
        let all = [f(1, "f-1"), f(2, "f-1"), f(1, "f-2")];
        let by = by_review(all.iter().map(|x| (x.review_id, x)));
        assert_eq!(by[&Uuid::from_u128(1)].iter().map(|m| m.finding_id.as_str()).collect::<Vec<_>>(), ["f-1", "f-2"]);
        assert_eq!(by[&Uuid::from_u128(2)].len(), 1);
        assert!(!by.contains_key(&Uuid::from_u128(3)));
        // Each source says which it is.
        assert_eq!(mark_json(&all[0])["source"], "page");
        assert_eq!(reaction_json(&Reaction { review_id: Uuid::nil(), finding_id: "f-1".into(), up: 1, down: 0, read_at: at })["source"], "github");
    }

    fn rec(n: u128, m: i64, findings: &[&str], follow_up: Option<crate::pipeline::record::FollowUpRecord>) -> ReviewRecord {
        let t = chrono::DateTime::parse_from_rfc3339("2026-12-20T10:00:00Z").unwrap().with_timezone(&Utc) + Duration::minutes(m);
        let row = crate::pipeline::record::Row { id: Uuid::from_u128(n), status: "done".into(), created_at: t, started_at: Some(t), finished_at: Some(t), source: "pull".into(), repository: Some("Ann/Shop".into()), pull_number: Some(3), trigger: "auto".into(), cost_usd: None, follows: None, head_sha: Some(format!("h{n}")), posted_at: None, posted_url: None };
        let mut r = crate::pipeline::record::record(row, None, None, None);
        r.findings = findings.iter().map(|id| crate::pipeline::record::FindingRecord { id: id.to_string(), severity: "major".into(), tool: "review-changes".into(), verdict: Some("confirmed".into()), probability: Some(0.8), confidence: None, owasp: None, held_back: false, posted_by_hand: false, learning: None, withdrawn: false }).collect();
        r.follow_up = follow_up;
        r
    }

    /// Review 1 reports f-1; review 2, a day later, finds its lines changed.
    fn two() -> (ReviewRecord, ReviewRecord) {
        use crate::pipeline::record::{EarlierRef, FollowUpRecord};
        let changed = EarlierRef { review_id: Uuid::from_u128(1).to_string(), finding_id: "f-1".into() };
        let later = FollowUpRecord { follows: Some(Uuid::from_u128(1)), whole: false, already_reported: vec![], lines_changed: vec![changed], carried: vec![] };
        (rec(1, 0, &["f-1"], None), rec(2, 24 * 60, &[], Some(later)))
    }

    #[test]
    fn a_finding_reads_the_same_in_a_list_whose_period_misses_its_follow_up_and_alone() {
        let (first, later) = two();
        // A period with only the first review, merged with the pull
        // request's history, gives the outcome the review alone gives.
        assert_eq!(pulls_of(std::slice::from_ref(&first)), [("ann/shop".to_string(), 3)]);
        let in_list = outcomes::outcomes(&merged(std::slice::from_ref(&first), vec![first.clone(), later.clone()]), &HashMap::new());
        let alone = outcomes::outcomes(&merged(std::slice::from_ref(&first), vec![later.clone()]), &HashMap::new());
        let key = (Uuid::from_u128(1), "f-1".to_string());
        assert_eq!((in_list[&key].outcome, alone[&key].outcome), (outcomes::Outcome::Addressed, outcomes::Outcome::Addressed));
        // A record the history lacks (cut, or read between two writes) is kept, once.
        let all = merged(&[first.clone(), later.clone()], vec![later.clone()]);
        assert_eq!(all.iter().map(|r| r.id.as_u128()).collect::<Vec<_>>(), [2, 1]);
        // Not a pull request: no history asked for.
        let mut pasted = first.clone();
        pasted.source = "pasted".into();
        assert!(pulls_of(&[pasted]).is_empty());
    }

    #[test]
    fn the_answers_carry_outcomes_marks_reactions_and_no_model_text() {
        let (first, later) = two();
        let at = Utc::now();
        let found = outcomes::outcomes(&[first.clone(), later], &HashMap::new());
        let k = Known {
            feedback: vec![Feedback { review_id: first.id, finding_id: "f-1".into(), mark: Mark::Wrong, marked_at: at, marked_by: Some("ann".into()) }],
            reactions: vec![Reaction { review_id: first.id, finding_id: "f-1".into(), up: 3, down: 0, read_at: at }],
            outcomes: found,
        };
        let marks: Vec<&Feedback> = k.feedback.iter().collect();
        let reactions: Vec<&Reaction> = k.reactions.iter().collect();
        let v = with_known(&first, &marks, &reactions, &k.outcomes).unwrap();
        assert_eq!((v["outcomes"][0]["outcome"].as_str(), v["feedback"][0]["source"].as_str(), v["feedback"][0]["marked_by"].as_str(), v["reactions"][0]["source"].as_str()), (Some("addressed"), Some("page"), Some("ann"), Some("github")));
        // A page mark and a disagreeing reaction: both there, apart.
        assert_eq!((v["feedback"][0]["mark"].as_str(), v["reactions"][0]["up"].as_u64()), (Some("wrong"), Some(3)));
        let rows = finding_rows(std::slice::from_ref(&first), &k);
        assert_eq!(rows.len(), 1);
        let r = &rows[0];
        assert_eq!((r["finding_id"].as_str(), r["chance"].as_f64(), r["verdict"].as_str(), r["mark"].as_str(), r["outcome"].as_str()), (Some("f-1"), Some(0.8), Some("confirmed"), Some("wrong"), Some("addressed")));
        assert_eq!(r["reactions"], json!({"up": 3, "down": 0}));
        let o = outcomes_json(&first, &k, &HashMap::new(), json!({}));
        assert_eq!((o["pull"]["repository"].as_str(), o["pull"]["number"].as_u64(), o["pull"]["state"].is_null()), (Some("Ann/Shop"), Some(3), true));
        assert_eq!(o["outcomes"][0]["told_by"].as_str(), Some(Uuid::from_u128(2).to_string().as_str()));
        // A record carries ids and counts only: no titles, paths or comments.
        for text in [v.to_string(), o.to_string(), json!(rows).to_string()] {
            assert!(!text.contains("title") && !text.contains("comment") && !text.contains(".ts"), "{text}");
        }
    }
}
