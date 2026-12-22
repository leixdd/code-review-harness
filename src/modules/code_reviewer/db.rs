//! The code reviewer's queries: the `reviews` and `repositories` tables,
//! which it owns.

use super::model::{CheckedJobs, CheckedRules, Progress, QueuedPull, RepositorySettings, StoredRequest};
use crate::platform::limits::Reading;
use crate::platform::log;
use crate::platform::prompts::PromptsUsed;
use crate::platform::usage::Usage;
use crate::shared::ceiling::Ceiling;
use crate::shared::types::{CalibrationPoint, HeldFinding, PointLabel, Review, ReviewRules, Severity};
use chrono::{DateTime, Utc};
use sqlx::types::Json;
use sqlx::{PgExecutor, PgPool};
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
    /// What GitHub would not take of the posted review, in a sentence.
    pub post_note: Option<String>,
    /// The earlier review a follow-up follows, and the head it covered.
    pub follows: Option<Uuid>,
    pub since_sha: Option<String>,
    /// It reviews the files that one left out, at the same head.
    pub rest: bool,
}

macro_rules! columns {
    () => {
        "id, status, stage, progress, request, result, usage, prompts, error, created_at, started_at, finished_at, repository_id, pr_number, head_sha, trigger, post, posted_at, posted_url, post_error, post_note, follows, since_sha, rest"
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
    /// Review the new commits of a pull request reviewed here (with
    /// automatic review on).
    pub review_new_commits: bool,
    /// Why its review comments could not be read last time (decision 0043).
    #[sqlx(default)]
    pub replies_error: Option<String>,
    /// Its review rules (decision 0034).
    #[sqlx(flatten)]
    pub rules: StoredRules,
}

/// A repository's review rules as its row holds them. A severity this
/// build does not know is an error, never "post everything".
#[derive(Debug, Clone, Default)]
pub struct StoredRules(pub ReviewRules);

impl sqlx::FromRow<'_, sqlx::postgres::PgRow> for StoredRules {
    fn from_row(row: &sqlx::postgres::PgRow) -> sqlx::Result<StoredRules> {
        use sqlx::Row;
        let severity = |column: &str| match row.try_get::<Option<String>, _>(column)? {
            None => Ok(None),
            Some(s) => Severity::ALL
                .into_iter()
                .find(|x| x.name() == s)
                .map(Some)
                .ok_or_else(|| sqlx::Error::ColumnDecode { index: column.into(), source: format!("unknown severity {s:?}").into() }),
        };
        Ok(StoredRules(ReviewRules {
            base_branches: row.try_get("base_branches")?,
            skip_drafts: row.try_get("skip_drafts")?,
            skip_bots: row.try_get("skip_bots")?,
            ignore_paths: row.try_get("ignore_paths")?,
            min_severity: severity("min_severity")?,
            fail_check_at: severity("fail_check_at")?,
            summary: row.try_get("summary")?,
            max_cost: row.try_get("max_cost")?,
            max_input_tokens: row.try_get::<Option<i64>, _>("max_input_tokens")?.map(|t| t.max(0) as u64),
            one_click_fixes: row.try_get("one_click_fixes")?,
            answer_replies: row.try_get("answer_replies")?,
        }))
    }
}

macro_rules! repository {
    () => {
        "SELECT r.id, r.full_name, r.auto_review, r.auto_since, r.auto_post, r.last_polled_at, r.last_error, r.created_at, r.review_new_commits, r.replies_error,
                r.base_branches, r.skip_drafts, r.skip_bots, r.ignore_paths, r.min_severity, r.fail_check_at, r.summary, r.one_click_fixes, r.answer_replies, r.max_cost, r.max_input_tokens,
                (SELECT count(*) FROM reviews v WHERE v.repository_id = r.id) AS reviews
         FROM repositories r "
    };
}

pub async fn insert(pool: &PgPool, id: Uuid, request: &StoredRequest) -> sqlx::Result<ReviewRow> {
    sqlx::query_as(concat!("INSERT INTO reviews (id, request) VALUES ($1, $2) RETURNING ", columns!())).bind(id).bind(Json(request)).fetch_one(pool).await
}

/// How queueing a pull request review went.
#[derive(Debug)]
pub enum Queued {
    Inserted(Box<ReviewRow>),
    /// A review of the same pull request is queued or running.
    InFlight,
    /// A follow-up was asked for and there are no new commits, or the rest of
    /// a review that is not the newest any more (the sentence).
    NothingNew(String),
}

/// Queues a review of a pull request, unless one of the same pull request
/// is queued or running. For a follow-up (`q.follow`), the review it
/// follows is the newest finished one of the same pull request, read here
/// (`model::follow_from`). The check, the choice and the insert are one
/// transaction under an advisory lock for this repository and pull request,
/// so two cannot both pass the check and a review finishing meanwhile
/// cannot leave a follow-up of an older one. One the poller queued that
/// waits for the subscription's limit gives way to a person's
/// (`q.over_held`): its row becomes the one asked for, in its place, and
/// `new_id` is not used. The id of the review that runs is always the
/// answered row's.
pub async fn insert_pull(pool: &PgPool, new_id: Uuid, q: &QueuedPull) -> sqlx::Result<Queued> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1::text), $2)").bind(q.repository_id).bind(q.number).execute(&mut *tx).await?;
    let busy: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM reviews WHERE repository_id = $1 AND pr_number = $2 AND status IN ('queued', 'running'))")
        .bind(q.repository_id)
        .bind(q.number)
        .fetch_one(&mut *tx)
        .await?;
    // Locked, so a worker claiming it at this moment is waited for.
    let held: Option<Uuid> = if busy && q.over_held {
        sqlx::query_scalar("SELECT id FROM reviews WHERE repository_id = $1 AND pr_number = $2 AND status = 'queued' AND trigger = 'auto' FOR UPDATE")
            .bind(q.repository_id)
            .bind(q.number)
            .fetch_optional(&mut *tx)
            .await?
    } else {
        None
    };
    if busy && held.is_none() {
        return Ok(Queued::InFlight);
    }
    if q.trigger == super::model::Trigger::Auto {
        // The poller and a webhook may both have decided on what was true a
        // moment ago: a head tried already is not reviewed again by itself,
        // nor a first review made twice.
        let newest: Option<Option<String>> = sqlx::query_scalar("SELECT head_sha FROM reviews WHERE repository_id = $1 AND pr_number = $2 ORDER BY created_at DESC LIMIT 1")
            .bind(q.repository_id)
            .bind(q.number)
            .fetch_optional(&mut *tx)
            .await?;
        if newest.is_some_and(|head| !q.follow || head.as_deref() == Some(q.head_sha.as_str())) {
            return Ok(Queued::NothingNew("This pull request was reviewed at this head already.".into()));
        }
    }
    let (follows, since_sha) = if q.follow || q.rest_of.is_some() {
        let latest: Option<(Uuid, Option<String>)> =
            sqlx::query_as("SELECT id, head_sha FROM reviews WHERE repository_id = $1 AND pr_number = $2 AND status = 'done' ORDER BY created_at DESC LIMIT 1")
                .bind(q.repository_id)
                .bind(q.number)
                .fetch_optional(&mut *tx)
                .await?;
        let from = match q.rest_of {
            Some(of) => super::model::rest_from(latest, of, &q.head_sha).map(Some),
            None => super::model::follow_from(latest, &q.head_sha),
        };
        match from {
            Ok(Some((id, head))) => (Some(id), Some(head)),
            Ok(None) => (None, None),
            Err(why) => return Ok(Queued::NothingNew(why)),
        }
    } else {
        (None, None)
    };
    let row = sqlx::query_as(if held.is_some() {
        concat!("UPDATE reviews SET request = $2, repository_id = $3, pr_number = $4, head_sha = $5, trigger = $6, post = $7, follows = $8, since_sha = $9, rest = $10 WHERE id = $1 RETURNING ", columns!())
    } else {
        concat!("INSERT INTO reviews (id, request, repository_id, pr_number, head_sha, trigger, post, follows, since_sha, rest) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) RETURNING ", columns!())
    })
    .bind(held.unwrap_or(new_id))
    .bind(Json(&q.stored))
    .bind(q.repository_id)
    .bind(q.number)
    .bind(&q.head_sha)
    .bind(q.trigger.name())
    .bind(q.post)
    .bind(follows)
    .bind(&since_sha)
    .bind(q.rest_of.is_some())
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Queued::Inserted(Box::new(row)))
}

