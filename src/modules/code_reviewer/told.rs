//! What the notifications module works its notices out of (B-20, decision
//! 0046), handed over by the shell: reviews of pull requests that ended,
//! what of their replies waits for a person, and until when automatic
//! reviews are held. Read only; nothing is stored for it.

use super::model::StoredRequest;
use super::{limits, ReviewerState};
use crate::shared::types::{Finding, Review, Severity, Status};
use anyhow::bail;
use chrono::{DateTime, Utc};
use sqlx::types::Json;
use sqlx::PgPool;
use uuid::Uuid;

/// A review of a pull request that ended, as told.
#[derive(Debug, Clone)]
pub struct EndedReview {
    pub id: Uuid,
    pub repository: String,
    pub number: i32,
    pub head: Option<String>,
    pub rest: bool,
    pub failed: bool,
    pub incomplete: bool,
    pub only_cut: bool,
    /// The findings new in it, the worst first: not rejected by the second
    /// look, not reported before, not of a kind the team dismissed.
    pub findings: Vec<(Severity, String)>,
    /// The merge check that stands for it now (`failure` before `error`);
    /// `None` with none, or once a person passed it.
    pub check: Option<String>,
    pub pull_url: Option<String>,
    pub finished_at: DateTime<Utc>,
}

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    status: String,
    request: Json<StoredRequest>,
    result: Option<Json<Review>>,
    head_sha: Option<String>,
    rest: bool,
    finished_at: DateTime<Utc>,
    checked: Option<String>,
}

/// The most reviews one look reads, the newest: more than a day has.
const MAX: i64 = 2_000;

fn told(review: &Review) -> Vec<(Severity, String)> {
    let new = |f: &&Finding| {
        let counts = review.held(&f.id).is_none_or(|h| h.counts_for_check());
        !f.rejected() && counts && !review.follow_up.as_ref().is_some_and(|u| u.already(&f.id))
    };
    let mut out: Vec<(Severity, String)> = review.findings.iter().filter(new).map(|f| (f.severity, f.title.clone())).collect();
    out.sort_by_key(|(s, _)| *s);
    out
}

/// The reviews of pull requests that ended at or after `since`.
pub async fn ended_since(pool: &PgPool, since: DateTime<Utc>) -> sqlx::Result<Vec<EndedReview>> {
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, status, request, result, head_sha, rest, finished_at,
                (SELECT c.state FROM merge_checks c WHERE c.review_id = reviews.id AND NOT c.superseded AND c.passed_at IS NULL
                 ORDER BY array_position(ARRAY['failure', 'error', 'pending', 'success'], c.state) LIMIT 1) AS checked
         FROM reviews WHERE status IN ('done', 'failed') AND finished_at >= $1 AND request->>'pull_repo' IS NOT NULL ORDER BY finished_at DESC, id LIMIT $2",
    )
    .bind(since)
    .bind(MAX)
    .fetch_all(pool)
    .await?;
    let ended = |r: Row| {
        let request = r.request.0;
        let review = r.result.map(|j| j.0);
        Some(EndedReview {
            id: r.id,
            repository: request.pull_repo?,
            number: i32::try_from(request.pull_number?).ok()?,
            head: r.head_sha,
            rest: r.rest,
            failed: r.status == "failed",
            incomplete: review.as_ref().is_some_and(|v| v.status == Status::Incomplete),
            only_cut: review.as_ref().is_some_and(Review::only_cut),
            findings: review.as_ref().map(told).unwrap_or_default(),
            check: r.checked,
            pull_url: request.pull_url,
            finished_at: r.finished_at,
        })
    };
    Ok(rows.into_iter().rev().filter_map(ended).collect())
}

/// A draft answer to send, or a withdrawal the merge check waits for.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct WaitingReply {
    pub reply: Uuid,
    pub withdrawal: bool,
    pub review: Uuid,
    pub repository: String,
    pub number: i32,
    pub at: DateTime<Utc>,
}

/// What came at or after `since` and waits now. A withdrawn finding only
/// while the repository's merge check counts it.
pub async fn waiting_since(pool: &PgPool, since: DateTime<Utc>) -> sqlx::Result<Vec<WaitingReply>> {
    sqlx::query_as(
        "SELECT r.id AS reply, false AS withdrawal, r.review_id AS review, p.full_name AS repository, r.pr_number AS number, COALESCE(r.asked_at, r.noticed_at) AS at
         FROM replies r JOIN repositories p ON p.id = r.repository_id
         WHERE r.status = 'draft' AND COALESCE(r.asked_at, r.noticed_at) >= $1
         UNION ALL
         SELECT r.id, true, w.review_id, p.full_name, r.pr_number, w.withdrawn_at
         FROM withdrawals w JOIN replies r ON r.id = w.reply_id JOIN repositories p ON p.id = r.repository_id JOIN reviews v ON v.id = w.review_id
         WHERE w.confirmed_at IS NULL AND w.found_again_in IS NULL AND w.withdrawn_at >= $1
           AND EXISTS (SELECT 1 FROM jsonb_array_elements(v.result->'findings') f WHERE f->>'id' = w.finding_id
                       AND array_position(ARRAY['critical', 'major', 'minor'], f->>'severity') <= array_position(ARRAY['critical', 'major', 'minor'], p.fail_check_at))
         ORDER BY at",
    )
    .bind(since)
    .fetch_all(pool)
    .await
}

/// Until when automatic reviews are held for the subscription's limit;
/// `None`: they are not. An error when that cannot be read now: it is then
/// neither.
pub async fn held_until(state: &ReviewerState) -> anyhow::Result<Option<DateTime<Utc>>> {
    let now = limits::now(state).await;
    if now.provider.is_none() || now.problem.is_some() {
        bail!("the subscription's limits could not be read");
    }
    Ok(now.hold().map(|h| h.until))
}
