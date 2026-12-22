//! The learnings module's queries: the `learnings` table, which it owns.

use super::model::New;
use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Row {
    pub id: Uuid,
    pub repository: String,
    pub title: String,
    pub comment: String,
    pub file: String,
    pub severity: Option<String>,
    pub tool: Option<String>,
    pub owasp: Option<String>,
    pub cwe: Option<String>,
    pub reason: String,
    pub scope: String,
    pub enabled: bool,
    pub review_id: Option<Uuid>,
    pub finding_id: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

macro_rules! columns {
    () => {
        "id, repository, title, comment, file, severity, tool, owasp, cwe, reason, scope, enabled, review_id, finding_id, created_at, updated_at"
    };
}

/// The most rows one read answers; a repository holds at most
/// `MAX_PER_REPOSITORY`.
const MAX_ROWS: i64 = 5_000;
pub const MAX_PER_REPOSITORY: i64 = 500;

/// The learnings of a repository and of a review (either: all), newest first.
pub async fn list(pool: &PgPool, repository: Option<&str>, review: Option<Uuid>) -> sqlx::Result<Vec<Row>> {
    let sql = concat!(
        "SELECT ",
        columns!(),
        " FROM learnings WHERE ($1::text IS NULL OR lower(repository) = lower($1)) AND ($2::uuid IS NULL OR review_id = $2) ORDER BY created_at DESC, id LIMIT $3"
    );
    sqlx::query_as(sql).bind(repository).bind(review).bind(MAX_ROWS).fetch_all(pool).await
}

/// Those of a repository that are switched on, as a run reads them.
pub async fn in_force(pool: &PgPool, repository: &str) -> sqlx::Result<Vec<Row>> {
    let sql = concat!("SELECT ", columns!(), " FROM learnings WHERE lower(repository) = lower($1) AND enabled ORDER BY created_at DESC, id LIMIT $2");
    sqlx::query_as(sql).bind(repository).bind(MAX_PER_REPOSITORY).fetch_all(pool).await
}

pub async fn one(pool: &PgPool, id: Uuid) -> sqlx::Result<Option<Row>> {
    sqlx::query_as(concat!("SELECT ", columns!(), " FROM learnings WHERE id = $1")).bind(id).fetch_optional(pool).await
}

pub async fn count(pool: &PgPool, repository: &str) -> sqlx::Result<i64> {
    sqlx::query_scalar("SELECT count(*) FROM learnings WHERE lower(repository) = lower($1)").bind(repository).fetch_one(pool).await
}

/// `None`: that finding was turned down already.
pub async fn add(pool: &PgPool, n: &New) -> sqlx::Result<Option<Row>> {
    let sql = concat!(
        "INSERT INTO learnings (id, repository, title, comment, file, severity, tool, owasp, cwe, reason, scope, review_id, finding_id)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)
         ON CONFLICT (review_id, finding_id) DO NOTHING RETURNING ",
        columns!()
    );
    sqlx::query_as(sql)
        .bind(Uuid::new_v4())
        .bind(&n.repository)
        .bind(&n.title)
        .bind(&n.comment)
        .bind(&n.file)
        .bind(&n.severity)
        .bind(&n.tool)
        .bind(&n.owasp)
        .bind(&n.cwe)
        .bind(&n.reason)
        .bind(&n.scope)
        .bind(n.from.as_ref().map(|f| f.0))
        .bind(n.from.as_ref().map(|f| &f.1))
        .fetch_optional(pool)
        .await
}

/// Changes what is given; `None`: no such learning.
pub async fn change(pool: &PgPool, id: Uuid, reason: Option<&str>, scope: Option<&str>, enabled: Option<bool>) -> sqlx::Result<Option<Row>> {
    let sql = concat!(
        "UPDATE learnings SET reason = coalesce($2, reason), scope = coalesce($3, scope), enabled = coalesce($4, enabled), updated_at = now() WHERE id = $1 RETURNING ",
        columns!()
    );
    sqlx::query_as(sql).bind(id).bind(reason).bind(scope).bind(enabled).fetch_optional(pool).await
}

/// The removed learning's repository; `None`: there was none to remove.
pub async fn remove(pool: &PgPool, id: Uuid) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar("DELETE FROM learnings WHERE id = $1 RETURNING repository").bind(id).fetch_optional(pool).await
}
