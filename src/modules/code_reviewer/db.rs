//! The code reviewer's queries: the `reviews` table, which it owns.

use super::model::{Progress, StoredRequest};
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
}

macro_rules! columns {
    () => {
        "id, status, stage, progress, request, result, usage, prompts, error, created_at, started_at, finished_at"
    };
}

pub async fn insert(pool: &PgPool, id: Uuid, request: &StoredRequest) -> sqlx::Result<ReviewRow> {
    sqlx::query_as(concat!("INSERT INTO reviews (id, request) VALUES ($1, $2) RETURNING ", columns!())).bind(id).bind(Json(request)).fetch_one(pool).await
}

pub async fn get(pool: &PgPool, id: Uuid) -> sqlx::Result<Option<ReviewRow>> {
    sqlx::query_as(concat!("SELECT ", columns!(), " FROM reviews WHERE id = $1")).bind(id).fetch_optional(pool).await
}

pub async fn newest(pool: &PgPool, limit: i64) -> sqlx::Result<Vec<ReviewRow>> {
    sqlx::query_as(concat!("SELECT ", columns!(), " FROM reviews ORDER BY created_at DESC LIMIT $1")).bind(limit).fetch_all(pool).await
}

/// Takes the oldest queued review and marks it `running`. Concurrent
/// workers skip rows another has locked, so each is claimed once.
pub async fn claim(pool: &PgPool) -> sqlx::Result<Option<ReviewRow>> {
    sqlx::query_as(concat!(
        "UPDATE reviews SET status = 'running', started_at = now(), stage = NULL, progress = NULL, error = NULL
         WHERE id = (SELECT id FROM reviews WHERE status = 'queued' ORDER BY created_at LIMIT 1 FOR UPDATE SKIP LOCKED)
         RETURNING ",
        columns!()
    ))
    .fetch_optional(pool)
    .await
}

pub async fn set_stage(pool: &PgPool, id: Uuid, stage: &str) -> sqlx::Result<()> {
    sqlx::query("UPDATE reviews SET stage = $2 WHERE id = $1").bind(id).bind(stage).execute(pool).await.map(|_| ())
}

pub async fn set_progress(pool: &PgPool, id: Uuid, progress: &Progress) -> sqlx::Result<()> {
    sqlx::query("UPDATE reviews SET progress = $2 WHERE id = $1").bind(id).bind(Json(progress)).execute(pool).await.map(|_| ())
}

pub async fn finish(pool: &PgPool, id: Uuid, review: &Review, usage: &Usage, prompts: &PromptsUsed) -> sqlx::Result<()> {
    sqlx::query("UPDATE reviews SET status = 'done', stage = NULL, finished_at = now(), result = $2, usage = $3, prompts = $4 WHERE id = $1")
        .bind(id)
        .bind(Json(review))
        .bind(Json(usage))
        .bind(Json(prompts))
        .execute(pool)
        .await
        .map(|_| ())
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
