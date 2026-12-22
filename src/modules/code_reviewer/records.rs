//! What the code reviewer offers other modules, handed over by the shell:
//! each finished review as a `pipeline::record::ReviewRecord` (read from
//! its row; nothing new is stored), and the queue as it is now. Read only.

use super::model::{actual_usd, StoredRequest};
use crate::pipeline::record::{self, ReviewRecord, Row};
use crate::platform::prompts::PromptsUsed;
use crate::platform::usage::Usage;
use crate::shared::types::{Finding, Review};
use chrono::{DateTime, Utc};
use sqlx::types::Json;
use sqlx::PgPool;
use uuid::Uuid;

/// The most records one call reads (the newest first are kept).
pub const MAX_RECORDS: i64 = 10_000;

#[derive(sqlx::FromRow)]
struct RecordRow {
    id: Uuid,
    status: String,
    request: Json<StoredRequest>,
    result: Option<Json<Review>>,
    usage: Option<Json<Usage>>,
    prompts: Option<Json<PromptsUsed>>,
    created_at: DateTime<Utc>,
    started_at: Option<DateTime<Utc>>,
    finished_at: Option<DateTime<Utc>>,
    trigger: String,
    follows: Option<Uuid>,
    head_sha: Option<String>,
    posted_at: Option<DateTime<Utc>>,
    posted_url: Option<String>,
    withdrawn: Vec<String>,
}

macro_rules! record_columns {
    () => {
        "id, status, request, result, usage, prompts, created_at, started_at, finished_at, trigger, follows, head_sha, posted_at, posted_url, ARRAY(SELECT w.finding_id FROM withdrawals w WHERE w.review_id = reviews.id AND w.found_again_in IS NULL) AS withdrawn"
    };
}

fn to_record(r: RecordRow) -> ReviewRecord {
    let req = r.request.0;
    let usage = r.usage.map(|j| j.0);
    let (source, repository, pull_number) = match (&req.pull_repo, req.pull_number) {
        (Some(repo), Some(n)) => ("pull", Some(repo.clone()), Some(n)),
        _ if req.repo.is_some() => ("checkout", req.repo.clone(), None),
        _ => ("pasted", None, None),
    };
    let row = Row {
        id: r.id,
        status: r.status,
        created_at: r.created_at,
        started_at: r.started_at,
        finished_at: r.finished_at,
        source: source.into(),
        repository,
        pull_number,
        trigger: r.trigger,
        cost_usd: usage.as_ref().and_then(actual_usd),
        follows: r.follows,
        head_sha: r.head_sha,
        posted_at: r.posted_at,
        posted_url: r.posted_url,
    };
    let mut record = record::record(row, r.result.as_ref().map(|j| &j.0), usage.as_ref(), r.prompts.as_ref().map(|j| &j.0));
    for f in &mut record.findings {
        f.withdrawn = r.withdrawn.contains(&f.id);
    }
    record
}

/// The reviews that finished (done or failed) at or after `since`, oldest
/// first; at most `MAX_RECORDS` (the newest), and whether more were left out.
pub async fn finished_since(pool: &PgPool, since: DateTime<Utc>) -> sqlx::Result<(Vec<ReviewRecord>, bool)> {
    finished_between_at_most(pool, since, None, MAX_RECORDS).await
}

/// The reviews that finished at or after `since` and, when `until` is
/// given, at or before it; oldest first; at most `MAX_RECORDS` (the newest
/// of them), and whether more were left out. A caller that needs them all
/// asks again with `until` at the oldest one it got (the rows at that
/// moment come again; tell them apart by id).
pub async fn finished_between(pool: &PgPool, since: DateTime<Utc>, until: Option<DateTime<Utc>>) -> sqlx::Result<(Vec<ReviewRecord>, bool)> {
    finished_between_at_most(pool, since, until, MAX_RECORDS).await
}

