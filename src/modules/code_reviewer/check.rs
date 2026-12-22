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
//! is sent. GitHub not answering is tried three times; a refusal once; then
//! the reason is kept and shown, and a person can set it again.

use super::model::{self, NewPass, ReviewJson};
use super::{api, db, notify, ReviewerState};
use crate::server::http::{ApiError, ApiJson};
use crate::shared::github::{host_status, GitHost};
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

/// Seconds before the second and the third try of one that got no answer.
const WAITS: [u64; 2] = [5, 30];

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
        Err(e) => eprintln!("review {}: writing its merge check failed: {e}", row.id),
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
        Err(e) => eprintln!("review {id}: reading it for its merge check failed: {e}"),
    }
    if let Err(e) = sqlx::query("UPDATE merge_checks SET fail_at = $2 WHERE review_id = $1").bind(id).bind(line.name()).execute(&state.pool).await {
        eprintln!("review {id}: writing its merge check's line failed: {e}");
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
        Err(e) => eprintln!("review {id}: working out its merge check failed: {e}"),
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
        Some(r) if row.status == "done" => merge_check::outcome(&r.0, line, row.posted_at.is_some()),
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

/// Tells GitHub what a commit's check says, up to `tries` times when it
/// does not answer.
async fn tell(state: Arc<ReviewerState>, commit: Commit, tries: usize) {
    for n in 1..=tries {
        match tell_once(&state, &commit, n == tries).await {
            Ok(true) => return,
            Ok(false) => tokio::time::sleep(Duration::from_secs(WAITS[(n - 1).min(WAITS.len() - 1)])).await,
            Err(e) => return eprintln!("the merge check of {} in {}: the database failed: {e}", commit.1, commit.0),
        }
    }
}

/// One try. False when GitHub did not answer and it is worth another; on
/// the `last`, that is kept as the reason, as a refusal always is.
async fn tell_once(state: &Arc<ReviewerState>, commit: &Commit, last: bool) -> sqlx::Result<bool> {
    let _one_at_a_time = state.check_locks.of(commit).lock().await;
    loop {
        let rows = rows_on(&state.pool, commit).await?;
        if !rows.iter().any(CheckRow::to_tell) {
            return Ok(true);
        }
        let Some(k) = merge_check::standing(&rows.iter().map(CheckRow::state).collect::<Vec<_>>()) else { return Ok(true) };
        let shown = &rows[k];
        let description = if rows.len() > 1 { format!("#{}: {}", shown.pr_number, shown.description) } else { shown.description.clone() };
        let status = CommitStatus { state: shown.state(), context: CONTEXT.into(), description, target_url: shown.target_url.clone() };
        let (host, c) = (state.config.github(), commit.clone());
        let sent = tokio::task::spawn_blocking(move || host.set_status(&c.0, &c.1, &status)).await;
        let error = match sent {
            Ok(Ok(())) => None,
            Ok(Err(e)) => {
                // No answer, or the host's own trouble; anything else is a refusal.
                let again = host_status(&e).map_or(state.config.github_token.is_some(), |s| s >= 500 || s == 429);
                if again && !last {
                    return Ok(false);
                }
                Some(format!("{e:#}"))
            }
            Err(e) => Some(format!("Setting the status stopped unexpectedly: {e}")),
        };
        if let Some(why) = &error {
            eprintln!("the merge check of {} in {} was not set: {why}", commit.1, commit.0);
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
        eprintln!("reading the merge checks left pending failed: {e}");
        Vec::new()
    });
    for id in ended {
        if let Err(e) = judge(&state.pool, id, None, false).await {
            eprintln!("review {id}: working out its merge check failed: {e}");
        }
    }
    let unsent: sqlx::Result<Vec<Commit>> = sqlx::query_as("SELECT DISTINCT repo, sha FROM merge_checks WHERE set_at IS NULL AND send_error IS NULL").fetch_all(&state.pool).await;
    match unsent {
        Ok(commits) => {
            for commit in commits {
                tell(state.clone(), commit, 1 + WAITS.len()).await;
            }
        }
        Err(e) => eprintln!("reading the merge checks not sent failed: {e}"),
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
    r.passed_at.map_or(serde_json::Value::Null, |at| json!({ "at": at, "reason": r.pass_reason }))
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
    // does not show.
    let earlier: Vec<serde_json::Value> = match (&row.result, c.line()) {
        (Some(r), Some(line)) => merge_check::counted(&r.0, line)
            .earlier
            .iter()
            .map(|(review, f)| json!({ "review_id": review, "severity": f.severity, "file": f.file, "line": f.line, "title": f.title }))
            .collect(),
        _ => Vec::new(),
    };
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
pub async fn set_again(State(state): State<Arc<ReviewerState>>, Path(id): Path<String>) -> Result<Json<ReviewJson>, ApiError> {
    let row = to_settle(&state, &id).await?;
    let line = db::rules_of_review(&state.pool, row.id).await?.and_then(|r| r.fail_check_at);
    let commits = judge(&state.pool, row.id, line, true).await?;
    if commits.is_empty() {
        return Err(ApiError::bad_request("The merge check is off for this repository: say at which severity it fails in its review rules first."));
    }
    answer(&state, row.id, commits).await
}

/// `POST /api/reviews/{id}/check/pass`: `{reason}`. A person passes the
/// failing check of this commit; a new commit is judged as usual.
pub async fn pass(State(state): State<Arc<ReviewerState>>, Path(id): Path<String>, ApiJson(new): ApiJson<NewPass>) -> Result<Json<ReviewJson>, ApiError> {
    let reason = model::check_pass(&new).map_err(ApiError::bad_request)?;
    let row = to_settle(&state, &id).await?;
    let passed = sqlx::query("UPDATE merge_checks SET passed_at = now(), pass_reason = $3 WHERE review_id = $1 AND sha = $2 AND passed_at IS NULL AND state IN ('failure', 'error')")
        .bind(row.id)
        .bind(&row.head_sha)
        .bind(&reason)
        .execute(&state.pool)
        .await?
        .rows_affected();
    if passed == 0 {
        return Err(conflict("There is no failing check on this review to pass."));
    }
    let commits = judge(&state.pool, row.id, None, false).await?;
    answer(&state, row.id, commits).await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Against a real database only when `REVIEWER_TEST_DATABASE_URL` names
    /// one: what is written for a review as it is queued, ends and is
    /// passed, and which row decides a commit.
    #[test]
    fn a_reviews_check_is_opened_judged_settled_and_passed_for_its_commit_only() {
        let Ok(url) = std::env::var("REVIEWER_TEST_DATABASE_URL") else { return };
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let pool = PgPool::connect(&url).await.unwrap();
            let mut migrator = sqlx::migrate::Migrator::with_migrations(super::super::MIGRATIONS.iter().cloned().collect());
            migrator.set_ignore_missing(true);
            migrator.run(&pool).await.unwrap();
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
            sqlx::query("UPDATE merge_checks SET passed_at = now(), pass_reason = 'r' WHERE review_id = $1 AND sha = $2").bind(one).bind(&y).execute(&pool).await.unwrap();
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
            sqlx::query("DELETE FROM reviews WHERE id = ANY($1)").bind(vec![off, one, two, three]).execute(&pool).await.unwrap();
        });
    }
}
