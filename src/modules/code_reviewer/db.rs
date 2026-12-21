//! The code reviewer's queries: the `reviews` and `repositories` tables,
//! which it owns.

use super::model::{Progress, QueuedPull, StoredRequest};
use crate::platform::prompts::PromptsUsed;
use crate::platform::usage::Usage;
use crate::shared::types::Review;
use chrono::{DateTime, Utc};
use sqlx::types::Json;
use sqlx::PgPool;
use uuid::Uuid;

#[derive(Debug, sqlx::FromRow)]
pub struct ReviewRow {
    pub id: Uuid,
    pub status: String,
    pub stage: Option<String>,
    pub progress: Option<Json<Progress>>,
    pub request: Json<StoredRequest>,
    pub result: Option<Json<Review>>,
    pub usage: Option<Json<Usage>>,
    pub prompts: Option<Json<PromptsUsed>>,
    pub error: Option<String>,
    pub created_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    pub repository_id: Option<Uuid>,
    pub pr_number: Option<i32>,
    pub head_sha: Option<String>,
    pub trigger: String,
    pub post: bool,
    pub posted_at: Option<DateTime<Utc>>,
    pub posted_url: Option<String>,
    pub post_error: Option<String>,
}

macro_rules! columns {
    () => {
        "id, status, stage, progress, request, result, usage, prompts, error, created_at, started_at, finished_at, repository_id, pr_number, head_sha, trigger, post, posted_at, posted_url, post_error"
    };
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct RepositoryRow {
    pub id: Uuid,
    pub full_name: String,
    pub auto_review: bool,
    pub auto_since: Option<DateTime<Utc>>,
    pub auto_post: bool,
    pub last_polled_at: Option<DateTime<Utc>>,
    pub last_error: Option<String>,
    pub created_at: DateTime<Utc>,
    /// Reviews of its pull requests kept.
    pub reviews: i64,
}

macro_rules! repository {
    () => {
        "SELECT r.id, r.full_name, r.auto_review, r.auto_since, r.auto_post, r.last_polled_at, r.last_error, r.created_at,
                (SELECT count(*) FROM reviews v WHERE v.repository_id = r.id) AS reviews
         FROM repositories r "
    };
}

pub async fn insert(pool: &PgPool, id: Uuid, request: &StoredRequest) -> sqlx::Result<ReviewRow> {
    sqlx::query_as(concat!("INSERT INTO reviews (id, request) VALUES ($1, $2) RETURNING ", columns!())).bind(id).bind(Json(request)).fetch_one(pool).await
}

/// Queues a review of a pull request.
pub async fn insert_pull(pool: &PgPool, id: Uuid, q: &QueuedPull) -> sqlx::Result<ReviewRow> {
    sqlx::query_as(concat!(
        "INSERT INTO reviews (id, request, repository_id, pr_number, head_sha, trigger, post) VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING ",
        columns!()
    ))
    .bind(id)
    .bind(Json(&q.stored))
    .bind(q.repository_id)
    .bind(q.number)
    .bind(&q.head_sha)
    .bind(q.trigger.name())
    .bind(q.post)
    .fetch_one(pool)
    .await
}

pub async fn get(pool: &PgPool, id: Uuid) -> sqlx::Result<Option<ReviewRow>> {
    sqlx::query_as(concat!("SELECT ", columns!(), " FROM reviews WHERE id = $1")).bind(id).fetch_optional(pool).await
}

pub async fn newest(pool: &PgPool, limit: i64) -> sqlx::Result<Vec<ReviewRow>> {
    sqlx::query_as(concat!("SELECT ", columns!(), " FROM reviews ORDER BY created_at DESC LIMIT $1")).bind(limit).fetch_all(pool).await
}

/// The advisory lock every claim takes (any fixed number of the module's).
const CLAIM_LOCK: i64 = 1_000_001;

/// Takes the oldest queued review and marks it `running`, but only while
/// fewer reviews are running than `settings.max_concurrent_reviews`.
///
/// Why it cannot go over the limit: every claim runs in one transaction
/// that first takes the same transaction-level advisory lock, so claims
/// happen one at a time, across all workers and connections. Under the
/// lock the count of `running` rows is read and the row is marked
/// `running` by the same statement, and the lock is held until that
/// change is committed, so the next claim counts it. A lower limit stops
/// further claims; running reviews are never stopped.
///
/// `started_at` is `clock_timestamp()`, not `now()`: `now()` is the time
/// the transaction began, taken before the wait for the lock, so a review
/// queued during that wait would seem to start before it was created.
pub async fn claim(pool: &PgPool) -> sqlx::Result<Option<ReviewRow>> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock($1)").bind(CLAIM_LOCK).execute(&mut *tx).await?;
    let row = sqlx::query_as(concat!(
        "UPDATE reviews SET status = 'running', started_at = clock_timestamp(), stage = NULL, progress = NULL, error = NULL
         WHERE id = (SELECT id FROM reviews WHERE status = 'queued' ORDER BY created_at LIMIT 1 FOR UPDATE SKIP LOCKED)
           AND (SELECT count(*) FROM reviews WHERE status = 'running') < (SELECT max_concurrent_reviews FROM settings WHERE id)
         RETURNING ",
        columns!()
    ))
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(row)
}

