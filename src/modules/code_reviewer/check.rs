//! The merge check (decision 0037): a commit status on the head a pull
//! request review covers, for a repository that says at which severity it
//! fails. What it says is `shared::merge_check`; here is when it changes
//! and how GitHub is told. A review never fails for it.
//!
//! What a commit's check should say is written first (`merge_checks`, one
//! row per review and commit), then sent, so a server that stops between
//! the two sends it at its next start (`sweep`). A commit's status is sent
//! by one task at a time, always as the rows say at that moment, so an
//! older answer never lands over a newer one. A status belongs to a commit:
//! when several pull requests have the same one, the worst of their checks
//! is sent. No answer, its own trouble (5xx) and a rate limit are tried
//! three times, as it asks (`next_try`); any other refusal once; then
//! the reason is kept and shown, and a person can set it again.

use super::model::{self, NewPass, ReviewJson};
use super::{api, db, notify, withdrawals, ReviewerState};
use crate::platform::log::{self, Reason, Told, Why};
use crate::server::access::{Actor, Note};
use crate::server::http::{ApiError, ApiJson};
use crate::shared::github::{GitHost, HostError};
use crate::shared::merge_check::{self, CheckState, CommitStatus, Outcome, CONTEXT};
use crate::shared::types::Severity;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use chrono::{DateTime, Utc};
use serde_json::json;
use sqlx::PgPool;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

/// Seconds before the second and the third try, unless GitHub says how long.
const WAITS: [u64; 2] = [5, 30];

/// The longest GitHub may ask to wait: when it says longer, that is the
/// reason kept, and no task waits for it.
const MAX_WAIT: u64 = 120;

/// How many commits a start tells GitHub of at a time.
const AT_ONCE: usize = 8;

/// A commit of a repository: `(owner/name, sha)`.
type Commit = (String, String);

/// One lock per commit (commits share 64 of them, which only makes an
/// unlucky pair wait for each other).
pub struct Locks([tokio::sync::Mutex<()>; 64]);

impl Default for Locks {
    fn default() -> Locks {
        Locks(std::array::from_fn(|_| tokio::sync::Mutex::new(())))
    }
}

impl Locks {
    fn of(&self, commit: &Commit) -> &tokio::sync::Mutex<()> {
        let mut h = std::hash::DefaultHasher::new();
        commit.hash(&mut h);
        &self.0[(h.finish() % 64) as usize]
    }
}

#[derive(Debug, Clone, sqlx::FromRow)]
struct CheckRow {
    review_id: Uuid,
    sha: String,
    repo: String,
    pr_number: i32,
    fail_at: String,
    state: String,
    description: String,
    target_url: Option<String>,
    seq: i32,
    set_at: Option<DateTime<Utc>>,
    send_error: Option<String>,
    shown_for: Option<i32>,
    passed_at: Option<DateTime<Utc>>,
    pass_reason: Option<String>,
    passed_by: Option<String>,
}

impl CheckRow {
    /// The table holds only the four; anything else would be an error.
    fn state(&self) -> CheckState {
        CheckState::parse(&self.state).unwrap_or(CheckState::Error)
    }

    fn line(&self) -> Option<Severity> {
        Severity::parse(&self.fail_at)
    }

    /// GitHub is still to be told, and it was not refused.
    fn to_tell(&self) -> bool {
        self.set_at.is_none() && self.send_error.is_none()
    }
}

async fn rows_of(pool: &PgPool, review: Uuid) -> sqlx::Result<Vec<CheckRow>> {
    sqlx::query_as("SELECT * FROM merge_checks WHERE review_id = $1").bind(review).fetch_all(pool).await
}

/// The checks that count on a commit: of each pull request with it, its
/// newest review's.
async fn rows_on(pool: &PgPool, (repo, sha): &Commit) -> sqlx::Result<Vec<CheckRow>> {
    sqlx::query_as(
        "SELECT DISTINCT ON (c.pr_number) c.* FROM merge_checks c JOIN reviews v ON v.id = c.review_id
         WHERE c.repo = $1 AND c.sha = $2 ORDER BY c.pr_number, v.created_at DESC",
    )
    .bind(repo)
    .bind(sha)
    .fetch_all(pool)
    .await
}

/// What a commit's check should say, written over what it said when
/// anything differs (`force`: also when nothing does, to send it again).
#[allow(clippy::too_many_arguments)]
async fn want(pool: &PgPool, review: Uuid, commit: &Commit, number: i32, line: Severity, o: &Outcome, url: Option<&str>, force: bool) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO merge_checks AS c (review_id, sha, repo, pr_number, fail_at, state, description, target_url) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
         ON CONFLICT (review_id, sha) DO UPDATE SET fail_at = EXCLUDED.fail_at, state = EXCLUDED.state, description = EXCLUDED.description, target_url = EXCLUDED.target_url,
             seq = c.seq + 1, set_at = NULL, send_error = NULL
         WHERE $9 OR (c.fail_at, c.state, c.description, c.target_url) IS DISTINCT FROM (EXCLUDED.fail_at, EXCLUDED.state, EXCLUDED.description, EXCLUDED.target_url)",
    )
    .bind(review)
    .bind(&commit.1)
    .bind(&commit.0)
    .bind(number)
    .bind(line.name())
    .bind(o.state.name())
    .bind(&o.description)
    .bind(url)
    .bind(force)
    .execute(pool)
    .await
    .map(|_| ())
}

/// The commit a review is of and its pull request, when it is of one.
fn commit_of(row: &db::ReviewRow) -> Option<(Commit, i32)> {
    Some(((row.request.0.pull_repo.clone()?, row.head_sha.clone()?), row.pr_number?))
}