/// `finished_between` with its limit given (tests use a small one).
async fn finished_between_at_most(pool: &PgPool, since: DateTime<Utc>, until: Option<DateTime<Utc>>, limit: i64) -> sqlx::Result<(Vec<ReviewRecord>, bool)> {
    // The newest `limit + 1`, newest first: one more than kept says whether
    // some were left out; the extra one is the oldest of them.
    let sql = concat!(
        "SELECT ",
        record_columns!(),
        " FROM reviews WHERE status IN ('done', 'failed') AND finished_at >= $1 AND ($3::timestamptz IS NULL OR finished_at <= $3)",
        " ORDER BY finished_at DESC, id LIMIT $2"
    );
    let mut rows: Vec<RecordRow> = sqlx::query_as(sql).bind(since).bind(limit + 1).bind(until).fetch_all(pool).await?;
    let more = rows.len() as i64 > limit;
    rows.truncate(limit.max(0) as usize);
    rows.reverse();
    Ok((rows.into_iter().map(to_record).collect(), more))
}

/// One review's record, when it has finished.
pub async fn finished_one(pool: &PgPool, id: Uuid) -> sqlx::Result<Option<ReviewRecord>> {
    let sql = concat!("SELECT ", record_columns!(), " FROM reviews WHERE id = $1 AND status IN ('done', 'failed')");
    Ok(sqlx::query_as::<_, RecordRow>(sql).bind(id).fetch_optional(pool).await?.map(to_record))
}

/// The finished reviews (done or failed) of these pull requests
/// (`owner/name` in any case, number), oldest first (ties by id); at most
/// `MAX_RECORDS` (the newest), and whether more were left out. One query
/// for all of them, on the index of migration 1008.
pub async fn finished_of_pulls(pool: &PgPool, pulls: &[(String, u64)]) -> sqlx::Result<(Vec<ReviewRecord>, bool)> {
    if pulls.is_empty() {
        return Ok((Vec::new(), false));
    }
    let repos: Vec<String> = pulls.iter().map(|(r, _)| r.to_lowercase()).collect();
    let numbers: Vec<String> = pulls.iter().map(|(_, n)| n.to_string()).collect();
    // The expressions are the index's, so it is used.
    let sql = concat!(
        "SELECT ",
        record_columns!(),
        " FROM reviews WHERE status IN ('done', 'failed') AND (lower(request->>'pull_repo'), request->>'pull_number') IN (SELECT * FROM unnest($1::text[], $2::text[]))",
        " ORDER BY finished_at DESC NULLS LAST, id DESC LIMIT $3"
    );
    let mut rows: Vec<RecordRow> = sqlx::query_as(sql).bind(repos).bind(numbers).bind(MAX_RECORDS + 1).fetch_all(pool).await?;
    let more = rows.len() as i64 > MAX_RECORDS;
    rows.truncate(MAX_RECORDS as usize);
    rows.reverse();
    Ok((rows.into_iter().map(to_record).collect(), more))
}

/// A done review's pull request repository (`None` when it was not of one)
/// and the finding of that id (`None` when it has none); `None` when there
/// is no such done review. For the learnings module, through the shell.
pub async fn finding_of(pool: &PgPool, review: Uuid, finding: &str) -> sqlx::Result<Option<(Option<String>, Option<Finding>)>> {
    let row: Option<(Json<StoredRequest>, Json<Review>)> = sqlx::query_as("SELECT request, result FROM reviews WHERE id = $1 AND status = 'done' AND result IS NOT NULL").bind(review).fetch_optional(pool).await?;
    Ok(row.map(|(request, result)| (request.0.pull_repo, result.0.findings.into_iter().find(|f| f.id == finding))))
}

/// What one learning did in the finished reviews.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct LearningUse {
    pub learning: String,
    pub held_back: i64,
    pub labelled: i64,
    pub last_at: DateTime<Utc>,
    pub last_review: Uuid,
}