/// The concurrency setting and the queue now: (limit, running, queued).
pub async fn settings(pool: &PgPool) -> sqlx::Result<(i32, i64, i64)> {
    sqlx::query_as(
        "SELECT (SELECT max_concurrent_reviews FROM settings WHERE id),
                (SELECT count(*) FROM reviews WHERE status = 'running'),
                (SELECT count(*) FROM reviews WHERE status = 'queued')",
    )
    .fetch_one(pool)
    .await
}

/// The sources of known vulnerabilities a review uses (read when it starts).
pub async fn vulnerability_sources(pool: &PgPool) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar("SELECT vulnerability_sources FROM settings WHERE id").fetch_one(pool).await
}

/// Changes the settings given (`None` keeps a value) in one statement, and
/// answers the values now: (limit, vulnerability sources).
pub async fn change_settings(pool: &PgPool, limit: Option<i32>, sources: Option<&[String]>) -> sqlx::Result<(i32, Vec<String>)> {
    sqlx::query_as(
        "UPDATE settings SET max_concurrent_reviews = COALESCE($1, max_concurrent_reviews),
                             vulnerability_sources = COALESCE($2, vulnerability_sources),
                             updated_at = now()
         WHERE id RETURNING max_concurrent_reviews, vulnerability_sources",
    )
    .bind(limit)
    .bind(sources)
    .fetch_one(pool)
    .await
}

/// How many queued reviews were queued before this one.
pub async fn queued_ahead(pool: &PgPool, id: Uuid) -> sqlx::Result<i64> {
    sqlx::query_scalar("SELECT count(*) FROM reviews WHERE status = 'queued' AND created_at < (SELECT created_at FROM reviews WHERE id = $1)").bind(id).fetch_one(pool).await
}

pub async fn set_stage(pool: &PgPool, id: Uuid, stage: &str) -> sqlx::Result<()> {
    sqlx::query("UPDATE reviews SET stage = $2 WHERE id = $1").bind(id).bind(stage).execute(pool).await.map(|_| ())
}

pub async fn set_progress(pool: &PgPool, id: Uuid, progress: &Progress) -> sqlx::Result<()> {
    sqlx::query("UPDATE reviews SET progress = $2 WHERE id = $1").bind(id).bind(Json(progress)).execute(pool).await.map(|_| ())
}

/// How posting a finished review went, when it was posted with its end.
#[derive(Debug, Default)]
pub struct Posting<'a> {
    pub url: Option<&'a str>,
    pub error: Option<&'a str>,
}