/// A review as a pull request's list of reviews shows it: no request,
/// usage or prompts, and its result without the findings' text and the
/// carried findings (enough for its headline and follow-up counts).
#[derive(Debug, sqlx::FromRow)]
pub struct PullReviewRow {
    pub id: Uuid,
    pub status: String,
    pub created_at: DateTime<Utc>,
    pub pr_number: Option<i32>,
    pub trigger: String,
    pub head_sha: Option<String>,
    pub follows: Option<Uuid>,
    pub since_sha: Option<String>,
    pub rest: bool,
    pub post: bool,
    pub posted_url: Option<String>,
    pub post_error: Option<String>,
    pub error: Option<String>,
    pub result: Option<Json<Review>>,
}

/// The reviews of these pull requests of a repository, oldest first, in
/// the list's form (`PullReviewRow`).
pub async fn reviews_of_pulls(pool: &PgPool, repository_id: Uuid, numbers: &[i32]) -> sqlx::Result<Vec<PullReviewRow>> {
    sqlx::query_as(
        "SELECT id, status, created_at, pr_number, trigger, head_sha, follows, since_sha, rest, post, posted_url, post_error, error,
                CASE WHEN result IS NULL THEN NULL ELSE jsonb_set(
                    result #- '{follow_up,carried}' #- '{follow_up,still_open}' #- '{cut,taken}', '{findings}',
                    COALESCE((SELECT jsonb_agg((f - 'suggestion') || jsonb_build_object('comment', '')) FROM jsonb_array_elements(result->'findings') f), '[]'::jsonb))
                END AS result
         FROM reviews WHERE repository_id = $1 AND pr_number = ANY($2) ORDER BY created_at",
    )
    .bind(repository_id)
    .bind(numbers)
    .fetch_all(pool)
    .await
}

/// What the poller needs to know of each reviewed pull request of a
/// repository (`model::to_follow_up`).
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct PullHistory {
    pub pr_number: i32,
    /// A review of it is queued or running.
    pub in_flight: bool,
    /// The head of its newest review of any status (what was last tried).
    pub newest_head: Option<String>,
    /// Its newest finished review and the head it covered.
    pub done_id: Option<Uuid>,
    pub done_head: Option<String>,
}

pub async fn pull_history(pool: &PgPool, repository_id: Uuid) -> sqlx::Result<Vec<PullHistory>> {
    sqlx::query_as(
        "SELECT n.pr_number,
                EXISTS (SELECT 1 FROM reviews b WHERE b.repository_id = $1 AND b.pr_number = n.pr_number AND b.status IN ('queued', 'running')) AS in_flight,
                n.head_sha AS newest_head, d.id AS done_id, d.head_sha AS done_head
         FROM (SELECT DISTINCT ON (pr_number) pr_number, head_sha FROM reviews WHERE repository_id = $1 AND pr_number IS NOT NULL ORDER BY pr_number, created_at DESC) n
         LEFT JOIN LATERAL (SELECT id, head_sha FROM reviews WHERE repository_id = $1 AND pr_number = n.pr_number AND status = 'done' ORDER BY created_at DESC LIMIT 1) d ON true",
    )
    .bind(repository_id)
    .fetch_all(pool)
    .await
}

async fn set_review_new_commits(pool: impl PgExecutor<'_>, id: Uuid, on: bool) -> sqlx::Result<()> {
    sqlx::query("UPDATE repositories SET review_new_commits = $2 WHERE id = $1").bind(id).bind(on).execute(pool).await.map(|_| ())
}

/// Writes the settings given, and the rules as checked from them, all or
/// none: one transaction.
pub async fn update_settings(pool: &PgPool, id: Uuid, s: &RepositorySettings, rules: Option<&CheckedRules>) -> sqlx::Result<()> {
    let mut tx = pool.begin().await?;
    if let Some(on) = s.auto_review {
        set_auto_review(&mut *tx, id, on).await?;
    }
    if let Some(on) = s.auto_post {
        set_auto_post(&mut *tx, id, on).await?;
    }
    if let Some(on) = s.review_new_commits {
        set_review_new_commits(&mut *tx, id, on).await?;
    }
    if let Some(rules) = rules {
        set_rules(&mut *tx, id, rules).await?;
    }
    // What they let through is looked for at once, also in a repository the
    // poller leaves out while its webhook works (`webhooks`).
    sqlx::query("UPDATE repositories SET look_wanted_at = clock_timestamp() WHERE id = $1").bind(id).execute(&mut *tx).await?;
    tx.commit().await
}

/// Changes the rules given (`None` keeps a value) in one statement.
async fn set_rules(pool: impl PgExecutor<'_>, id: Uuid, c: &CheckedRules) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE repositories SET base_branches = COALESCE($2, base_branches), skip_drafts = COALESCE($3, skip_drafts), skip_bots = COALESCE($4, skip_bots),
                ignore_paths = COALESCE($5, ignore_paths), min_severity = CASE WHEN $6 THEN $7 ELSE min_severity END,
                fail_check_at = CASE WHEN $8 THEN $9 ELSE fail_check_at END, summary = COALESCE($10, summary),
                max_cost = CASE WHEN $11 THEN $12 ELSE max_cost END, max_input_tokens = CASE WHEN $13 THEN $14 ELSE max_input_tokens END,
                one_click_fixes = COALESCE($15, one_click_fixes),
                -- Switched on: replies written from now on are answered.
                replies_on_at = CASE WHEN $16 AND NOT answer_replies THEN now() ELSE replies_on_at END,
                replies_since = CASE WHEN $16 AND NOT answer_replies THEN now() ELSE replies_since END,
                replies_error = CASE WHEN $16 AND NOT answer_replies THEN NULL ELSE replies_error END,
                replies_etag = CASE WHEN $16 AND NOT answer_replies THEN NULL ELSE replies_etag END,
                answer_replies = COALESCE($16, answer_replies)
         WHERE id = $1",
    )
    .bind(id)
    .bind(&c.base_branches)
    .bind(c.skip_drafts)
    .bind(c.skip_bots)
    .bind(&c.ignore_paths)
    .bind(c.min_severity.is_some())
    .bind(c.min_severity.flatten().map(Severity::name))
    .bind(c.fail_check_at.is_some())
    .bind(c.fail_check_at.flatten().map(Severity::name))
    .bind(c.summary)
    .bind(c.max_cost.is_some())
    .bind(c.max_cost.flatten())
    .bind(c.max_input_tokens.is_some())
    .bind(c.max_input_tokens.flatten().map(|t| t as i64))
    .bind(c.one_click_fixes)
    .bind(c.answer_replies)
    .execute(pool)
    .await
    .map(|_| ())
}

/// The ceilings the Settings page sets; what it leaves out is the server's
/// default (`Ceiling::SERVER`).
pub async fn ceiling(pool: impl PgExecutor<'_>) -> sqlx::Result<Ceiling> {
    let (max_cost, tokens): (Option<f64>, Option<i64>) = sqlx::query_as("SELECT max_cost, max_input_tokens FROM settings WHERE id").fetch_one(pool).await?;
    Ok(Ceiling { max_cost, max_input_tokens: tokens.map(|t| t.max(0) as u64) })
}

