//! Findings the model withdrew after a reply (decision 0043): kept by the
//! review that first reported each, so a follow-up that finds one again
//! knows it. Apart from people's marks. The merge check goes on counting
//! one until an admin confirms the withdrawal here, or whoever can comment
//! could talk the check open. Found again on lines that changed, it is no
//! longer withdrawn.

use super::{api, check, db, notify, ReviewerState};
use crate::server::access::{Actor, Note};
use crate::server::http::ApiError;
use crate::shared::merge_check::{first_reported, First};
use crate::shared::types::{Review, Severity};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use sqlx::{PgConnection, PgExecutor, PgPool};
use std::sync::Arc;
use uuid::Uuid;

/// Whether a finding is withdrawn already, by the review that first
/// reported it.
pub async fn of(pool: &PgPool, review: Uuid, finding: &str) -> sqlx::Result<bool> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM withdrawals WHERE review_id = $1 AND finding_id = $2 AND found_again_in IS NULL)").bind(review).bind(finding).fetch_one(pool).await
}

/// Whether a review that finished since the model was asked for this reply
/// found the finding again on changed lines: what it saw is then old, and a
/// withdrawal made of it would outlive the finding coming back.
pub async fn came_back(db: impl PgExecutor<'_>, review: Uuid, finding: &str, reply: Uuid) -> sqlx::Result<bool> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM replies r JOIN reviews v ON v.repository_id = r.repository_id AND v.pr_number = r.pr_number
         WHERE r.id = $3 AND v.status = 'done' AND v.finished_at > COALESCE(r.asked_at, r.noticed_at)
           AND v.result->'follow_up'->'already_reported' @> jsonb_build_array(jsonb_build_object('review_id', $1::text, 'earlier_id', $2::text, 'lines_changed', true)))",
    )
    .bind(review.to_string())
    .bind(finding)
    .bind(reply)
    .fetch_one(db)
    .await
}

