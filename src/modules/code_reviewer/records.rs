//! What the code reviewer offers other modules, handed over by the shell:
//! each finished review as a `pipeline::record::ReviewRecord` (read from
//! its row; nothing new is stored), and the queue as it is now. Read only.

use super::model::{actual_usd, StoredRequest};
use crate::pipeline::record::{self, ReviewRecord, Row};
use crate::platform::prompts::PromptsUsed;
use crate::platform::usage::Usage;
use crate::shared::types::Review;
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
}

macro_rules! record_columns {
    () => {
        "id, status, request, result, usage, prompts, created_at, started_at, finished_at, trigger"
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
    };
    record::record(row, r.result.as_ref().map(|j| &j.0), usage.as_ref(), r.prompts.as_ref().map(|j| &j.0))
}

/// The reviews that finished (done or failed) at or after `since`, oldest
/// first; at most `MAX_RECORDS` (the newest), and whether more were left out.
pub async fn finished_since(pool: &PgPool, since: DateTime<Utc>) -> sqlx::Result<(Vec<ReviewRecord>, bool)> {
    let sql = concat!(
        "SELECT * FROM (SELECT ",
        record_columns!(),
        " FROM reviews WHERE status IN ('done', 'failed') AND finished_at >= $1 ORDER BY finished_at DESC LIMIT $2) r ORDER BY finished_at"
    );
    let rows: Vec<RecordRow> = sqlx::query_as(sql).bind(since).bind(MAX_RECORDS + 1).fetch_all(pool).await?;
    let more = rows.len() as i64 > MAX_RECORDS;
    let skip = if more { 1 } else { 0 };
    Ok((rows.into_iter().skip(skip).map(to_record).collect(), more))
}

/// One review's record, when it has finished.
pub async fn finished_one(pool: &PgPool, id: Uuid) -> sqlx::Result<Option<ReviewRecord>> {
    let sql = concat!("SELECT ", record_columns!(), " FROM reviews WHERE id = $1 AND status IN ('done', 'failed')");
    Ok(sqlx::query_as::<_, RecordRow>(sql).bind(id).fetch_optional(pool).await?.map(to_record))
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
