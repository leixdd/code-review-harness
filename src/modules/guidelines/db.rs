//! The guidelines module's queries: `guideline_defaults` and
//! `guideline_repositories`, which it owns.

use chrono::{DateTime, Utc};
use sqlx::PgPool;

/// One stored text: a default file's override or a repository's guidelines.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Stored {
    pub key: String,
    pub text: String,
    pub updated_at: DateTime<Utc>,
}

pub async fn defaults(pool: &PgPool) -> sqlx::Result<Vec<Stored>> {
    sqlx::query_as("SELECT name AS key, text, updated_at FROM guideline_defaults ORDER BY name").fetch_all(pool).await
}

pub async fn default_one(pool: &PgPool, name: &str) -> sqlx::Result<Option<Stored>> {
    sqlx::query_as("SELECT name AS key, text, updated_at FROM guideline_defaults WHERE name = $1").bind(name).fetch_optional(pool).await
}

pub async fn set_default(pool: &PgPool, name: &str, text: &str) -> sqlx::Result<Stored> {
    sqlx::query_as(
        "INSERT INTO guideline_defaults (name, text) VALUES ($1, $2)
         ON CONFLICT (name) DO UPDATE SET text = EXCLUDED.text, updated_at = now()
         RETURNING name AS key, text, updated_at",
    )
    .bind(name)
    .bind(text)
    .fetch_one(pool)
    .await
}

/// Whether there was one to remove.
pub async fn delete_default(pool: &PgPool, name: &str) -> sqlx::Result<bool> {
    Ok(sqlx::query("DELETE FROM guideline_defaults WHERE name = $1").bind(name).execute(pool).await?.rows_affected() > 0)
}

pub async fn repositories(pool: &PgPool) -> sqlx::Result<Vec<Stored>> {
    sqlx::query_as("SELECT repository AS key, text, updated_at FROM guideline_repositories ORDER BY lower(repository)").fetch_all(pool).await
}

pub async fn repository_one(pool: &PgPool, repository: &str) -> sqlx::Result<Option<Stored>> {
    sqlx::query_as("SELECT repository AS key, text, updated_at FROM guideline_repositories WHERE lower(repository) = lower($1)").bind(repository).fetch_optional(pool).await
}

pub async fn set_repository(pool: &PgPool, repository: &str, text: &str) -> sqlx::Result<Stored> {
    sqlx::query_as(
        "INSERT INTO guideline_repositories (repository, text) VALUES ($1, $2)
         ON CONFLICT ((lower(repository))) DO UPDATE SET repository = EXCLUDED.repository, text = EXCLUDED.text, updated_at = now()
         RETURNING repository AS key, text, updated_at",
    )
    .bind(repository)
    .bind(text)
    .fetch_one(pool)
    .await
}

pub async fn delete_repository(pool: &PgPool, repository: &str) -> sqlx::Result<bool> {
    Ok(sqlx::query("DELETE FROM guideline_repositories WHERE lower(repository) = lower($1)").bind(repository).execute(pool).await?.rows_affected() > 0)
}