/// False when it was withdrawn before.
pub async fn insert(tx: &mut PgConnection, review: Uuid, finding: &str, reply: Uuid) -> sqlx::Result<bool> {
    Ok(sqlx::query("INSERT INTO withdrawals (review_id, finding_id, reply_id) VALUES ($1, $2, $3) ON CONFLICT (review_id, finding_id) DO UPDATE
         SET reply_id = excluded.reply_id, withdrawn_at = now(), confirmed_at = NULL, confirmed_by = NULL, found_again_in = NULL WHERE withdrawals.found_again_in IS NOT NULL").bind(review).bind(finding).bind(reply).execute(tx).await?.rows_affected() == 1)
}

#[derive(sqlx::FromRow)]
struct Row {
    review_id: Uuid,
    finding_id: String,
    withdrawn_at: DateTime<Utc>,
    confirmed_at: Option<DateTime<Utc>>,
    confirmed_by: Option<String>,
    reason: Option<String>,
    evidence: Option<String>,
    author: String,
    answer_url: Option<String>,
    handled_by: Option<String>,
}

async fn rows(pool: &PgPool, firsts: &[First]) -> sqlx::Result<Vec<Row>> {
    let (reviews, findings): (Vec<Uuid>, Vec<String>) = firsts.iter().filter_map(|f| Some((Uuid::parse_str(&f.review_id).ok()?, f.finding.id.clone()))).unzip();
    if reviews.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT w.review_id, w.finding_id, w.withdrawn_at, w.confirmed_at, w.confirmed_by, r.reason, r.evidence, r.author, r.answer_url, r.handled_by
         FROM withdrawals w JOIN replies r ON r.id = w.reply_id WHERE w.found_again_in IS NULL AND (w.review_id, w.finding_id) IN (SELECT * FROM unnest($1::uuid[], $2::text[])) ORDER BY w.confirmed_at, w.withdrawn_at",
    )
    .bind(reviews)
    .bind(findings)
    .fetch_all(pool)
    .await
}

/// Which of the findings a review knows of are withdrawn and confirmed by a
/// person, which the merge check no longer counts: by the review and id each
/// was first reported under, the first confirmed first.
pub async fn confirmed(pool: &PgPool, id: Uuid, review: &Review) -> sqlx::Result<Vec<(String, String)>> {
    let found = rows(pool, &first_reported(review, &id.to_string())).await?;
    Ok(found.into_iter().filter(|w| w.confirmed_at.is_some()).map(|w| (w.review_id.to_string(), w.finding_id)).collect())
}

/// The withdrawn findings a review knows of, for its page: its own with
/// their id in it, and earlier ones it did not find again (`finding_id`
/// null).
pub async fn shown(pool: &PgPool, row: &db::ReviewRow) -> sqlx::Result<Vec<Value>> {
    let Some(review) = &row.result else { return Ok(Vec::new()) };
    let firsts = first_reported(&review.0, &row.id.to_string());
    let line: Option<Severity> = db::rules_of_review(pool, row.id).await?.and_then(|r| r.fail_check_at);
    let rows = rows(pool, &firsts).await?;
    let mut out: Vec<Value> = Vec::new();
    for w in rows {
        let Some(f) = firsts.iter().find(|f| f.review_id == w.review_id.to_string() && f.finding.id == w.finding_id) else { continue };
        out.push(json!({
            "finding_id": f.here,
            "first": { "review_id": w.review_id, "finding_id": w.finding_id },
            "file": f.finding.file, "line": f.finding.line, "title": f.finding.title, "severity": f.finding.severity,
            "reason": w.reason, "evidence": w.evidence, "after": w.author, "url": w.answer_url, "sent_by": w.handled_by,
            "withdrawn_at": w.withdrawn_at, "confirmed_at": w.confirmed_at, "confirmed_by": w.confirmed_by,
            // Still counted by the merge check, at the repository's line now.
            "counts": w.confirmed_at.is_none() && line.is_some_and(|l| f.finding.severity <= l),
        }));
    }
    Ok(out)
}

/// `POST /api/reviews/{id}/findings/{finding}/withdrawal/confirm`: a person
/// agrees that the finding does not hold: the merge check of its pull
/// request no longer counts it. An admin's: `ROUTES` declares the role, and
/// the shell's guard (`server/guard.rs`, decision 0036) refuses everybody
/// else before this runs, as for every route.
pub async fn confirm(State(state): State<Arc<ReviewerState>>, actor: Actor, note: Note, Path((id, finding)): Path<(String, String)>) -> Result<Json<Value>, ApiError> {
    let row = api::find(&state, &id).await?;
    let own = row.id.to_string();
    let firsts = row.result.as_ref().map(|r| first_reported(&r.0, &own)).unwrap_or_default();
    let first = firsts.iter().find(|f| f.here.as_deref() == Some(finding.as_str())).ok_or_else(|| ApiError::not_found("finding"))?;
    let review = Uuid::parse_str(&first.review_id).map_err(|_| ApiError::not_found("review"))?;
    if !of(&state.pool, review, &first.finding.id).await? {
        return Err(ApiError::not_found("withdrawal"));
    }
    let done = sqlx::query("UPDATE withdrawals SET confirmed_at = now(), confirmed_by = $3 WHERE review_id = $1 AND finding_id = $2 AND confirmed_at IS NULL AND found_again_in IS NULL").bind(review).bind(&first.finding.id).bind(actor.recorded()).execute(&state.pool).await?;
    if done.rows_affected() == 0 {
        return Err(ApiError::new(StatusCode::CONFLICT, "This withdrawal is confirmed already."));
    }
    note.happened();
    note.target(format!("review {review}"));
    note.detail(format!("{} #{}, finding {}", row.request.0.pull_repo.as_deref().unwrap_or_default(), row.pr_number.unwrap_or_default(), first.finding.id));
    // The pull request's check is that of its newest review; this one's too,
    // when it is of the same commit.
    let newest: Option<Uuid> = sqlx::query_scalar("SELECT id FROM reviews WHERE repository_id = $1 AND pr_number = $2 AND status = 'done' ORDER BY created_at DESC LIMIT 1").bind(row.repository_id).bind(row.pr_number).fetch_optional(&state.pool).await?;
    for id in newest.into_iter().filter(|n| *n != row.id).chain([row.id]) {
        check::ended(&state, id).await;
    }
    state.events.publish("finding.withdrawn", notify::withdrawn(review, &first.finding.id, true));
    Ok(Json(json!({ "withdrawn": shown(&state.pool, &row).await? })))
}