/// A finished review, with the commit it was of (for a pull request) and,
/// when it was posted as it finished, how that went: one update, so the
/// review is never seen done but not yet posted.
pub async fn finish(pool: &PgPool, id: Uuid, review: &Review, usage: &Usage, prompts: &PromptsUsed, head_sha: Option<&str>, posting: Posting<'_>) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE reviews SET status = 'done', stage = NULL, finished_at = now(), result = $2, usage = $3, prompts = $4,
             head_sha = COALESCE($5, head_sha), posted_url = $6, posted_at = CASE WHEN $6::text IS NULL THEN NULL ELSE now() END, post_error = $7
         WHERE id = $1",
    )
    .bind(id)
    .bind(Json(review))
    .bind(Json(usage))
    .bind(Json(prompts))
    .bind(head_sha)
    .bind(posting.url)
    .bind(posting.error)
    .execute(pool)
    .await
    .map(|_| ())
}

/// A review posted after it finished. Only one not yet posted is changed;
/// false when it had been.
pub async fn set_posted(pool: &PgPool, id: Uuid, url: &str) -> sqlx::Result<bool> {
    Ok(sqlx::query("UPDATE reviews SET posted_at = now(), posted_url = $2, post_error = NULL WHERE id = $1 AND posted_at IS NULL")
        .bind(id)
        .bind(url)
        .execute(pool)
        .await?
        .rows_affected()
        == 1)
}

/// Records why posting failed; whether a row was changed (false once the
/// review is posted or removed).
pub async fn set_post_error(pool: &PgPool, id: Uuid, error: &str) -> sqlx::Result<bool> {
    Ok(sqlx::query("UPDATE reviews SET post_error = $2 WHERE id = $1 AND posted_at IS NULL").bind(id).bind(error).execute(pool).await?.rows_affected() == 1)
}

/// The newest review of each of a repository's pull requests.
pub async fn latest_per_pull(pool: &PgPool, repository_id: Uuid) -> sqlx::Result<Vec<ReviewRow>> {
    sqlx::query_as(concat!("SELECT DISTINCT ON (pr_number) ", columns!(), " FROM reviews WHERE repository_id = $1 AND pr_number IS NOT NULL ORDER BY pr_number, created_at DESC"))
        .bind(repository_id)
        .fetch_all(pool)
        .await
}

/// The numbers of a repository's pull requests that have a review.
pub async fn reviewed_numbers(pool: &PgPool, repository_id: Uuid) -> sqlx::Result<Vec<i32>> {
    sqlx::query_scalar("SELECT DISTINCT pr_number FROM reviews WHERE repository_id = $1 AND pr_number IS NOT NULL").bind(repository_id).fetch_all(pool).await
}

/// Connects a repository; `None` when one of that name (whatever the
/// case) is connected already.
pub async fn insert_repository(pool: &PgPool, id: Uuid, full_name: &str) -> sqlx::Result<Option<RepositoryRow>> {
    let inserted = sqlx::query("INSERT INTO repositories (id, full_name) VALUES ($1, $2) ON CONFLICT ((lower(full_name))) DO NOTHING")
        .bind(id)
        .bind(full_name)
        .execute(pool)
        .await?
        .rows_affected();
    if inserted == 0 {
        return Ok(None);
    }
    get_repository(pool, id).await
}

pub async fn repository_named(pool: &PgPool, full_name: &str) -> sqlx::Result<Option<RepositoryRow>> {
    sqlx::query_as(concat!(repository!(), "WHERE lower(r.full_name) = lower($1)")).bind(full_name).fetch_optional(pool).await
}

pub async fn get_repository(pool: &PgPool, id: Uuid) -> sqlx::Result<Option<RepositoryRow>> {
    sqlx::query_as(concat!(repository!(), "WHERE r.id = $1")).bind(id).fetch_optional(pool).await
}

pub async fn repositories(pool: &PgPool) -> sqlx::Result<Vec<RepositoryRow>> {
    sqlx::query_as(concat!(repository!(), "ORDER BY lower(r.full_name)")).fetch_all(pool).await
}