/// What each learning did in the done reviews of these repositories' pull
/// requests (lower case, on the index of migration 1008), added up from
/// what each review recorded: `Review::learnings`, and of those the ones in
/// `Review::held_back` (posted by hand since or not). Nothing is stored for it.
pub async fn learnings_applied(pool: &PgPool, repositories: &[String]) -> sqlx::Result<Vec<LearningUse>> {
    sqlx::query_as(
        "SELECT m->>'learning' AS learning,
                count(*) FILTER (WHERE d.held) AS held_back,
                count(*) FILTER (WHERE NOT d.held) AS labelled,
                max(r.finished_at) AS last_at,
                (array_agg(r.id ORDER BY r.finished_at DESC, r.id))[1] AS last_review
         FROM reviews r, jsonb_array_elements(r.result->'learnings'->'matches') m,
              LATERAL (SELECT COALESCE(r.result->'held_back', '[]') @> jsonb_build_array(jsonb_build_object('finding_id', m->'finding_id', 'reason', jsonb_build_object('kind', 'dismissed'))) AS held) d
         WHERE r.status = 'done' AND r.finished_at IS NOT NULL AND lower(r.request->>'pull_repo') = ANY($1)
         GROUP BY 1",
    )
    .bind(repositories)
    .fetch_all(pool)
    .await
}