/// `pending` on the head a review was queued for, at the line in force now;
/// a review that has a check already keeps it. True when it was written.
async fn open(pool: &PgPool, row: &db::ReviewRow, line: Severity) -> sqlx::Result<bool> {
    let Some((commit, number)) = commit_of(row) else { return Ok(false) };
    let o = merge_check::waiting();
    let done = sqlx::query(
        "INSERT INTO merge_checks (review_id, sha, repo, pr_number, fail_at, state, description) VALUES ($1, $2, $3, $4, $5, $6, $7) ON CONFLICT DO NOTHING",
    )
    .bind(row.id)
    .bind(&commit.1)
    .bind(&commit.0)
    .bind(number)
    .bind(line.name())
    .bind(o.state.name())
    .bind(&o.description)
    .execute(pool)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// A review was queued for a repository whose check fails at `line` (off:
/// nothing is written and nothing sent).
pub async fn queued(state: &Arc<ReviewerState>, row: &db::ReviewRow, line: Option<Severity>) {
    let Some(line) = line else { return };
    match open(&state.pool, row, line).await {
        Ok(true) => {
            if let Some((commit, _)) = commit_of(row) {
                tokio::spawn(tell(state.clone(), commit, 1 + WAITS.len()));
            }
        }
        Ok(false) => {}
        Err(e) => log::error("check.write_failed", "a review's merge check could not be written").review(row.id).reason(e).write(),
    }
}

/// A review started, with the rules as they are now: judged at this line,
/// also when the check was switched on or moved while it waited. Switched
/// off meanwhile, a head already marked `pending` is still settled, at the
/// line it was queued with.
pub async fn started(state: &Arc<ReviewerState>, id: Uuid, line: Option<Severity>) {
    let Some(line) = line else { return };
    match db::get(&state.pool, id).await {
        Ok(Some(row)) => queued(state, &row, Some(line)).await,
        Ok(None) => {}
        Err(e) => log::error("check.read_failed", "a review could not be read for its merge check").review(id).reason(e).write(),
    }
    if let Err(e) = sqlx::query("UPDATE merge_checks SET fail_at = $2 WHERE review_id = $1").bind(id).bind(line.name()).execute(&state.pool).await {
        log::error("check.write_failed", "a merge check's line could not be written").review(id).reason(e).write();
    }
}

/// A review ended (or was posted since): what its commit's check says now,
/// written, then sent off this call. Nothing for a review with no check or
/// one that has not ended.
pub async fn ended(state: &Arc<ReviewerState>, id: Uuid) {
    match judge(&state.pool, id, None, false).await {
        Ok(commits) => {
            for commit in commits {
                tokio::spawn(tell(state.clone(), commit, 1 + WAITS.len()));
            }
        }
        Err(e) => log::error("check.failed", "a merge check could not be worked out").review(id).reason(e).write(),
    }
}

/// Writes what an ended review's check says, and answers its commits. At
/// `line` when given, else the one it has; a review with neither has no
/// check. A head it was queued for but did not cover is settled too.
async fn judge(pool: &PgPool, id: Uuid, line: Option<Severity>, force: bool) -> sqlx::Result<Vec<Commit>> {
    let rows = rows_of(pool, id).await?;
    let Some(line) = line.or_else(|| rows.first().and_then(CheckRow::line)) else { return Ok(Vec::new()) };
    let Some(row) = db::get(pool, id).await?.filter(|r| matches!(r.status.as_str(), "done" | "failed")) else { return Ok(Vec::new()) };
    let Some((commit, number)) = commit_of(&row) else { return Ok(Vec::new()) };
    let mut o = match &row.result {
        Some(r) if row.status == "done" => merge_check::outcome_without(&r.0, &id.to_string(), &withdrawals::confirmed(pool, id, &r.0).await?, line, row.posted_at.is_some()),
        _ => merge_check::failed(),
    };
    // Passed by hand: this commit only, whatever it says.
    if o.state != CheckState::Success && rows.iter().any(|r| r.sha == commit.1 && r.passed_at.is_some()) {
        o = merge_check::passed(&o);
    }
    let mut commits = Vec::new();
    for other in rows.iter().filter(|r| r.sha != commit.1 && r.state() == CheckState::Pending) {
        let c = (other.repo.clone(), other.sha.clone());
        want(pool, id, &c, number, line, &merge_check::superseded(&commit.1), None, false).await?;
        commits.push(c);
    }
    want(pool, id, &commit, number, line, &o, row.posted_url.as_deref().filter(|u| u.starts_with("https://")), force).await?;
    commits.push(commit);
    Ok(commits)
}

/// How long to wait before a failed one is tried again; `None`: it is not.
/// `usual`: the wait when GitHub names none (`None`: that was the last try).
fn next_try(e: &anyhow::Error, usual: Option<u64>) -> Option<Duration> {
    let usual = usual?;
    let secs = match e.downcast_ref::<HostError>() {
        None => usual,
        Some(h) if h.rate_limited || h.status >= 500 => h.retry_after.map_or(usual, |s| s.max(1)),
        Some(_) => return None,
    };
    (secs <= MAX_WAIT).then(|| Duration::from_secs(secs))
}

/// Tells GitHub what a commit's check says, up to `tries` times when it
/// does not answer.
async fn tell(state: Arc<ReviewerState>, commit: Commit, tries: usize) {
    for left in (0..tries).rev() {
        // The wait after this try; none after the last.
        let wait = if left == 0 { None } else { WAITS.get(tries - 1 - left).copied() };
        match tell_once(&state, &commit, wait).await {
            Ok(None) => return,
            Ok(Some(wait)) => tokio::time::sleep(wait).await,
            Err(e) => return log::error("check.not_set", "a merge check was not sent: the database failed").repository(&commit.0).commit(&commit.1).reason(e).write(),
        }
    }
}

/// One try. Answers how long to wait when it is worth another (`next_try`,
/// `usual` being the wait when GitHub names none); else the reason it was
/// refused is kept.
async fn tell_once(state: &Arc<ReviewerState>, commit: &Commit, usual: Option<u64>) -> sqlx::Result<Option<Duration>> {
    let _one_at_a_time = state.check_locks.of(commit).lock().await;
    // Those a later review of the same pull request replaced are done with.
    sqlx::query(
        "UPDATE merge_checks o SET superseded = true FROM reviews v
         WHERE o.repo = $1 AND o.sha = $2 AND v.id = o.review_id AND NOT o.superseded AND EXISTS
             (SELECT 1 FROM merge_checks c JOIN reviews w ON w.id = c.review_id WHERE c.repo = o.repo AND c.sha = o.sha AND c.pr_number = o.pr_number AND w.created_at > v.created_at)",
    )
    .bind(&commit.0)
    .bind(&commit.1)
    .execute(&state.pool)
    .await?;
    loop {
        let rows = rows_on(&state.pool, commit).await?;
        if !rows.iter().any(CheckRow::to_tell) {
            return Ok(None);
        }
        let Some(k) = merge_check::standing(&rows.iter().map(CheckRow::state).collect::<Vec<_>>()) else { return Ok(None) };
        let shown = &rows[k];
        let description = if rows.len() > 1 { merge_check::of_pull(shown.pr_number, &shown.description) } else { shown.description.clone() };
        let status = CommitStatus { state: shown.state(), context: CONTEXT.into(), description, target_url: shown.target_url.clone() };
        let (host, c) = (state.config.github(), commit.clone());
        let sent = tokio::task::spawn_blocking(move || host.set_status(&c.0, &c.1, &status)).await;
        let mut why = Why::default();
        let error = match sent {
            Ok(Ok(())) => None,
            Ok(Err(e)) => {
                // With no token, waiting changes nothing.
                if let Some(wait) = next_try(&e, usual.filter(|_| state.config.github_token.is_some())) {
                    return Ok(Some(wait));
                }
                why = e.why();
                Some(format!("{e:#}"))
            }
            Err(e) => {
                why = Told::ours("setting it stopped unexpectedly: {}", &[&e.why()]).why();
                Some(format!("Setting the status stopped unexpectedly: {e}"))
            }
        };
        if error.is_some() {
            log::warn("check.not_set", "a merge check was not set: its repository's page says why").repository(&commit.0).commit(&commit.1).reason(&why).write();
        }
        // Only on what was sent: a row changed meanwhile goes round again.
        for r in &rows {
            let shown_for = (r.state() != shown.state()).then_some(shown.pr_number);
            sqlx::query(
                "UPDATE merge_checks SET set_at = CASE WHEN $4::text IS NULL THEN now() ELSE set_at END, send_error = $4, shown_for = CASE WHEN $4::text IS NULL THEN $5 ELSE shown_for END
                 WHERE review_id = $1 AND sha = $2 AND seq = $3",
            )
            .bind(r.review_id)
            .bind(&r.sha)
            .bind(r.seq)
            .bind(&error)
            .bind(shown_for)
            .execute(&state.pool)
            .await?;
        }
        let ids: Vec<Uuid> = rows.iter().map(|r| r.review_id).collect();
        let repositories: Vec<Uuid> = sqlx::query_scalar("SELECT DISTINCT repository_id FROM reviews WHERE id = ANY($1) AND repository_id IS NOT NULL").bind(ids).fetch_all(&state.pool).await?;
        for id in repositories {
            state.events.publish("pulls.changed", notify::pulls(id));
        }
    }
}

/// At start: settles the checks a stopped server left behind. A review
/// that was running is queued again and settles its own when it ends; one
/// that ended without its check worked out is judged now; and what was
/// written but never sent is sent.
pub async fn sweep(state: Arc<ReviewerState>) {
    let ended: sqlx::Result<Vec<Uuid>> =
        sqlx::query_scalar("SELECT DISTINCT c.review_id FROM merge_checks c JOIN reviews v ON v.id = c.review_id WHERE c.state = 'pending' AND v.status IN ('done', 'failed')").fetch_all(&state.pool).await;
    let ended = ended.unwrap_or_else(|e| {
        log::error("check.read_failed", "the merge checks left pending could not be read").reason(e).write();
        Vec::new()
    });
    for id in ended {
        if let Err(e) = judge(&state.pool, id, None, false).await {
            log::error("check.failed", "a merge check could not be worked out").review(id).reason(e).write();
        }
    }
    let unsent: sqlx::Result<Vec<Commit>> = sqlx::query_as("SELECT DISTINCT repo, sha FROM merge_checks WHERE set_at IS NULL AND send_error IS NULL AND NOT superseded").fetch_all(&state.pool).await;
    match unsent {
        Ok(commits) => {
            // A few at a time, so one that waits holds up no other and a
            // long list is no burst at GitHub.
            let mut sending = tokio::task::JoinSet::new();
            for commit in commits {
                if sending.len() >= AT_ONCE {
                    sending.join_next().await;
                }
                sending.spawn(tell(state.clone(), commit, 1 + WAITS.len()));
            }
            while sending.join_next().await.is_some() {}
        }
        Err(e) => log::error("check.read_failed", "the merge checks not sent could not be read").reason(e).write(),
    }
}

/// Whether a later review of the same pull request is of the same commit:
/// that one decides the commit's check.
async fn later_review(pool: &PgPool, row: &db::ReviewRow) -> sqlx::Result<bool> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM reviews WHERE created_at > $1 AND id <> $2 AND pr_number = $3 AND head_sha = $4 AND lower(request->>'pull_repo') = lower($5))",
    )
    .bind(row.created_at)
    .bind(row.id)
    .bind(row.pr_number)
    .bind(&row.head_sha)
    .bind(&row.request.0.pull_repo)
    .fetch_one(pool)
    .await
}