/// Changes the ceilings given: `Some(None)` goes back to the default.
pub async fn set_ceiling(tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, max_cost: Option<Option<f64>>, max_input_tokens: Option<Option<u64>>) -> sqlx::Result<()> {
    if max_cost.is_none() && max_input_tokens.is_none() {
        return Ok(());
    }
    sqlx::query("UPDATE settings SET max_cost = CASE WHEN $1 THEN $2 ELSE max_cost END, max_input_tokens = CASE WHEN $3 THEN $4 ELSE max_input_tokens END, updated_at = now() WHERE id")
        .bind(max_cost.is_some())
        .bind(max_cost.flatten())
        .bind(max_input_tokens.is_some())
        .bind(max_input_tokens.flatten().map(|t| t as i64))
        .execute(&mut **tx)
        .await
        .map(|_| ())
}

/// The newest finished review of a pull request, and whether one is queued
/// or running.
pub async fn newest_done(pool: &PgPool, repository_id: Uuid, number: i32) -> sqlx::Result<(Option<Uuid>, bool)> {
    sqlx::query_as(
        "SELECT (SELECT id FROM reviews WHERE repository_id = $1 AND pr_number = $2 AND status = 'done' ORDER BY created_at DESC LIMIT 1),
                EXISTS (SELECT 1 FROM reviews WHERE repository_id = $1 AND pr_number = $2 AND status IN ('queued', 'running'))",
    )
    .bind(repository_id)
    .bind(number)
    .fetch_one(pool)
    .await
}

/// The rules of a review's repository now, read when it starts; `None`
/// when it is of no connected repository.
pub async fn rules_of_review(pool: &PgPool, review_id: Uuid) -> sqlx::Result<Option<ReviewRules>> {
    let row: Option<StoredRules> = sqlx::query_as(
        "SELECT r.base_branches, r.skip_drafts, r.skip_bots, r.ignore_paths, r.min_severity, r.fail_check_at, r.summary, r.one_click_fixes, r.answer_replies, r.max_cost, r.max_input_tokens
         FROM repositories r JOIN reviews v ON v.repository_id = r.id WHERE v.id = $1",
    )
    .bind(review_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| r.0))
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
///
/// `hold_auto`: the ones the poller queued are left waiting (the
/// subscription's limit, `limits::Now::hold`); a person's never are.
pub async fn claim(pool: &PgPool, hold_auto: bool) -> sqlx::Result<Option<ReviewRow>> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock($1)").bind(CLAIM_LOCK).execute(&mut *tx).await?;
    let row = sqlx::query_as(concat!(
        "UPDATE reviews SET status = 'running', started_at = clock_timestamp(), stage = NULL, progress = NULL, error = NULL
         WHERE id = (SELECT id FROM reviews WHERE status = 'queued' AND NOT ($1 AND trigger = 'auto') ORDER BY created_at LIMIT 1 FOR UPDATE SKIP LOCKED)
           AND (SELECT count(*) FROM reviews WHERE status = 'running') < (SELECT max_concurrent_reviews FROM settings WHERE id)
         RETURNING ",
        columns!()
    ))
    .bind(hold_auto)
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

/// Changes the settings given (`None` keeps a value) in one statement, in
/// the caller's transaction, and answers the values now: (limit,
/// vulnerability sources). `jobs` (only ever as `check_job_models` checked
/// it: an object) is merged into the stored models per job: a job given
/// replaces its own, a job's `null` removes it, the others are kept; a
/// stored value that is not an object is replaced whole.
pub async fn change_settings(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    limit: Option<i32>,
    sources: Option<&[String]>,
    jobs: Option<&CheckedJobs>,
) -> sqlx::Result<(i32, Vec<String>)> {
    sqlx::query_as(
        "UPDATE settings SET max_concurrent_reviews = COALESCE($1, max_concurrent_reviews),
                             vulnerability_sources = COALESCE($2, vulnerability_sources),
                             job_models = CASE WHEN $3::jsonb IS NULL OR jsonb_typeof($3::jsonb) <> 'object' THEN job_models
                                               WHEN jsonb_typeof(job_models) <> 'object' THEN jsonb_strip_nulls($3::jsonb)
                                               ELSE jsonb_strip_nulls(job_models || $3::jsonb) END,
                             updated_at = now()
         WHERE id RETURNING max_concurrent_reviews, vulnerability_sources",
    )
    .bind(limit)
    .bind(sources)
    .bind(jobs.map(|j| Json(j.as_json())))
    .fetch_one(&mut **tx)
    .await
}

/// The stored models per job, the settings row locked until the caller's
/// transaction ends: a change is checked against what it is written over.
pub async fn job_models_for_update(tx: &mut sqlx::Transaction<'_, sqlx::Postgres>) -> sqlx::Result<serde_json::Value> {
    let v: Json<serde_json::Value> = sqlx::query_scalar("SELECT job_models FROM settings WHERE id FOR UPDATE").fetch_one(&mut **tx).await?;
    Ok(v.0)
}

/// The models per job saved on the Settings page (migration 1007): a JSON
/// object keyed by the job's name. Read when each review starts.
pub async fn job_models(pool: &PgPool) -> sqlx::Result<serde_json::Value> {
    let v: sqlx::types::Json<serde_json::Value> = sqlx::query_scalar("SELECT job_models FROM settings WHERE id").fetch_one(pool).await?;
    Ok(v.0)
}

/// How many queued reviews were queued before this one and start before
/// it: with `hold_auto`, the waiting ones of the poller do not count for a
/// person's.
pub async fn queued_ahead(pool: &PgPool, id: Uuid, hold_auto: bool) -> sqlx::Result<i64> {
    sqlx::query_scalar(
        "SELECT count(*) FROM reviews v, (SELECT created_at, trigger FROM reviews WHERE id = $1) me
         WHERE v.status = 'queued' AND v.created_at < me.created_at AND NOT ($2 AND v.trigger = 'auto' AND me.trigger <> 'auto')",
    )
    .bind(id)
    .bind(hold_auto)
    .fetch_one(pool)
    .await
}

/// The setting that holds automatic reviews (a percent, or off) and the
/// newest reading of a provider's limits, or why the stored one cannot be
/// read.
pub async fn limits(pool: &PgPool, provider: &str) -> sqlx::Result<(Option<i32>, Result<Option<Reading>, String>)> {
    let (hold_at, reading): (Option<i32>, Option<Json<serde_json::Value>>) =
        sqlx::query_as("SELECT hold_auto_at_percent, (SELECT reading FROM subscription_limits WHERE provider = $1) FROM settings WHERE id").bind(provider).fetch_one(pool).await?;
    Ok((hold_at, reading.map(|r| serde_json::from_value(r.0).map_err(|e| e.to_string())).transpose()))
}

pub async fn set_hold_auto_at(tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, percent: Option<i32>) -> sqlx::Result<()> {
    sqlx::query("UPDATE settings SET hold_auto_at_percent = $1, updated_at = now() WHERE id").bind(percent).execute(&mut **tx).await.map(|_| ())
}

/// The advisory lock a write of the limits takes (another fixed number).
const LIMITS_LOCK: i64 = 1_000_002;

