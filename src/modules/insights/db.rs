//! The insights module's queries: the `finding_feedback` table, which it owns.

use super::model::{Feedback, Mark};
use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

#[derive(sqlx::FromRow)]
struct Row {
    review_id: Uuid,
    finding_id: String,
    mark: String,
    marked_at: DateTime<Utc>,
}

fn to_feedback(r: Row) -> Option<Feedback> {
    Some(Feedback { review_id: r.review_id, finding_id: r.finding_id, mark: Mark::parse(&r.mark)?, marked_at: r.marked_at })
}

/// The marks on the findings of these reviews.
pub async fn for_reviews(pool: &PgPool, ids: &[Uuid]) -> sqlx::Result<Vec<Feedback>> {
    let rows: Vec<Row> = sqlx::query_as("SELECT review_id, finding_id, mark, marked_at FROM finding_feedback WHERE review_id = ANY($1)").bind(ids).fetch_all(pool).await?;
    Ok(rows.into_iter().filter_map(to_feedback).collect())
}

/// Marks a finding (the mark replaces one given before).
pub async fn set(pool: &PgPool, review_id: Uuid, finding_id: &str, mark: Mark) -> sqlx::Result<Feedback> {
    let row: Row = sqlx::query_as(
        "INSERT INTO finding_feedback (review_id, finding_id, mark) VALUES ($1, $2, $3)
         ON CONFLICT (review_id, finding_id) DO UPDATE SET mark = EXCLUDED.mark, marked_at = now()
         RETURNING review_id, finding_id, mark, marked_at",
    )
    .bind(review_id)
    .bind(finding_id)
    .bind(mark.name())
    .fetch_one(pool)
    .await?;
    Ok(Feedback { review_id: row.review_id, finding_id: row.finding_id, mark, marked_at: row.marked_at })
}

/// Takes a mark back; whether there was one.
pub async fn delete(pool: &PgPool, review_id: Uuid, finding_id: &str) -> sqlx::Result<bool> {
    Ok(sqlx::query("DELETE FROM finding_feedback WHERE review_id = $1 AND finding_id = $2").bind(review_id).bind(finding_id).execute(pool).await?.rows_affected() == 1)
}