fn passed_json(r: &CheckRow) -> serde_json::Value {
    r.passed_at.map_or(serde_json::Value::Null, |at| json!({ "at": at, "reason": r.pass_reason, "by": r.passed_by }))
}

/// A review's merge check as the API shows it: null when it has none. An
/// ended one of a repository whose check was switched on since has `state`
/// null: it can be set now.
pub async fn json(pool: &PgPool, row: &db::ReviewRow) -> sqlx::Result<Option<serde_json::Value>> {
    let Some((commit, _)) = commit_of(row) else { return Ok(None) };
    let ended = matches!(row.status.as_str(), "done" | "failed");
    let Some(c) = rows_of(pool, row.id).await?.into_iter().find(|c| c.sha == commit.1) else {
        let line = if ended { db::rules_of_review(pool, row.id).await?.and_then(|r| r.fail_check_at) } else { None };
        return match line {
            Some(line) if !later_review(pool, row).await? => Ok(Some(json!({ "state": null, "context": CONTEXT, "fail_at": line.name(), "sha": commit.1 }))),
            _ => Ok(None),
        };
    };
    let later = later_review(pool, row).await?;
    // The earlier findings that still count, which this review's own list
    // does not show, and how many dismissed ones do not.
    // Those a person agreed are withdrawn are not among them.
    let judged = match &row.result {
        Some(r) => Some(merge_check::without(&r.0, &row.id.to_string(), &withdrawals::confirmed(pool, row.id, &r.0).await?)),
        None => None,
    };
    let counted = judged.as_ref().zip(c.line()).map(|(r, line)| merge_check::counted(r, line)).unwrap_or_default();
    let earlier: Vec<serde_json::Value> =
        counted.earlier.iter().map(|(review, f)| json!({ "review_id": review, "severity": f.severity, "file": f.file, "line": f.line, "title": f.title })).collect();
    Ok(Some(json!({
        "state": c.state,
        "description": c.description,
        "context": CONTEXT,
        "fail_at": c.fail_at,
        "sha": c.sha,
        "set_at": c.set_at,
        "send_error": c.send_error,
        "shown_for": c.shown_for,
        "passed": passed_json(&c),
        "can_pass": ended && !later && matches!(c.state(), CheckState::Failure | CheckState::Error),
        "later_review": later,
        "earlier": earlier,
        "dismissed": counted.dismissed,
    })))
}