/// Puts a reading, of a call started at `asked`, on top of the stored one
/// (`merge`), one write at a time. A stored one that cannot be read is
/// replaced, and why it could not is answered.
pub async fn save_limits(pool: &PgPool, provider: &str, reading: Reading, asked: DateTime<Utc>, merge: fn(Reading, Reading, DateTime<Utc>) -> Reading) -> sqlx::Result<Option<String>> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock($1)").bind(LIMITS_LOCK).execute(&mut *tx).await?;
    let old: Option<Json<serde_json::Value>> = sqlx::query_scalar("SELECT reading FROM subscription_limits WHERE provider = $1").bind(provider).fetch_optional(&mut *tx).await?;
    let (reading, unreadable) = match old.map(|o| serde_json::from_value(o.0)) {
        Some(Ok(old)) => (merge(old, reading, asked), None),
        Some(Err(e)) => (reading, Some(e.to_string())),
        None => (reading, None),
    };
    sqlx::query("INSERT INTO subscription_limits (provider, reading, read_at) VALUES ($1, $2, $3) ON CONFLICT (provider) DO UPDATE SET reading = EXCLUDED.reading, read_at = EXCLUDED.read_at")
        .bind(provider)
        .bind(Json(&reading))
        .bind(reading.read_at)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(unreadable)
}

/// Whether an automatic review of this pull request waits in the queue.
pub async fn auto_queued(pool: &PgPool, repository: Uuid, number: i32) -> sqlx::Result<bool> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM reviews WHERE repository_id = $1 AND pr_number = $2 AND status = 'queued' AND trigger = 'auto')")
        .bind(repository)
        .bind(number)
        .fetch_one(pool)
        .await
}

/// Puts a running review of the poller's back in the queue, in its place;
/// false when it is not one, or its repository was removed meanwhile.
pub async fn requeue_auto(pool: &PgPool, id: Uuid) -> sqlx::Result<bool> {
    Ok(sqlx::query("UPDATE reviews SET status = 'queued', stage = NULL, progress = NULL, started_at = NULL WHERE id = $1 AND status = 'running' AND trigger = 'auto' AND repository_id IS NOT NULL")
        .bind(id)
        .execute(pool)
        .await?
        .rows_affected()
        == 1)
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
    /// What GitHub would not take of it (`Posted::note`).
    pub note: Option<&'a str>,
    pub error: Option<&'a str>,
}

/// A finished review, with the commit it was of (for a pull request) and,
/// when it was posted as it finished, how that went: one update, so the
/// review is never seen done but not yet posted. A withdrawn finding it
/// found again on changed lines counts again in the same update.
pub async fn finish(pool: &PgPool, id: Uuid, review: &Review, usage: &Usage, prompts: &PromptsUsed, head_sha: Option<&str>, posting: Posting<'_>) -> sqlx::Result<()> {
    let again = review.follow_up.iter().flat_map(|u| &u.already_reported).filter(|s| s.lines_changed);
    let (first, found): (Vec<Uuid>, Vec<&str>) = again
        .filter_map(|s| match Uuid::parse_str(&s.review_id) {
            Ok(first) => Some((first, s.earlier_id.as_str())),
            // No withdrawal is of it: `withdrawals::confirmed` reads the id the same way.
            Err(_) => {
                log::warn("review.first_not_known", "a finding is said to be reported first by what is no review's id").review(id).finding(&s.finding_id).write();
                None
            }
        })
        .unzip();
    sqlx::query(
        "WITH again AS (UPDATE withdrawals w SET found_again_in = $1 FROM unnest($9::uuid[], $10::text[]) AS x (r, f) WHERE w.review_id = x.r AND w.finding_id = x.f)
         UPDATE reviews SET status = 'done', stage = NULL, finished_at = now(), result = $2, usage = $3, prompts = $4,
             head_sha = COALESCE($5, head_sha), posted_url = $6, posted_at = CASE WHEN $6::text IS NULL THEN NULL ELSE now() END, post_error = $7, post_note = $8
         WHERE id = $1",
    )
    .bind(id)
    .bind(Json(review))
    .bind(Json(usage))
    .bind(Json(prompts))
    .bind(head_sha)
    .bind(posting.url)
    .bind(posting.error)
    .bind(posting.note)
    .bind(first)
    .bind(found)
    .execute(pool)
    .await
    .map(|_| ())
}

/// A review posted after it finished. Only one not yet posted is changed;
/// false when it had been. `held_back`: the review's held-back findings
/// with those the person ticked marked, when any was, written with it.
/// `note`: what GitHub would not take of it (`Posted::note`).
pub async fn set_posted(pool: &PgPool, id: Uuid, url: &str, note: Option<&str>, held_back: Option<&[HeldFinding]>) -> sqlx::Result<bool> {
    Ok(sqlx::query(
        "UPDATE reviews SET posted_at = now(), posted_url = $2, post_error = NULL, post_note = $4,
                result = CASE WHEN $3::jsonb IS NULL THEN result ELSE jsonb_set(result, '{held_back}', $3::jsonb) END
         WHERE id = $1 AND posted_at IS NULL",
    )
        .bind(id)
        .bind(url)
        .bind(held_back.map(Json))
        .bind(note)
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
async fn set_auto_review(pool: impl PgExecutor<'_>, id: Uuid, on: bool) -> sqlx::Result<()> {
    sqlx::query("UPDATE repositories SET auto_since = CASE WHEN $2 THEN COALESCE(CASE WHEN auto_review THEN auto_since END, now()) END, auto_review = $2 WHERE id = $1")
        .bind(id)
        .bind(on)
        .execute(pool)
        .await
        .map(|_| ())
}

async fn set_auto_post(pool: impl PgExecutor<'_>, id: Uuid, on: bool) -> sqlx::Result<()> {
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

// The decision model's profile and the calibration runs (migration 1004).

/// The lines stored for a decision model: `(confirm_at, reject_at)`.
pub async fn decision_profile(pool: &PgPool, model: &str) -> sqlx::Result<Option<(f64, f64)>> {
    sqlx::query_as("SELECT confirm_at, reject_at FROM decision_profiles WHERE model = $1").bind(model).fetch_optional(pool).await
}

pub async fn set_decision_profile(pool: &PgPool, model: &str, confirm_at: f64, reject_at: f64) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO decision_profiles (model, confirm_at, reject_at) VALUES ($1, $2, $3)
         ON CONFLICT (model) DO UPDATE SET confirm_at = EXCLUDED.confirm_at, reject_at = EXCLUDED.reject_at, updated_at = now()",
    )
    .bind(model)
    .bind(confirm_at)
    .bind(reject_at)
    .execute(pool)
    .await
    .map(|_| ())
}

pub async fn delete_decision_profile(pool: &PgPool, model: &str) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM decision_profiles WHERE model = $1").bind(model).execute(pool).await.map(|_| ())
}

#[derive(Debug, sqlx::FromRow)]
pub struct CalibrationRow {
    pub id: Uuid,
    pub created_at: DateTime<Utc>,
    pub status: String,
    pub source: String,
    pub provider: Option<String>,
    pub review_model: Option<String>,
    pub decision_model: String,
    pub points: Option<Json<Vec<CalibrationPoint>>>,
    pub summary: Option<Json<serde_json::Value>>,
    pub error: Option<String>,
    pub usage: Option<Json<serde_json::Value>>,
}

macro_rules! calibration_columns {
    () => {
        "id, created_at, status, source, provider, review_model, decision_model, points, summary, error, usage"
    };
}

/// A new calibration run. `None` when another is queued or running (the
/// one-at-a-time index refused it).
pub struct NewCalibrationRun<'a> {
    pub id: Uuid,
    pub status: &'a str,
    pub source: &'a str,
    pub provider: &'a str,
    pub review_model: &'a str,
    pub decision_model: &'a str,
    pub points: Option<&'a [CalibrationPoint]>,
    pub summary: Option<serde_json::Value>,
    pub usage: Option<serde_json::Value>,
}