/// The queue now: (queued, running, the limit on reviews running at once,
/// seconds the oldest queued review has waited).
pub async fn queue_now(pool: &PgPool) -> sqlx::Result<(i64, i64, i32, Option<f64>)> {
    sqlx::query_as(
        "SELECT count(*) FILTER (WHERE status = 'queued'),
                count(*) FILTER (WHERE status = 'running'),
                (SELECT max_concurrent_reviews FROM settings WHERE id),
                EXTRACT(EPOCH FROM clock_timestamp() - min(created_at) FILTER (WHERE status = 'queued'))::float8
         FROM reviews WHERE status IN ('queued', 'running')",
    )
    .fetch_one(pool)
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(request: StoredRequest) -> RecordRow {
        RecordRow { id: Uuid::nil(), withdrawn: vec![], status: "failed".into(), request: Json(request), result: None, usage: None, prompts: None, created_at: Utc::now(), started_at: None, finished_at: Some(Utc::now()), trigger: "manual".into(), follows: None, head_sha: None, posted_at: None, posted_url: None }
    }

    #[test]
    fn the_source_is_read_from_the_stored_request() {
        let pull = StoredRequest { pull_repo: Some("o/n".into()), pull_number: Some(4), ..StoredRequest::default() };
        let r = to_record(row(pull));
        assert_eq!((r.source.as_str(), r.repository.as_deref(), r.pull_number), ("pull", Some("o/n"), Some(4)));
        let checkout = StoredRequest { repo: Some("shop".into()), base: Some("main".into()), ..StoredRequest::default() };
        let r = to_record(row(checkout));
        assert_eq!((r.source.as_str(), r.repository.as_deref(), r.pull_number), ("checkout", Some("shop"), None));
        let pasted = StoredRequest { diff_file: Some("x.diff".into()), ..StoredRequest::default() };
        let r = to_record(row(pasted));
        assert_eq!((r.source.as_str(), r.repository), ("pasted", None));
        // A failed review with nothing stored: no cost, no outcome.
        assert_eq!((r.cost_usd, r.outcome), (None, None));
    }

    /// Against a real database only when `REVIEWER_TEST_DATABASE_URL` names
    /// one (a scratch database: the module's migrations are run on it).
    #[test]
    fn the_newest_are_kept_and_more_is_said_and_the_queue_is_counted() {
        let Ok(url) = std::env::var("REVIEWER_TEST_DATABASE_URL") else { return };
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let pool = PgPool::connect(&url).await.unwrap();
            let mut migrator = sqlx::migrate::Migrator::with_migrations(super::super::MIGRATIONS.iter().cloned().collect());
            migrator.set_ignore_missing(true);
            migrator.run(&pool).await.unwrap();
            // Far in the future, so no other row is in the window.
            let base = DateTime::parse_from_rfc3339("2999-01-01T00:00:00Z").unwrap().with_timezone(&Utc);
            sqlx::query("DELETE FROM reviews WHERE finished_at >= $1").bind(base).execute(&pool).await.unwrap();
            let request = serde_json::json!({"repo": "records-test", "base": "main", "head": null, "diff_file": null, "guidelines": null, "checks": true});
            let mut ids = Vec::new();
            for n in 0..3 {
                let id = Uuid::new_v4();
                sqlx::query("INSERT INTO reviews (id, status, request, error, finished_at) VALUES ($1, 'failed', $2, 'x', $3)")
                    .bind(id)
                    .bind(&request)
                    .bind(base + chrono::Duration::minutes(n))
                    .execute(&pool)
                    .await
                    .unwrap();
                ids.push(id);
            }
            let (two, more) = finished_between_at_most(&pool, base, None, 2).await.unwrap();
            // The newest two, oldest first; the oldest left out and said.
            assert_eq!((two.iter().map(|r| r.id).collect::<Vec<_>>(), more), (vec![ids[1], ids[2]], true));
            let (all, more) = finished_between_at_most(&pool, base, None, 3).await.unwrap();
            assert_eq!((all.len(), more, all[0].id), (3, false, ids[0]));
            // With an upper bound (inclusive): the two oldest.
            let (early, more) = finished_between_at_most(&pool, base, Some(base + chrono::Duration::minutes(1)), 3).await.unwrap();
            assert_eq!((early.iter().map(|r| r.id).collect::<Vec<_>>(), more), (vec![ids[0], ids[1]], false));
            assert_eq!(finished_one(&pool, ids[0]).await.unwrap().map(|r| r.source), Some("checkout".to_string()));
            // One pull request's reviews, oldest first; another's left out.
            let pull = |n: u64| serde_json::json!({"repo": null, "base": null, "head": null, "diff_file": null, "guidelines": null, "checks": true, "pull_repo": "O/Records-Test", "pull_number": n});
            let (p1, p2, other) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
            for (id, n, m) in [(p1, 4, 10), (p2, 4, 11), (other, 41, 12)] {
                sqlx::query("INSERT INTO reviews (id, status, request, error, finished_at) VALUES ($1, 'failed', $2, 'x', $3)").bind(id).bind(pull(n)).bind(base + chrono::Duration::minutes(m)).execute(&pool).await.unwrap();
                ids.push(id);
            }
            let (of, more) = finished_of_pulls(&pool, &[("o/records-test".to_string(), 4)]).await.unwrap();
            assert_eq!((of.iter().map(|r| r.id).collect::<Vec<_>>(), more), (vec![p1, p2], false));
            let (both, _) = finished_of_pulls(&pool, &[("o/records-test".to_string(), 4), ("O/RECORDS-TEST".to_string(), 41)]).await.unwrap();
            assert_eq!(both.iter().map(|r| r.id).collect::<Vec<_>>(), [p1, p2, other]);
            assert!(finished_of_pulls(&pool, &[]).await.unwrap().0.is_empty());
            // The same moment: oldest first means ties by id, ascending.
            sqlx::query("UPDATE reviews SET finished_at = $2 WHERE id = ANY($1)").bind(vec![p1, p2]).bind(base + chrono::Duration::minutes(10)).execute(&pool).await.unwrap();
            let (tied, _) = finished_of_pulls(&pool, &[("o/records-test".to_string(), 4)]).await.unwrap();
            let mut want = vec![p1, p2];
            want.sort();
            assert_eq!(tied.iter().map(|r| r.id).collect::<Vec<_>>(), want);
            // The index is there for the query.
            let plan: Vec<String> = sqlx::query_scalar("SELECT indexdef FROM pg_indexes WHERE indexname = 'reviews_finished_pull' AND schemaname = current_schema()").fetch_all(&pool).await.unwrap();
            assert_eq!(plan.len(), 1);
            let (queued, running, limit, _) = queue_now(&pool).await.unwrap();
            assert!(queued >= 0 && running >= 0 && (1..=16).contains(&limit));
            sqlx::query("DELETE FROM reviews WHERE id = ANY($1)").bind(&ids).execute(&pool).await.unwrap();
        });
    }
}