/// The pull requests as listed, each newest review with its check in short.
pub async fn with_checks(pool: &PgPool, mut pulls: Vec<serde_json::Value>) -> sqlx::Result<Vec<serde_json::Value>> {
    let id_of = |p: &serde_json::Value| p["review"]["id"].as_str().and_then(|s| Uuid::parse_str(s).ok());
    let ids: Vec<Uuid> = pulls.iter().filter_map(id_of).collect();
    let rows: Vec<CheckRow> = sqlx::query_as("SELECT c.* FROM merge_checks c JOIN reviews v ON v.id = c.review_id AND v.head_sha = c.sha WHERE c.review_id = ANY($1)").bind(ids).fetch_all(pool).await?;
    for p in &mut pulls {
        let Some(id) = id_of(p) else { continue };
        let check = rows.iter().find(|r| r.review_id == id);
        p["review"]["check"] = check.map_or(serde_json::Value::Null, |r| json!({ "state": r.state, "description": r.description, "send_error": r.send_error, "shown_for": r.shown_for, "passed": passed_json(r) }));
    }
    Ok(pulls)
}

fn conflict(why: &str) -> ApiError {
    ApiError::new(StatusCode::CONFLICT, why)
}

/// The review a person sets or passes the check of: ended, of a pull
/// request, and the newest of its commit.
async fn to_settle(state: &ReviewerState, id: &str) -> Result<db::ReviewRow, ApiError> {
    let row = api::find(state, id).await?;
    if commit_of(&row).is_none() {
        return Err(ApiError::bad_request("This review is not of a pull request, so there is no commit to set a check on."));
    }
    if !matches!(row.status.as_str(), "done" | "failed") {
        return Err(conflict("This review has not finished yet: its check is set when it does."));
    }
    if later_review(&state.pool, &row).await? {
        return Err(conflict("A later review of the same commit decides its check: open that one."));
    }
    Ok(row)
}

/// Sends what was just judged, one try, and answers the review as it is
/// then (`check.send_error` when GitHub refused).
async fn answer(state: &Arc<ReviewerState>, id: Uuid, commits: Vec<Commit>) -> Result<Json<ReviewJson>, ApiError> {
    for commit in commits {
        // In a task of its own: a client that goes away does not stop it.
        tokio::spawn(tell(state.clone(), commit, 1)).await.map_err(|e| ApiError::internal("setting the check", e))?;
    }
    Ok(Json(api::whole(state, api::find(state, &id.to_string()).await?).await?))
}

/// `POST /api/reviews/{id}/check`: works the check out again at the
/// repository's line now and sends it once more: after GitHub refused it,
/// after the line was changed, or for a review from before it was on.
pub async fn set_again(State(state): State<Arc<ReviewerState>>, note: Note, Path(id): Path<String>) -> Result<Json<ReviewJson>, ApiError> {
    let row = to_settle(&state, &id).await?;
    noted(&note, &row, "");
    let line = db::rules_of_review(&state.pool, row.id).await?.and_then(|r| r.fail_check_at);
    let commits = judge(&state.pool, row.id, line, true).await?;
    if commits.is_empty() {
        return Err(ApiError::bad_request("The merge check is off for this repository: say at which severity it fails in its review rules first."));
    }
    note.happened();
    answer(&state, row.id, commits).await
}

/// What the audit log says the check is of.
fn noted(note: &Note, row: &db::ReviewRow, more: &str) {
    note.target(format!("review {}", row.id));
    note.detail(format!("{} #{}{more}", row.request.0.pull_repo.as_deref().unwrap_or_default(), row.pr_number.unwrap_or_default()));
}

/// Marks a failing check passed; false when it is not failing, or passed
/// already.
async fn mark_passed(pool: &PgPool, review: Uuid, sha: &str, reason: &str, by: Option<&str>) -> sqlx::Result<bool> {
    sqlx::query("UPDATE merge_checks SET passed_at = now(), pass_reason = $3, passed_by = $4 WHERE review_id = $1 AND sha = $2 AND passed_at IS NULL AND state IN ('failure', 'error')")
        .bind(review)
        .bind(sha)
        .bind(reason)
        .bind(by)
        .execute(pool)
        .await
        .map(|r| r.rows_affected() == 1)
}