pub async fn insert_calibration_run(pool: &PgPool, run: NewCalibrationRun<'_>) -> sqlx::Result<Option<CalibrationRow>> {
    let inserted = sqlx::query_as(concat!(
        "INSERT INTO calibration_runs (id, status, source, provider, review_model, decision_model, points, summary, usage) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
         ON CONFLICT DO NOTHING RETURNING ",
        calibration_columns!()
    ))
    .bind(run.id)
    .bind(run.status)
    .bind(run.source)
    .bind(run.provider)
    .bind(run.review_model)
    .bind(run.decision_model)
    .bind(run.points.map(Json))
    .bind(run.summary.map(Json))
    .bind(run.usage.map(Json))
    .fetch_optional(pool)
    .await?;
    Ok(inserted)
}

pub async fn calibration_run(pool: &PgPool, id: Uuid) -> sqlx::Result<Option<CalibrationRow>> {
    sqlx::query_as(concat!("SELECT ", calibration_columns!(), " FROM calibration_runs WHERE id = $1")).bind(id).fetch_optional(pool).await
}

/// The newest run for a decision model, of any status (`done_only`: the
/// newest finished one).
pub async fn newest_calibration_run(pool: &PgPool, model: &str, done_only: bool) -> sqlx::Result<Option<CalibrationRow>> {
    sqlx::query_as(concat!("SELECT ", calibration_columns!(), " FROM calibration_runs WHERE decision_model = $1 AND (NOT $2 OR status = 'done') ORDER BY created_at DESC LIMIT 1"))
        .bind(model)
        .bind(done_only)
        .fetch_optional(pool)
        .await
}

/// Claims a queued run: true when it was still queued and is now running.
pub async fn set_calibration_running(pool: &PgPool, id: Uuid) -> sqlx::Result<bool> {
    Ok(sqlx::query("UPDATE calibration_runs SET status = 'running' WHERE id = $1 AND status = 'queued'").bind(id).execute(pool).await?.rows_affected() == 1)
}

/// Writes a running run's points: true when it was still running.
pub async fn finish_calibration_run(pool: &PgPool, id: Uuid, points: &[CalibrationPoint], summary: serde_json::Value, usage: serde_json::Value) -> sqlx::Result<bool> {
    Ok(sqlx::query("UPDATE calibration_runs SET status = 'done', points = $2, summary = $3, usage = $4, error = NULL WHERE id = $1 AND status = 'running'")
        .bind(id)
        .bind(Json(points))
        .bind(Json(summary))
        .bind(Json(usage))
        .execute(pool)
        .await?
        .rows_affected()
        == 1)
}

/// Fails a run that has not ended: true when it was queued or running.
pub async fn fail_calibration_run(pool: &PgPool, id: Uuid, error: &str, usage: Option<serde_json::Value>) -> sqlx::Result<bool> {
    Ok(sqlx::query("UPDATE calibration_runs SET status = 'failed', error = $2, usage = $3 WHERE id = $1 AND status IN ('queued', 'running')")
        .bind(id)
        .bind(error)
        .bind(usage.map(Json))
        .execute(pool)
        .await?
        .rows_affected()
        == 1)
}

/// Runs a previous process left queued or running: failed, with `why`.
pub async fn fail_unfinished_calibration_runs(pool: &PgPool, why: &str) -> sqlx::Result<u64> {
    Ok(sqlx::query("UPDATE calibration_runs SET status = 'failed', error = $1 WHERE status IN ('queued', 'running')").bind(why).execute(pool).await?.rows_affected())
}

