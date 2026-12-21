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

#[cfg(test)]
mod tests {
    use super::*;

    /// Against a real database only when `REVIEWER_TEST_DATABASE_URL` names
    /// one (a scratch database: the module's migrations are run on it).
    #[test]
    fn a_mark_is_set_replaced_read_and_taken_back() {
        let Ok(url) = std::env::var("REVIEWER_TEST_DATABASE_URL") else { return };
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let pool = PgPool::connect(&url).await.unwrap();
            let mut migrator = sqlx::migrate::Migrator::with_migrations(super::super::MIGRATIONS.iter().cloned().collect());
            migrator.set_ignore_missing(true);
            migrator.run(&pool).await.unwrap();
            let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
            let first = set(&pool, a, "f-1", Mark::Useful).await.unwrap();
            assert_eq!((first.mark, first.finding_id.as_str()), (Mark::Useful, "f-1"));
            // Marked again: the mark is replaced, still one row.
            let again = set(&pool, a, "f-1", Mark::Wrong).await.unwrap();
            assert!(again.mark == Mark::Wrong && again.marked_at >= first.marked_at);
            set(&pool, a, "f-2", Mark::Useful).await.unwrap();
            set(&pool, b, "f-1", Mark::Useful).await.unwrap();
            let mut got = for_reviews(&pool, &[a]).await.unwrap();
            got.sort_by(|x, y| x.finding_id.cmp(&y.finding_id));
            assert_eq!(got.iter().map(|f| (f.finding_id.as_str(), f.mark)).collect::<Vec<_>>(), [("f-1", Mark::Wrong), ("f-2", Mark::Useful)]);
            assert_eq!(for_reviews(&pool, &[a, b]).await.unwrap().len(), 3);
            assert!(for_reviews(&pool, &[]).await.unwrap().is_empty());
            // Taken back: true once, then false; a bad id is refused by the table.
            assert!(delete(&pool, a, "f-1").await.unwrap());
            assert!(!delete(&pool, a, "f-1").await.unwrap());
            assert!(set(&pool, a, "x-1", Mark::Useful).await.is_err());
            sqlx::query("DELETE FROM finding_feedback WHERE review_id = ANY($1)").bind(vec![a, b]).execute(&pool).await.unwrap();
        });
    }
}