/// `POST /api/reviews/{id}/check/pass`: `{reason}`. A person passes the
/// failing check of this commit; a new commit is judged as usual.
pub async fn pass(State(state): State<Arc<ReviewerState>>, actor: Actor, note: Note, Path(id): Path<String>, ApiJson(new): ApiJson<NewPass>) -> Result<Json<ReviewJson>, ApiError> {
    let reason = model::check_pass(&new).map_err(ApiError::bad_request)?;
    let row = to_settle(&state, &id).await?;
    if !mark_passed(&state.pool, row.id, row.head_sha.as_deref().unwrap_or_default(), &reason, actor.recorded()).await? {
        return Err(conflict("There is no failing check on this review to pass."));
    }
    // Written whatever comes after. Not the reason: it may name what is
    // wrong.
    note.happened();
    noted(&note, &row, ", with a reason");
    let commits = judge(&state.pool, row.id, None, false).await?;
    answer(&state, row.id, commits).await
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    #[test]
    fn github_says_how_long_to_wait_within_a_bound_and_a_refusal_is_not_tried_again() {
        let answered = |status, rate_limited, retry_after| next_try(&HostError { status, message: String::new(), rate_limited, retry_after }.into(), Some(5)).map(|d| d.as_secs());
        assert_eq!((answered(429, true, None), answered(500, false, None), answered(503, false, Some(20))), (Some(5), Some(5), Some(20)));
        // GitHub's 403 for a rate limit too; asked to wait 0 seconds, 1.
        assert_eq!((answered(403, true, Some(60)), answered(429, true, Some(0)), answered(429, true, Some(MAX_WAIT))), (Some(60), Some(1), Some(MAX_WAIT)));
        assert_eq!((answered(429, true, Some(MAX_WAIT + 1)), answered(403, false, None), answered(404, false, None), answered(422, false, Some(1))), (None, None, None, None));
        assert_eq!(next_try(&anyhow::anyhow!("not reached"), Some(30)).map(|d| d.as_secs()), Some(30));
        assert_eq!(next_try(&anyhow::anyhow!("not reached"), None), None);
    }

    use std::collections::{HashMap, VecDeque};
    use std::sync::Mutex;

    /// Answers to give first: a status, and Retry-After.
    type First = VecDeque<(u16, Option<u64>)>;

    /// A stand-in for GitHub: what was set on each commit, and what it
    /// answers first (a status, with Retry-After), then 201.
    #[derive(Default)]
    pub struct Hub {
        set: Mutex<Vec<(String, serde_json::Value)>>,
        first: Mutex<HashMap<String, First>>,
        /// The reviews posted, as sent.
        posted: Mutex<Vec<serde_json::Value>>,
        slow_ms: std::sync::atomic::AtomicU64,
        /// Being answered now, and the most there were at once.
        busy: Mutex<(usize, usize)>,
    }

    impl Hub {
        fn on(&self, sha: &str) -> Vec<serde_json::Value> {
            self.set.lock().unwrap().iter().filter(|(s, _)| s == sha).map(|(_, v)| v.clone()).collect()
        }
    }

    async fn serve(hub: Arc<Hub>) -> String {
        use axum::routing::{get, post};
        let status = {
            let hub = hub.clone();
            move |Path((_, _, sha)): Path<(String, String, String)>, Json(body): Json<serde_json::Value>| async move {
                {
                    let mut b = hub.busy.lock().unwrap();
                    b.0 += 1;
                    b.1 = b.1.max(b.0);
                }
                tokio::time::sleep(Duration::from_millis(hub.slow_ms.load(std::sync::atomic::Ordering::Relaxed))).await;
                hub.busy.lock().unwrap().0 -= 1;
                hub.set.lock().unwrap().push((sha.clone(), body));
                let (code, wait) = hub.first.lock().unwrap().get_mut(&sha).and_then(VecDeque::pop_front).unwrap_or((201, None));
                let headers: Vec<(&str, String)> = wait.map(|s| ("retry-after", s.to_string())).into_iter().collect();
                (StatusCode::from_u16(code).unwrap(), axum::response::AppendHeaders(headers), "{}")
            }
        };
        let posted = move |Json(body): Json<serde_json::Value>| async move {
            hub.posted.lock().unwrap().push(body);
            Json(json!({"html_url": "https://github.com/o/r/pull/1#pullrequestreview-1"}))
        };
        let pull = |n: u64| json!({"number": n, "title": "t", "user": {"login": "ann"}, "draft": false, "html_url": "https://github.com/o/r/pull/1", "head": {"sha": "a".repeat(40), "ref": "f"},
            "base": {"ref": "main"}, "created_at": "2026-12-22T00:00:00Z", "updated_at": "2026-12-22T00:00:00Z"});
        let app = axum::Router::new()
            .route("/repos/{o}/{r}/statuses/{sha}", post(status))
            .route("/repos/{o}/{r}/pulls", get(move || async move { Json(json!([pull(1)])) }))
            .route("/repos/{o}/{r}/pulls/{n}", get(move |Path((_, _, n)): Path<(String, String, u64)>| async move { Json(pull(n)) }))
            .route("/repos/{o}/{r}/pulls/{n}/reviews", post(posted));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        url
    }

    /// The module on tables of its own (a schema in the scratch database,
    /// so no other test's rows are seen), with no worker and no poller.
    pub async fn module(url: &str, schema: &str, hub: Arc<Hub>) -> Arc<ReviewerState> {
        use crate::pipeline::{ClassifierConfig, Config, ContextSetting};
        use crate::platform::provider::{CliSettings, Provider};
        let options: sqlx::postgres::PgConnectOptions = url.parse().unwrap();
        let pool = PgPool::connect_with(options.options([("search_path", schema)])).await.unwrap();
        sqlx::query(sqlx::AssertSqlSafe(format!("CREATE SCHEMA {schema}"))).execute(&pool).await.unwrap();
        sqlx::migrate::Migrator::with_migrations(super::super::MIGRATIONS.iter().cloned().collect()).run(&pool).await.unwrap();
        let nowhere = "http://127.0.0.1:9";
        let config = Config { provider: Provider::Api, cli: CliSettings::default(), llm_url: nowhere.into(), api_key: String::new(), model: "test".into(), input_price: 0.0, output_price: 0.0, prompts_dir: "/nonexistent".into(), batch_chars: 24_000, github_api_url: serve(hub).await, github_token: Some("t".into()), classifier: ClassifierConfig::default(), vuln_sources: vec![], osv_url: nowhere.into(), kev_url: nowhere.into(), vuln_sources_unreadable: None, check_lines: None, context: ContextSetting::default(), guidelines: None, learnings: None, rules: None, summary: false, ceiling: Default::default(), jobs: Default::default() };
        let dir = std::env::temp_dir();
        Arc::new(ReviewerState { pool, config, repos_dir: dir.clone(), diffs_dir: dir.clone(), queued: tokio::sync::Notify::new(), github_source: None, posting: Default::default(), events: crate::server::events::Events::new(), eval_dir: dir, calibrating: Arc::default(), auto_gate: None, auto_paused: Mutex::new(None), automatic: Arc::new(|_, _, _| Box::pin(async {})), check_locks: Default::default(), limits_outages: Default::default(), webhooks: Default::default(), counters: Default::default(), replies: Default::default() })
    }

    /// Runs `body` as its own task, so the schema goes away also when an
    /// assertion in it fails.
    fn with_module<F: std::future::Future<Output = ()> + Send + 'static>(body: impl FnOnce(Arc<ReviewerState>, Arc<Hub>) -> F) {
        let Ok(url) = std::env::var("REVIEWER_TEST_DATABASE_URL") else { return };
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let schema = format!("check_{}", Uuid::new_v4().simple());
            let hub = Arc::new(Hub::default());
            let state = module(&url, &schema, hub.clone()).await;
            let pool = state.pool.clone();
            let ran = tokio::spawn(body(state, hub)).await;
            sqlx::query(sqlx::AssertSqlSafe(format!("DROP SCHEMA {schema} CASCADE"))).execute(&pool).await.unwrap();
            ran.unwrap();
        });
    }

    pub async fn call(state: &Arc<ReviewerState>, method: &str, path: String, body: serde_json::Value) -> (u16, serde_json::Value) {
        use tower::ServiceExt;
        let req = axum::http::Request::builder().method(method).uri(path).header("content-type", "application/json").body(axum::body::Body::from(body.to_string())).unwrap();
        let res = super::super::router(state.clone()).layer(axum::Extension(Actor { id: Some(Uuid::nil()), name: "ada".into(), role: crate::server::access::Role::Admin })).oneshot(req).await.unwrap();
        let status = res.status().as_u16();
        let bytes = axum::body::to_bytes(res.into_body(), 1 << 22).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null))
    }

    /// Until `sha`'s newest status is `state`; the test fails after 10 s.
    async fn until(hub: &Hub, sha: &str, state: &str) -> serde_json::Value {
        for _ in 0..200 {
            if let Some(v) = hub.on(sha).pop().filter(|v| v["state"] == state) {
                return v;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("never {state}: {:?}", hub.on(sha));
    }

    /// A review as a worker leaves it.
    async fn finished(pool: &PgPool, id: &str) {
        let result = json!({"status": "complete", "scope": "s", "files_reviewed": ["a.rs"], "dropped": 0, "checked": true, "skipped": [],
            "guidelines": {"source": "default", "stacks": [], "defaults": [], "notice": null},
            "findings": [{"id": "f-1", "file": "a.rs", "line": 1, "severity": "major", "title": "T", "comment": "c", "suggestion": null, "source": "review-changes"}]});
        sqlx::query("UPDATE reviews SET status = 'done', finished_at = now(), result = $2 WHERE id = $1").bind(Uuid::parse_str(id).unwrap()).bind(result).execute(pool).await.unwrap();
    }

    #[test]
    fn the_routes_open_show_pass_and_settle_the_check_and_what_worked_is_answered_as_worked() {
        with_module(|state, hub| async move {
            let head = "a".repeat(40);
            let repo = Uuid::new_v4();
            db::insert_repository(&state.pool, repo, "o/r").await.unwrap().unwrap();
            assert_eq!(call(&state, "PUT", format!("/repositories/{repo}"), json!({"auto_post": false, "rules": {"fail_check_at": "major"}})).await.0, 200);
            let ask = || call(&state, "POST", format!("/repositories/{repo}/pulls/1/reviews"), json!({"full": true}));
            // Queued: the answer has the check, and GitHub is told.
            let (code, v) = ask().await;
            assert_eq!((code, v["check"]["state"].as_str()), (201, Some("pending")), "{v}");
            let id = v["id"].as_str().unwrap().to_string();
            until(&hub, &head, "pending").await;
            // Waiting, it cannot be passed.
            assert_eq!(call(&state, "POST", format!("/reviews/{id}/check/pass"), json!({"reason": "r"})).await.0, 409);
            finished(&state.pool, &id).await;
            ended(&state, id.parse().unwrap()).await;
            assert!(until(&hub, &head, "failure").await.get("target_url").is_none());
            // Posted by hand: answered with the check, which links to it.
            let (code, v) = call(&state, "POST", format!("/reviews/{id}/post"), json!({})).await;
            assert_eq!((code, v["check"]["state"].as_str(), v["check"]["description"].as_str()), (200, Some("failure"), Some("1 finding at or above major")), "{v}");
            for _ in 0..100 {
                if hub.on(&head).last().unwrap().get("target_url").is_some() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            assert_eq!(hub.on(&head).last().unwrap()["target_url"], v["posted_url"]);
            let (_, list) = call(&state, "GET", format!("/repositories/{repo}/pulls"), json!({})).await;
            assert_eq!(list["pulls"][0]["review"]["check"]["state"], "failure", "{list}");
            // Passed: no reason, then once, then not again.
            let pass = |reason: &'static str| call(&state, "POST", format!("/reviews/{id}/check/pass"), json!({"reason": reason}));
            assert_eq!(pass(" ").await.0, 400);
            let (code, v) = pass("a false alarm").await;
            assert_eq!((code, v["check"]["state"].as_str(), v["check"]["passed"]["reason"].as_str()), (200, Some("success"), Some("a false alarm")));
            assert_eq!(pass("again").await.0, 409);
            let by: Option<String> = sqlx::query_scalar("SELECT passed_by FROM merge_checks").fetch_one(&state.pool).await.unwrap();
            assert_eq!((by.as_deref(), v["check"]["passed"]["by"].as_str()), (Some("ada"), Some("ada")));
            let (_, one) = call(&state, "GET", format!("/reviews/{id}"), json!({})).await;
            assert_eq!(one["check"]["description"], "Passed by hand. It was: 1 finding at or above major");
            assert!(!hub.on(&head).iter().any(|s| s.to_string().contains("false alarm")));
            // Another, queued when its repository goes: the answer does not
            // wait for a slow GitHub, and the check is settled.
            let (_, v) = ask().await;
            let queued = v["id"].as_str().unwrap().to_string();
            until(&hub, &head, "pending").await;
            hub.slow_ms.store(1500, std::sync::atomic::Ordering::Relaxed);
            let at = std::time::Instant::now();
            assert_eq!(call(&state, "DELETE", format!("/repositories/{repo}"), json!({})).await.0, 204);
            assert!(at.elapsed() < Duration::from_millis(1000));
            until(&hub, &head, "error").await;
            hub.slow_ms.store(0, std::sync::atomic::Ordering::Relaxed);
            assert_eq!(call(&state, "GET", format!("/reviews/{queued}"), json!({})).await.1["check"]["state"], "error");
            // The check cannot be read: a post that went through is still a success.
            let third = Uuid::new_v4();
            let request = sqlx::types::Json(model::StoredRequest { pull_repo: Some("o/r".into()), pull_number: Some(3), ..Default::default() });
            sqlx::query("INSERT INTO reviews (id, request, pr_number, head_sha) VALUES ($1, $2, 3, $3)").bind(third).bind(request).bind("d".repeat(40)).execute(&state.pool).await.unwrap();
            finished(&state.pool, &third.to_string()).await;
            sqlx::query("ALTER TABLE merge_checks RENAME TO gone").execute(&state.pool).await.unwrap();
            let (code, v) = call(&state, "POST", format!("/reviews/{third}/post"), json!({})).await;
            assert!(code == 200 && v["posted_url"].is_string() && v["check"].is_null(), "{code} {v}");
        });
    }

    #[test]
    fn a_summary_of_the_change_left_out_of_the_post_is_not_posted() {
        with_module(|state, hub| async move {
            // (what is asked to be posted, what the one review sent holds)
            let cases = [
                (json!({}), Some("Adds search.")),
                (json!({"comments": []}), Some("Adds search.")),
                (json!({"change_summary": null}), None),
                (json!({"body": "Mine.", "comments": [], "change_summary": null}), None),
                (json!({"change_summary": "  "}), None),
                (json!({"change_summary": "My own words."}), Some("My own words.")),
            ];
            for (n, (edit, holds)) in cases.into_iter().enumerate() {
                let id = Uuid::new_v4();
                let request = sqlx::types::Json(model::StoredRequest { pull_repo: Some("o/r".into()), pull_number: Some(1), ..Default::default() });
                sqlx::query("INSERT INTO reviews (id, request, pr_number, head_sha) VALUES ($1, $2, 1, $3)").bind(id).bind(request).bind("a".repeat(40)).execute(&state.pool).await.unwrap();
                finished(&state.pool, &id.to_string()).await;
                let summary = json!({"overview": "Adds search.", "files": [{"files": ["a.rs"], "what": "The query."}], "failed": false});
                sqlx::query("UPDATE reviews SET result = jsonb_set(result, '{change_summary}', $2) WHERE id = $1").bind(id).bind(summary).execute(&state.pool).await.unwrap();
                let (code, v) = call(&state, "POST", format!("/reviews/{id}/post"), edit.clone()).await;
                assert_eq!(code, 200, "{edit} {v}");
                let posted = hub.posted.lock().unwrap().clone();
                assert_eq!(posted.len(), n + 1, "one review for each post");
                let sent = posted[n].to_string();
                match holds {
                    Some(text) => assert!(sent.contains(text) && sent.contains("Summary of the change"), "{edit} {sent}"),
                    None => assert!(!sent.contains("Adds search") && !sent.contains("The query") && !sent.contains("Summary of the change") && !sent.contains("<details>"), "{edit} {sent}"),
                }
            }
        });
    }

    #[test]
    fn a_rate_limit_is_waited_out_within_the_bound_and_a_start_sends_what_is_left_a_few_at_a_time() {
        with_module(|state, hub| async move {
            let sha = |n: u32| format!("{n:040x}");
            let new = |number: i32, sha: String| {
                let pool = state.pool.clone();
                async move {
                    let id = Uuid::new_v4();
                    let request = sqlx::types::Json(model::StoredRequest { pull_repo: Some("o/r".into()), pull_number: Some(number as u64), ..Default::default() });
                    sqlx::query("INSERT INTO reviews (id, request, pr_number, head_sha) VALUES ($1, $2, $3, $4)").bind(id).bind(request).bind(number).bind(&sha).execute(&pool).await.unwrap();
                    want(&pool, id, &("o/r".into(), sha), number, Severity::Major, &merge_check::waiting(), None, false).await.unwrap();
                    id
                }
            };
            let row = |id: Uuid| {
                let pool = state.pool.clone();
                async move { rows_of(&pool, id).await.unwrap().remove(0) }
            };
            // GitHub's own wait, not ours of 5 seconds.
            let (soon, late, refused) = (new(1, sha(1)).await, new(2, sha(2)).await, new(3, sha(3)).await);
            hub.first.lock().unwrap().extend([(sha(1), [(429, Some(1))].into()), (sha(2), [(429, Some(3600))].into()), (sha(3), [(403, None)].into())]);
            let at = std::time::Instant::now();
            for n in 1..=3 {
                tell(state.clone(), ("o/r".into(), sha(n)), 3).await;
            }
            assert!((1000..4000).contains(&at.elapsed().as_millis()), "{:?}", at.elapsed());
            assert_eq!([1, 2, 3].map(|n| hub.on(&sha(n)).len()), [2, 1, 1]);
            assert!(row(soon).await.set_at.is_some());
            let told_later = row(late).await;
            assert!(told_later.set_at.is_none() && told_later.send_error.unwrap().contains("rate limit"));
            assert!(row(refused).await.send_error.unwrap().contains("Commit statuses"));
            // A start: twenty left unsent, and one whose commit a later
            // review of the same pull request decides.
            let old = new(40, sha(40)).await;
            new(40, sha(40)).await;
            for n in 10..30 {
                new(n, sha(n as u32)).await;
            }
            hub.slow_ms.store(100, std::sync::atomic::Ordering::Relaxed);
            *hub.busy.lock().unwrap() = (0, 0);
            sweep(state.clone()).await;
            let most = hub.busy.lock().unwrap().1;
            assert!((2..=AT_ONCE).contains(&most), "{most} at once");
            assert!((10..30).chain([40]).all(|n| hub.on(&sha(n)).len() == 1));
            // The replaced one is cleared: a next start finds nothing.
            assert!(row(old).await.set_at.is_none());
            let left: i64 = sqlx::query_scalar("SELECT count(*) FROM merge_checks WHERE set_at IS NULL AND send_error IS NULL AND NOT superseded").fetch_one(&state.pool).await.unwrap();
            assert_eq!(left, 0);
            let sent = hub.set.lock().unwrap().len();
            sweep(state.clone()).await;
            assert_eq!(hub.set.lock().unwrap().len(), sent);
        });
    }

    /// Against a real database only when `REVIEWER_TEST_DATABASE_URL` names
    /// one: what is written for a review as it is queued, ends and is
    /// passed, and which row decides a commit.
    #[test]
    fn a_reviews_check_is_opened_judged_settled_and_passed_for_its_commit_only() {
        with_module(|state, _| async move {
            let pool = state.pool.clone();
            let repo = format!("test/{}", Uuid::new_v4());
            let (x, y) = ("a".repeat(40), "b".repeat(40));
            let new_review = |number: i32, head: String| {
                let (pool, repo) = (pool.clone(), repo.clone());
                async move {
                    let id = Uuid::new_v4();
                    sqlx::query("INSERT INTO reviews (id, request, pr_number, head_sha) VALUES ($1, $2, $3, $4)")
                        .bind(id)
                        .bind(sqlx::types::Json(model::StoredRequest { pull_repo: Some(repo), pull_number: Some(number as u64), ..Default::default() }))
                        .bind(number)
                        .bind(head)
                        .execute(&pool)
                        .await
                        .unwrap();
                    id
                }
            };
            let end = |id: Uuid, status: &'static str, head: String, findings: serde_json::Value| {
                let pool = pool.clone();
                async move {
                    let result = json!({"status": "complete", "scope": "s", "files_reviewed": ["a.rs"], "dropped": 0, "checked": true, "skipped": [],
                        "guidelines": {"source": "default", "stacks": [], "defaults": [], "notice": null}, "findings": findings});
                    sqlx::query("UPDATE reviews SET status = $2, head_sha = $3, result = CASE WHEN $2 = 'done' THEN $4 END, finished_at = now() WHERE id = $1").bind(id).bind(status).bind(head).bind(result).execute(&pool).await.unwrap();
                }
            };
            let major = json!([{"id": "f-1", "file": "a.rs", "line": 1, "severity": "major", "title": "T", "comment": "c", "suggestion": null, "source": "review-changes"}]);
            let said = |id: Uuid, sha: String| {
                let pool = pool.clone();
                async move { rows_of(&pool, id).await.unwrap().into_iter().find(|r| r.sha == sha).unwrap() }
            };
            // Without a line nothing is ever written.
            let off = new_review(9, x.clone()).await;
            end(off, "done", x.clone(), major.clone()).await;
            assert!(judge(&pool, off, None, false).await.unwrap().is_empty() && rows_of(&pool, off).await.unwrap().is_empty());
            // Queued: pending once; not judged before it ends.
            let one = new_review(1, x.clone()).await;
            let row = db::get(&pool, one).await.unwrap().unwrap();
            assert!(open(&pool, &row, Severity::Major).await.unwrap() && !open(&pool, &row, Severity::Minor).await.unwrap());
            assert!(judge(&pool, one, None, false).await.unwrap().is_empty());
            assert_eq!(said(one, x.clone()).await.state, "pending");
            // It covered a newer head: both are settled.
            end(one, "done", y.clone(), major.clone()).await;
            assert_eq!(judge(&pool, one, None, false).await.unwrap(), [(repo.clone(), x.clone()), (repo.clone(), y.clone())]);
            assert!(said(one, x.clone()).await.description.starts_with("Not reviewed: a newer commit"));
            let failing = said(one, y.clone()).await;
            assert_eq!((failing.state.as_str(), failing.seq, failing.to_tell()), ("failure", 1, true));
            // Judged again with nothing new: not sent again, unless asked to.
            judge(&pool, one, None, false).await.unwrap();
            assert_eq!(said(one, y.clone()).await.seq, 1);
            judge(&pool, one, Some(Severity::Critical), true).await.unwrap();
            assert_eq!((said(one, y.clone()).await.state, said(one, y.clone()).await.seq), ("success".to_string(), 2));
            judge(&pool, one, Some(Severity::Major), false).await.unwrap();
            // Another pull request with the same commit, clean: the worse stands.
            let two = new_review(2, y.clone()).await;
            end(two, "done", y.clone(), json!([])).await;
            judge(&pool, two, Some(Severity::Major), false).await.unwrap();
            let on = rows_on(&pool, &(repo.clone(), y.clone())).await.unwrap();
            let k = merge_check::standing(&on.iter().map(CheckRow::state).collect::<Vec<_>>()).unwrap();
            assert_eq!((on.len(), on[k].pr_number), (2, 1));
            // Passed: stays so when judged again (its review posted), for that review.
            // Not the head it did not cover, one waiting or green, nor twice.
            assert!(!mark_passed(&pool, two, &y, "r", None).await.unwrap() && !mark_passed(&pool, one, &"c".repeat(40), "r", None).await.unwrap());
            assert!(mark_passed(&pool, one, &y, "r", None).await.unwrap() && !mark_passed(&pool, one, &y, "s", None).await.unwrap());
            judge(&pool, one, None, false).await.unwrap();
            judge(&pool, one, None, false).await.unwrap();
            let p = said(one, y.clone()).await;
            assert!(p.state == "success" && p.description.starts_with("Passed by hand. It was: 1 finding at or above major"), "{}", p.description);
            // A later review of the same commit is the one that decides, judged anew.
            let three = new_review(1, y.clone()).await;
            end(three, "failed", y.clone(), json!([])).await;
            judge(&pool, three, Some(Severity::Major), false).await.unwrap();
            let on = rows_on(&pool, &(repo.clone(), y.clone())).await.unwrap();
            assert_eq!(on.iter().map(|r| (r.pr_number, r.state.as_str())).collect::<Vec<_>>(), [(1, "error"), (2, "success")]);
            let row = db::get(&pool, one).await.unwrap().unwrap();
            assert!(later_review(&pool, &row).await.unwrap());
            let shown = super::json(&pool, &row).await.unwrap().unwrap();
            assert_eq!((shown["can_pass"].as_bool(), shown["passed"]["reason"].as_str()), (Some(false), Some("r")));
        });
    }
}