/// Sets one point's label in a finished run, read and written in one
/// transaction (the row locked), with the summary worked out again by
/// `summary`. `Ok(None)` when the run is not there or not finished;
/// `Ok(Some(None))` when it has no such point; else the points as stored.
pub async fn relabel_point(
    pool: &PgPool,
    id: Uuid,
    key: &str,
    label: PointLabel,
    summary: impl Fn(&[CalibrationPoint]) -> serde_json::Value,
) -> sqlx::Result<Option<Option<Vec<CalibrationPoint>>>> {
    let mut tx = pool.begin().await?;
    let row: Option<(Option<Json<Vec<CalibrationPoint>>>,)> = sqlx::query_as("SELECT points FROM calibration_runs WHERE id = $1 AND status = 'done' FOR UPDATE").bind(id).fetch_optional(&mut *tx).await?;
    let Some((points,)) = row else { return Ok(None) };
    let mut points = points.map(|j| j.0).unwrap_or_default();
    if !super::model::relabel(&mut points, key, label) {
        return Ok(Some(None));
    }
    sqlx::query("UPDATE calibration_runs SET points = $2, summary = $3 WHERE id = $1").bind(id).bind(Json(&points)).bind(Json(summary(&points))).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(Some(Some(points)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::types::PullRequest;

    fn sha(c: char) -> String {
        c.to_string().repeat(40)
    }

    fn queued(repository_id: Uuid, number: i32, head: &str, follow: bool) -> QueuedPull {
        let pull = PullRequest {
            number: number as u64,
            title: "t".into(),
            author: "ann".into(),
            author_is_bot: false,
            draft: false,
            head_sha: head.into(),
            base_ref: "main".into(),
            head_ref: "f".into(),
            html_url: "u".into(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        let repository = RepositoryRow { id: repository_id, full_name: "test/db".into(), auto_review: true, auto_since: None, auto_post: false, last_polled_at: None, last_error: None, created_at: Utc::now(), reviews: 0, review_new_commits: true, replies_error: None, rules: Default::default() };
        let q = super::super::model::queue_pull(&repository, &pull, super::super::model::Trigger::Manual, None, true);
        if follow {
            q.following()
        } else {
            q
        }
    }

    async fn finish_at(pool: &PgPool, id: Uuid, head: &str) {
        sqlx::query("UPDATE reviews SET status = 'done', head_sha = $2, finished_at = now(), result = $3 WHERE id = $1")
            .bind(id)
            .bind(head)
            .bind(serde_json::json!({"status": "complete", "scope": "s", "files_reviewed": ["a.rs"], "dropped": 0, "checked": true, "skipped": [],
                "guidelines": {"source": "default", "stacks": [], "defaults": [], "notice": null},
                "findings": [{"id": "f-1", "file": "a.rs", "line": 1, "severity": "major", "title": "T", "comment": "LONG COMMENT", "suggestion": "S", "source": "review-changes", "check": null}]}))
            .execute(pool)
            .await
            .unwrap();
    }

    /// Against a real database only when `REVIEWER_TEST_DATABASE_URL` names
    /// one: the stored models per job are merged per job, a `null` removes
    /// one, the others are kept, and a stored value that is not an object
    /// is replaced whole.
    #[test]
    fn the_models_per_job_are_merged_per_job_and_never_stored_as_anything_but_an_object() {
        let Ok(url) = std::env::var("REVIEWER_TEST_DATABASE_URL") else { return };
        use crate::pipeline::{JobSettings, KeySources};
        let jobs = JobSettings { keys: KeySources { novita_key: Some("n".into()), ..KeySources::default() }, ..JobSettings::default() };
        let checked = |v: serde_json::Value| super::super::model::check_job_models(&v, &jobs, &|_| true).unwrap();
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let pool = PgPool::connect(&url).await.unwrap();
            let mut migrator = sqlx::migrate::Migrator::with_migrations(super::super::MIGRATIONS.iter().cloned().collect());
            migrator.set_ignore_missing(true);
            migrator.run(&pool).await.unwrap();
            let write = |v: Option<CheckedJobs>| {
                let pool = pool.clone();
                async move {
                    let mut tx = pool.begin().await.unwrap();
                    change_settings(&mut tx, None, None, v.as_ref()).await.unwrap();
                    tx.commit().await.unwrap();
                    job_models(&pool).await.unwrap()
                }
            };
            sqlx::query("UPDATE settings SET job_models = '{}'::jsonb WHERE id").execute(&pool).await.unwrap();
            let both = write(Some(checked(serde_json::json!({"review": {"provider": "claude-cli", "model": "sonnet"}, "check": {"provider": "chat"}})))).await;
            assert_eq!(both, serde_json::json!({"review": {"provider": "claude-cli", "model": "sonnet"}, "check": {"provider": "chat"}}));
            // One job changed, the other kept; nothing given, nothing changed.
            let one = write(Some(checked(serde_json::json!({"check": {"provider": "decision"}})))).await;
            assert_eq!(one, serde_json::json!({"review": {"provider": "claude-cli", "model": "sonnet"}, "check": {"provider": "decision"}}));
            assert_eq!(write(None).await, one);
            // null removes a job: no null is left behind.
            assert_eq!(write(Some(checked(serde_json::json!({"review": null})))).await, serde_json::json!({"check": {"provider": "decision"}}));
            // A stored value that is not an object (written by hand) is replaced whole.
            sqlx::query("UPDATE settings SET job_models = '[1, null]'::jsonb WHERE id").execute(&pool).await.unwrap();
            assert_eq!(write(Some(checked(serde_json::json!({"review": null, "check": {"provider": "chat"}})))).await, serde_json::json!({"check": {"provider": "chat"}}));
            sqlx::query("UPDATE settings SET job_models = '{}'::jsonb WHERE id").execute(&pool).await.unwrap();
        });
    }

    /// Against a real database only when `REVIEWER_TEST_DATABASE_URL` names
    /// one: a held review of the poller's is not claimed, a person's is; a
    /// person's review of the same pull request takes the held one's place;
    /// readings are kept merged, and one that cannot be read is said to be that.
    #[test]
    fn held_automatic_reviews_wait_and_give_way_to_a_persons() {
        let Ok(url) = std::env::var("REVIEWER_TEST_DATABASE_URL") else { return };
        use crate::platform::limits::{merge, read_events};
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let pool = PgPool::connect(&url).await.unwrap();
            let mut migrator = sqlx::migrate::Migrator::with_migrations(super::super::MIGRATIONS.iter().cloned().collect());
            migrator.set_ignore_missing(true);
            migrator.run(&pool).await.unwrap();
            let repo = Uuid::new_v4();
            sqlx::query("INSERT INTO repositories (id, full_name) VALUES ($1, $2)").bind(repo).bind(format!("test/{repo}")).execute(&pool).await.unwrap();
            let auto = |n: i32| QueuedPull { trigger: super::super::model::Trigger::Auto, ..queued(repo, n, &sha('a'), true) };
            let Queued::Inserted(held) = insert_pull(&pool, Uuid::new_v4(), &auto(1)).await.unwrap() else { panic!("not queued") };
            // First in the queue, whatever other tests queue meanwhile.
            sqlx::query("UPDATE reviews SET created_at = '2000-01-01' WHERE id = $1").bind(held.id).execute(&pool).await.unwrap();
            let status = |id: Uuid| {
                let pool = pool.clone();
                async move { get(&pool, id).await.unwrap().unwrap().status }
            };
            // Held: a claim passes it by (one it takes instead goes back).
            if let Some(other) = claim(&pool, true).await.unwrap() {
                sqlx::query("UPDATE reviews SET status = 'queued', started_at = NULL WHERE id = $1").bind(other.id).execute(&pool).await.unwrap();
            }
            assert_eq!(status(held.id).await, "queued");
            // A person's review of it: in flight as ever, unless it may take a held one's place.
            assert!(matches!(insert_pull(&pool, Uuid::new_v4(), &queued(repo, 1, &sha('b'), true)).await.unwrap(), Queued::InFlight));
            let unused = Uuid::new_v4();
            let Queued::Inserted(mine) = insert_pull(&pool, unused, &queued(repo, 1, &sha('b'), true).over_held(true)).await.unwrap() else { panic!("not queued") };
            assert_eq!((mine.id, mine.trigger.as_str(), mine.head_sha), (held.id, "manual", Some(sha('b'))));
            // The answered id is the row that runs; the one offered is no review.
            assert!(get(&pool, unused).await.unwrap().is_none());
            // Now a person's: never replaced again, and claimed during the hold.
            assert!(matches!(insert_pull(&pool, Uuid::new_v4(), &queued(repo, 1, &sha('b'), true).over_held(true)).await.unwrap(), Queued::InFlight));
            assert_eq!(claim(&pool, true).await.unwrap().map(|r| r.id), Some(held.id));
            assert!(!requeue_auto(&pool, held.id).await.unwrap(), "a person's review is not put back");
            sqlx::query("UPDATE reviews SET trigger = 'auto' WHERE id = $1").bind(held.id).execute(&pool).await.unwrap();
            assert!(requeue_auto(&pool, held.id).await.unwrap());
            assert_eq!(status(held.id).await, "queued");
            // A person's queued after it has none ahead of it for the hold.
            let Queued::Inserted(second) = insert_pull(&pool, Uuid::new_v4(), &queued(repo, 2, &sha('a'), false)).await.unwrap() else { panic!("not queued") };
            assert_eq!(queued_ahead(&pool, second.id, false).await.unwrap() - queued_ahead(&pool, second.id, true).await.unwrap(), 1);
            sqlx::query("DELETE FROM reviews WHERE repository_id = $1").bind(repo).execute(&pool).await.unwrap();
            sqlx::query("DELETE FROM repositories WHERE id = $1").bind(repo).execute(&pool).await.unwrap();

            sqlx::query("DELETE FROM subscription_limits").execute(&pool).await.unwrap();
            assert_eq!(limits(&pool, "claude-cli").await.unwrap().1, Ok(None));
            let now = Utc::now();
            let reading = |info: serde_json::Value| read_events(&serde_json::json!({"type": "rate_limit_event", "rate_limit_info": info}).to_string(), now).unwrap();
            let reset = now.timestamp() + 600;
            for (w, u) in [("five_hour", 0.24), ("seven_day", 0.34)] {
                save_limits(&pool, "claude-cli", reading(serde_json::json!({"status": "allowed", "rateLimitType": w, "utilization": u, "resetsAt": reset})), now, merge).await.unwrap();
            }
            let kept = limits(&pool, "claude-cli").await.unwrap().1.unwrap().unwrap();
            assert_eq!((kept.windows["five_hour"].used, kept.windows["seven_day"].used), (Some(0.24), Some(0.34)));
            sqlx::query("UPDATE subscription_limits SET reading = '{\"odd\": 1}'::jsonb").execute(&pool).await.unwrap();
            // Unreadable: said, not taken as none; the next reading replaces it and says so.
            assert!(limits(&pool, "claude-cli").await.unwrap().1.unwrap_err().contains("missing field"));
            let fresh = reading(serde_json::json!({"status": "allowed"}));
            assert!(save_limits(&pool, "claude-cli", fresh.clone(), now, merge).await.unwrap().is_some());
            assert_eq!(limits(&pool, "claude-cli").await.unwrap().1, Ok(Some(fresh)));
            sqlx::query("DELETE FROM subscription_limits").execute(&pool).await.unwrap();
            assert!(sqlx::query("UPDATE settings SET hold_auto_at_percent = 0 WHERE id").execute(&pool).await.is_err());
        });
    }

    /// Against a real database only when `REVIEWER_TEST_DATABASE_URL` names
    /// one (a scratch database: the module's migrations are run on it).
    #[test]
    fn one_review_of_a_pull_request_at_a_time_and_a_follow_up_follows_the_newest_finished_one() {
        let Ok(url) = std::env::var("REVIEWER_TEST_DATABASE_URL") else { return };
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let pool = PgPool::connect(&url).await.unwrap();
            let mut migrator = sqlx::migrate::Migrator::with_migrations(super::super::MIGRATIONS.iter().cloned().collect());
            migrator.set_ignore_missing(true);
            migrator.run(&pool).await.unwrap();
            let repo = Uuid::new_v4();
            sqlx::query("INSERT INTO repositories (id, full_name) VALUES ($1, $2)").bind(repo).bind(format!("test/{repo}")).execute(&pool).await.unwrap();
            let (a, b) = (sha('a'), sha('b'));
            // The first review: nothing to follow.
            let Queued::Inserted(first) = insert_pull(&pool, Uuid::new_v4(), &queued(repo, 1, &a, true)).await.unwrap() else { panic!("not queued") };
            assert_eq!((first.follows, first.since_sha.as_deref()), (None, None));
            // While it is queued, neither another review of it nor a follow-up.
            assert!(matches!(insert_pull(&pool, Uuid::new_v4(), &queued(repo, 1, &b, true)).await.unwrap(), Queued::InFlight));
            assert!(matches!(insert_pull(&pool, Uuid::new_v4(), &queued(repo, 1, &b, false)).await.unwrap(), Queued::InFlight));
            // Another pull request of the same repository is not held up.
            assert!(matches!(insert_pull(&pool, Uuid::new_v4(), &queued(repo, 2, &a, false)).await.unwrap(), Queued::Inserted(_)));
            finish_at(&pool, first.id, &a).await;
            // At the same head: nothing new; a full review is still taken.
            assert!(matches!(insert_pull(&pool, Uuid::new_v4(), &queued(repo, 1, &a, true)).await.unwrap(), Queued::NothingNew(w) if w.contains("no new commits")));
            // New commits: a follow-up of the newest finished review, chosen here.
            let Queued::Inserted(second) = insert_pull(&pool, Uuid::new_v4(), &queued(repo, 1, &b, true)).await.unwrap() else { panic!("not queued") };
            assert_eq!((second.follows, second.since_sha.as_deref()), (Some(first.id), Some(a.as_str())));
            finish_at(&pool, second.id, &b).await;
            let Queued::Inserted(third) = insert_pull(&pool, Uuid::new_v4(), &queued(repo, 1, &sha('c'), true)).await.unwrap() else { panic!("not queued") };
            assert_eq!((third.follows, third.since_sha.as_deref()), (Some(second.id), Some(b.as_str())));
            // The list's form: in order, the findings' text left out.
            let list = reviews_of_pulls(&pool, repo, &[1]).await.unwrap();
            assert_eq!(list.iter().map(|r| r.id).collect::<Vec<_>>(), [first.id, second.id, third.id]);
            let f = &list[0].result.as_ref().unwrap().0.findings[0];
            assert_eq!((f.comment.as_str(), f.suggestion.as_deref(), f.title.as_str()), ("", None, "T"));
            assert!(list[2].result.is_none());
            let history = pull_history(&pool, repo).await.unwrap();
            let one = history.iter().find(|h| h.pr_number == 1).unwrap();
            assert_eq!((one.in_flight, one.done_id, one.done_head.as_deref()), (true, Some(second.id), Some(b.as_str())));
            sqlx::query("DELETE FROM repositories WHERE id = $1").bind(repo).execute(&pool).await.unwrap();
        });
    }

    /// Against a real database only when `REVIEWER_TEST_DATABASE_URL` names
    /// one: a repository connected has the rules of before the rules; a
    /// change writes only what is given; a review reads its repository's;
    /// a held-back finding posted by hand is written with the post.
    #[test]
    fn the_rules_are_kept_per_repository_and_read_for_its_reviews() {
        let Ok(url) = std::env::var("REVIEWER_TEST_DATABASE_URL") else { return };
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let pool = PgPool::connect(&url).await.unwrap();
            let mut migrator = sqlx::migrate::Migrator::with_migrations(super::super::MIGRATIONS.iter().cloned().collect());
            migrator.set_ignore_missing(true);
            migrator.run(&pool).await.unwrap();
            let id = Uuid::new_v4();
            let row = insert_repository(&pool, id, &format!("test/{id}")).await.unwrap().unwrap();
            assert_eq!(row.rules.0, ReviewRules::default());
            let Queued::Inserted(review) = insert_pull(&pool, Uuid::new_v4(), &queued(id, 1, &sha('a'), false)).await.unwrap() else { panic!("not queued") };
            assert_eq!(rules_of_review(&pool, review.id).await.unwrap(), Some(ReviewRules::default()));
            set_rules(&pool, id, &CheckedRules { base_branches: Some(vec!["main".into(), "release/*".into()]), min_severity: Some(Some(Severity::Major)), ..CheckedRules::default() }).await.unwrap();
            set_rules(&pool, id, &CheckedRules { skip_bots: Some(true), ignore_paths: Some(vec!["dist/**".into()]), fail_check_at: Some(Some(Severity::Critical)), summary: Some(true), one_click_fixes: Some(false), answer_replies: Some(true), max_cost: Some(Some(0.25)), max_input_tokens: Some(Some(0)), ..CheckedRules::default() }).await.unwrap();
            let want = ReviewRules { base_branches: vec!["main".into(), "release/*".into()], skip_drafts: true, skip_bots: true, ignore_paths: vec!["dist/**".into()], min_severity: Some(Severity::Major), fail_check_at: Some(Severity::Critical), summary: true, one_click_fixes: false, answer_replies: true, max_cost: Some(0.25), max_input_tokens: Some(0) };
            assert_eq!(rules_of_review(&pool, review.id).await.unwrap(), Some(want.clone()));
            assert_eq!(repositories(&pool).await.unwrap().into_iter().find(|r| r.id == id).unwrap().rules.0, want);
            set_rules(&pool, id, &CheckedRules { min_severity: Some(None), base_branches: Some(vec![]), ..CheckedRules::default() }).await.unwrap();
            assert_eq!(get_repository(&pool, id).await.unwrap().unwrap().rules.0, ReviewRules { min_severity: None, base_branches: vec![], ..want });
            // All or none: rules the database refuses take the other settings back too.
            let before = get_repository(&pool, id).await.unwrap().unwrap();
            let settings = RepositorySettings { auto_review: Some(!before.auto_review), auto_post: Some(!before.auto_post), review_new_commits: Some(!before.review_new_commits), ..Default::default() };
            let refused = CheckedRules { base_branches: Some(vec!["x".into(); 101]), ..CheckedRules::default() };
            assert!(update_settings(&pool, id, &settings, Some(&refused)).await.is_err());
            let flags = |r: &RepositoryRow| (r.auto_review, r.auto_post, r.review_new_commits);
            assert_eq!(flags(&get_repository(&pool, id).await.unwrap().unwrap()), flags(&before));
            update_settings(&pool, id, &settings, Some(&CheckedRules { skip_drafts: Some(false), ..CheckedRules::default() })).await.unwrap();
            let after = get_repository(&pool, id).await.unwrap().unwrap();
            assert_eq!((flags(&after), after.rules.0.skip_drafts), ((!before.auto_review, !before.auto_post, !before.review_new_commits), false));
            // The database refuses a severity there is not.
            assert!(sqlx::query("UPDATE repositories SET fail_check_at = 'info' WHERE id = $1").bind(id).execute(&pool).await.is_err());
            assert!(sqlx::query("UPDATE repositories SET min_severity = 'blocker' WHERE id = $1").bind(id).execute(&pool).await.is_err());
            finish_at(&pool, review.id, &sha('a')).await;
            let held = [HeldFinding { finding_id: "f-1".into(), reason: crate::shared::types::HeldBack::BelowSeverity { minimum: Severity::Critical }, posted_by_hand: true }];
            assert!(set_posted(&pool, review.id, "https://x/1", Some("Said."), Some(&held)).await.unwrap());
            assert!(!set_posted(&pool, review.id, "https://x/2", None, None).await.unwrap());
            let stored = get(&pool, review.id).await.unwrap().unwrap();
            // The second post changed nothing.
            assert_eq!((stored.post_note.as_deref(), stored.posted_url.as_deref()), (Some("Said."), Some("https://x/1")));
            assert_eq!(stored.result.unwrap().0.held_back, held);
            // Of no connected repository: no rules.
            sqlx::query("DELETE FROM repositories WHERE id = $1").bind(id).execute(&pool).await.unwrap();
            assert_eq!(rules_of_review(&pool, review.id).await.unwrap(), None);
        });
    }

    /// Against a real database only when `REVIEWER_TEST_DATABASE_URL` names
    /// one: the rest of a review is queued once, only for the newest
    /// finished review at the pull request's head, and the Settings page's
    /// ceilings are kept, set and taken back one by one.
    #[test]
    fn the_rest_is_queued_once_and_the_ceilings_change_one_by_one() {
        let Ok(url) = std::env::var("REVIEWER_TEST_DATABASE_URL") else { return };
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let pool = PgPool::connect(&url).await.unwrap();
            let mut migrator = sqlx::migrate::Migrator::with_migrations(super::super::MIGRATIONS.iter().cloned().collect());
            migrator.set_ignore_missing(true);
            migrator.run(&pool).await.unwrap();
            let id = Uuid::new_v4();
            insert_repository(&pool, id, &format!("test/{id}")).await.unwrap().unwrap();
            let Queued::Inserted(cut) = insert_pull(&pool, Uuid::new_v4(), &queued(id, 1, &sha('a'), false)).await.unwrap() else { panic!("not queued") };
            finish_at(&pool, cut.id, &sha('a')).await;
            assert_eq!(newest_done(&pool, id, 1).await.unwrap(), (Some(cut.id), false));
            let rest = |head: char| QueuedPull { rest_of: Some(cut.id), ..queued(id, 1, &sha(head), false) };
            // The pull request moved on: refused.
            assert!(matches!(insert_pull(&pool, Uuid::new_v4(), &rest('b')).await.unwrap(), Queued::NothingNew(_)));
            // Two at once: one is queued, following the cut review at its own head.
            let again = rest('a');
            let (one, two) = tokio::join!(insert_pull(&pool, Uuid::new_v4(), &again), insert_pull(&pool, Uuid::new_v4(), &again));
            let queued_now: Vec<ReviewRow> = [one.unwrap(), two.unwrap()].into_iter().filter_map(|q| if let Queued::Inserted(r) = q { Some(*r) } else { None }).collect();
            assert_eq!(queued_now.len(), 1);
            let r = &queued_now[0];
            assert_eq!((r.rest, r.follows, r.since_sha.clone()), (true, Some(cut.id), Some(sha('a'))));
            assert_eq!(newest_done(&pool, id, 1).await.unwrap(), (Some(cut.id), true));
            // Done, it is the newest: the first one's rest is not reviewed again.
            finish_at(&pool, r.id, &sha('a')).await;
            assert!(matches!(insert_pull(&pool, Uuid::new_v4(), &rest('a')).await.unwrap(), Queued::NothingNew(_)));
            // The list's form of a cut review, without its long list of files taken, still reads.
            let of_cut = serde_json::json!({"limit": {"usd": 0.5}, "used": 0.4, "files": 2, "reviewed": 1, "taken": [{"file": "a.rs", "why": "code"}], "left_out": [{"file": "b.md", "why": "documentation"}], "unchecked": 0});
            sqlx::query("UPDATE reviews SET result = result || jsonb_build_object('cut', $2::jsonb) WHERE id = $1").bind(cut.id).bind(of_cut).execute(&pool).await.unwrap();
            let list = reviews_of_pulls(&pool, id, &[1]).await.unwrap();
            assert!(list.iter().any(|v| v.rest) && list.iter().any(|v| v.id == cut.id && v.result.as_ref().unwrap().0.not_yet_reviewed().len() == 1));

            // In one transaction taken back, so no other test sees it.
            let mut tx = pool.begin().await.unwrap();
            set_ceiling(&mut tx, Some(Some(0.5)), Some(Some(0))).await.unwrap();
            assert_eq!(ceiling(&mut *tx).await.unwrap(), Ceiling { max_cost: Some(0.5), max_input_tokens: Some(0) });
            set_ceiling(&mut tx, None, Some(None)).await.unwrap();
            assert_eq!(ceiling(&mut *tx).await.unwrap(), Ceiling { max_cost: Some(0.5), max_input_tokens: None });
            tx.rollback().await.unwrap();
            sqlx::query("DELETE FROM repositories WHERE id = $1").bind(id).execute(&pool).await.unwrap();
        });
    }

    /// 1012 came to main after 1013, and 1014 after 1018: a database that ran
    /// the later ones gets it all the same, keeps its rows, and ends like a
    /// fresh one.
    #[test]
    fn a_database_that_ran_a_later_migration_still_gets_an_earlier_one() {
        use sqlx::migrate::Migrator;
        let Ok(url) = std::env::var("REVIEWER_TEST_DATABASE_URL") else { return };
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            for (late, last) in [(1012, 1013), (1014, 1018)] {
                let schema = format!("order_{}", Uuid::new_v4().simple());
                let options: sqlx::postgres::PgConnectOptions = url.parse().unwrap();
                let pool = PgPool::connect_with(options.options([("search_path", &schema)])).await.unwrap();
                let run = |sql: &str| { let (pool, sql) = (pool.clone(), sql.to_string()); async move { sqlx::query(sqlx::AssertSqlSafe(sql)).execute(&pool).await.unwrap() } };
                let shape = || sqlx::query_scalar::<_, String>("SELECT concat_ws(' ', table_name, column_name, data_type, is_nullable, column_default) FROM information_schema.columns WHERE table_schema = current_schema() ORDER BY 1").fetch_all(&pool);
                let all: Vec<_> = super::super::MIGRATIONS.iter().cloned().collect();
                let before: Vec<_> = all.iter().filter(|m| m.version != late).cloned().collect();
                assert_eq!((before.len() + 1, before.iter().any(|m| m.version == last)), (all.len(), true));

                run(&format!("CREATE SCHEMA {schema}")).await;
                Migrator::with_migrations(all.clone()).run(&pool).await.unwrap();
                let fresh = shape().await.unwrap();
                run(&format!("DROP SCHEMA {schema} CASCADE")).await;

                run(&format!("CREATE SCHEMA {schema}")).await;
                Migrator::with_migrations(before).run(&pool).await.unwrap();
                assert_eq!((limits(&pool, "claude-cli").await.is_err(), ceiling(&pool).await.is_err()), (late == 1012, late == 1014));
                // By hand: the code reads columns that are not there yet.
                sqlx::query("INSERT INTO repositories (id, full_name) VALUES ($1, 'o/r')").bind(Uuid::new_v4()).execute(&pool).await.unwrap();
                // Twice: the second start has nothing to do.
                Migrator::with_migrations(all.clone()).run(&pool).await.unwrap();
                Migrator::with_migrations(all).run(&pool).await.unwrap();
                let (hold_at, reading) = limits(&pool, "claude-cli").await.unwrap();
                let (later, kept) = (shape().await.unwrap(), repository_named(&pool, "o/r").await.unwrap().is_some());
                run(&format!("DROP SCHEMA {schema} CASCADE")).await;
                assert!(hold_at.is_none() && reading.unwrap().is_none() && kept, "{late}");
                assert_eq!(later, fresh, "{late}");
            }
        });
    }
}