/// The repositories with automatic review on.
pub async fn auto_repositories(pool: &PgPool) -> sqlx::Result<Vec<RepositoryRow>> {
    sqlx::query_as(concat!(repository!(), "WHERE r.auto_review AND r.auto_since IS NOT NULL ORDER BY r.created_at")).fetch_all(pool).await
}

/// Switching automatic review on starts it from now (pull requests opened
/// before are left alone); switching it on again keeps its start; off
/// clears it.
pub async fn set_auto_review(pool: &PgPool, id: Uuid, on: bool) -> sqlx::Result<()> {
    sqlx::query("UPDATE repositories SET auto_since = CASE WHEN $2 THEN COALESCE(CASE WHEN auto_review THEN auto_since END, now()) END, auto_review = $2 WHERE id = $1")
        .bind(id)
        .bind(on)
        .execute(pool)
        .await
        .map(|_| ())
}

pub async fn set_auto_post(pool: &PgPool, id: Uuid, on: bool) -> sqlx::Result<()> {
    sqlx::query("UPDATE repositories SET auto_post = $2 WHERE id = $1").bind(id).bind(on).execute(pool).await.map(|_| ())
}

/// Removes a repository; its reviews are kept, no longer linked to it. Its
/// queued reviews fail first with `queued_error`, in the same transaction,
/// so none of them runs (or is posted) after it is gone. Answers the ids of
/// the reviews it failed, for their events once committed.
pub async fn delete_repository(pool: &PgPool, id: Uuid, queued_error: &str) -> sqlx::Result<Vec<Uuid>> {
    let mut tx = pool.begin().await?;
    let failed: Vec<Uuid> = sqlx::query_scalar("UPDATE reviews SET status = 'failed', finished_at = now(), error = $2 WHERE repository_id = $1 AND status = 'queued' RETURNING id")
        .bind(id)
        .bind(queued_error)
        .fetch_all(&mut *tx)
        .await?;
    // A running review of it (one claimed in the same instant included)
    // no longer posts by itself; set before the delete nulls `repository_id`.
    sqlx::query("UPDATE reviews SET post = false WHERE repository_id = $1 AND status = 'running'").bind(id).execute(&mut *tx).await?;
    sqlx::query("DELETE FROM repositories WHERE id = $1").bind(id).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(failed)
}

/// A review's repository now (null once the repository is removed) and
/// whether it is still to be posted by itself (false once it is removed).
pub async fn repository_of(pool: &PgPool, id: Uuid) -> sqlx::Result<(Option<Uuid>, bool)> {
    sqlx::query_as("SELECT repository_id, post FROM reviews WHERE id = $1").bind(id).fetch_one(pool).await
}

/// How the last look at a repository went.
pub async fn set_polled(pool: &PgPool, id: Uuid, error: Option<&str>) -> sqlx::Result<()> {
    sqlx::query("UPDATE repositories SET last_polled_at = now(), last_error = $2 WHERE id = $1").bind(id).bind(error).execute(pool).await.map(|_| ())
}

/// A failed review keeps the stage it failed in and what it used.
pub async fn fail(pool: &PgPool, id: Uuid, error: &str, usage: Option<&Usage>, prompts: Option<&PromptsUsed>) -> sqlx::Result<()> {
    sqlx::query("UPDATE reviews SET status = 'failed', finished_at = now(), error = $2, usage = $3, prompts = $4 WHERE id = $1")
        .bind(id)
        .bind(error)
        .bind(usage.map(Json))
        .bind(prompts.map(Json))
        .execute(pool)
        .await
        .map(|_| ())
}

/// Reviews left `running` by a process that stopped go back to the queue.
pub async fn requeue_running(pool: &PgPool) -> sqlx::Result<u64> {
    Ok(sqlx::query("UPDATE reviews SET status = 'queued', stage = NULL, progress = NULL, started_at = NULL WHERE status = 'running'").execute(pool).await?.rows_affected())
}
