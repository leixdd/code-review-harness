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
    pub made_by: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

macro_rules! columns {
    () => {
        "id, repository, title, comment, file, severity, tool, owasp, cwe, reason, scope, enabled, review_id, finding_id, made_by, created_at, updated_at"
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

/// The findings of these reviews that were turned down: review, finding,
/// learning, who, when. A learning switched off still says that; one
/// removed says nothing any more.
pub async fn dismissals(pool: &PgPool, reviews: &[Uuid]) -> sqlx::Result<Vec<(Uuid, String, Uuid, Option<String>, DateTime<Utc>)>> {
    sqlx::query_as("SELECT review_id, finding_id, id, made_by, created_at FROM learnings WHERE review_id = ANY($1) AND finding_id IS NOT NULL").bind(reviews).fetch_all(pool).await
}

/// Those of a repository that are switched on, as a run reads them.
pub async fn in_force(pool: &PgPool, repository: &str) -> sqlx::Result<Vec<Row>> {
    let sql = concat!("SELECT ", columns!(), " FROM learnings WHERE lower(repository) = lower($1) AND enabled ORDER BY created_at DESC, id LIMIT $2");
    sqlx::query_as(sql).bind(repository).bind(MAX_PER_REPOSITORY).fetch_all(pool).await
}

pub async fn one(pool: &PgPool, id: Uuid) -> sqlx::Result<Option<Row>> {
    sqlx::query_as(concat!("SELECT ", columns!(), " FROM learnings WHERE id = $1")).bind(id).fetch_optional(pool).await
}

/// What became of a new learning.
pub enum Added {
    Made(Box<Row>),
    /// That finding was turned down already.
    Already,
    /// The repository has `MAX_PER_REPOSITORY`.
    Full,
}

/// Adds one, unless the repository is full. Adding to one repository is one
/// at a time (a lock on its name for the transaction), so the limit holds
/// for requests that arrive together.
pub async fn add(pool: &PgPool, n: &New, by: Option<&str>) -> sqlx::Result<Added> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('learnings:' || lower($1), 0))").bind(&n.repository).execute(&mut *tx).await?;
    if let Some((review, finding)) = &n.from {
        let there: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM learnings WHERE review_id = $1 AND finding_id = $2)").bind(review).bind(finding).fetch_one(&mut *tx).await?;
        if there {
            return Ok(Added::Already);
        }
    }
    let has: i64 = sqlx::query_scalar("SELECT count(*) FROM learnings WHERE lower(repository) = lower($1)").bind(&n.repository).fetch_one(&mut *tx).await?;
    if has >= MAX_PER_REPOSITORY {
        return Ok(Added::Full);
    }
    let sql = concat!(
        "INSERT INTO learnings (id, repository, title, comment, file, severity, tool, owasp, cwe, reason, scope, review_id, finding_id, made_by)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)
         ON CONFLICT (review_id, finding_id) DO NOTHING RETURNING ",
        columns!()
    );
    let row: Option<Row> = sqlx::query_as(sql)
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
        .bind(by)
        .fetch_optional(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(row.map_or(Added::Already, |r| Added::Made(Box::new(r))))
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
