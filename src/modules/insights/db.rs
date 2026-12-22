//! The insights module's queries: the tables it owns (`finding_feedback`,
//! `pull_states`, `finding_reactions`, `github_reads`).

use super::model::{Feedback, Mark, Reaction};
use super::outcomes::{pull_key, PullKey, PullState};
use crate::shared::types::PullStatus;
use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

#[derive(sqlx::FromRow)]
struct Row {
    review_id: Uuid,
    finding_id: String,
    mark: String,
    marked_at: DateTime<Utc>,
    marked_by: Option<String>,
}

fn to_feedback(r: Row) -> Option<Feedback> {
    Some(Feedback { review_id: r.review_id, finding_id: r.finding_id, mark: Mark::parse(&r.mark)?, marked_at: r.marked_at, marked_by: r.marked_by })
}

/// The marks on the findings of these reviews.
pub async fn for_reviews(pool: &PgPool, ids: &[Uuid]) -> sqlx::Result<Vec<Feedback>> {
    let rows: Vec<Row> = sqlx::query_as("SELECT review_id, finding_id, mark, marked_at, marked_by FROM finding_feedback WHERE review_id = ANY($1)").bind(ids).fetch_all(pool).await?;
    Ok(rows.into_iter().filter_map(to_feedback).collect())
}

/// Marks a finding (the mark replaces one given before).
pub async fn set(pool: &PgPool, review_id: Uuid, finding_id: &str, mark: Mark, by: Option<&str>) -> sqlx::Result<Feedback> {
    let row: Row = sqlx::query_as(
        "INSERT INTO finding_feedback (review_id, finding_id, mark, marked_by) VALUES ($1, $2, $3, $4)
         ON CONFLICT (review_id, finding_id) DO UPDATE SET mark = EXCLUDED.mark, marked_at = now(), marked_by = EXCLUDED.marked_by
         RETURNING review_id, finding_id, mark, marked_at, marked_by",
    )
    .bind(review_id)
    .bind(finding_id)
    .bind(mark.name())
    .bind(by)
    .fetch_one(pool)
    .await?;
    Ok(Feedback { review_id: row.review_id, finding_id: row.finding_id, mark, marked_at: row.marked_at, marked_by: row.marked_by })
}

/// Takes a mark back; whether there was one.
pub async fn delete(pool: &PgPool, review_id: Uuid, finding_id: &str) -> sqlx::Result<bool> {
    Ok(sqlx::query("DELETE FROM finding_feedback WHERE review_id = $1 AND finding_id = $2").bind(review_id).bind(finding_id).execute(pool).await?.rows_affected() == 1)
}

#[derive(sqlx::FromRow)]
struct StateRow {
    repository: String,
    number: i64,
    state: String,
    head_sha: Option<String>,
    closed_at: Option<DateTime<Utc>>,
    checked_at: DateTime<Utc>,
}

fn to_state(r: StateRow) -> PullState {
    PullState { repository: r.repository, number: r.number.max(0) as u64, state: PullStatus::parse(&r.state), head_sha: r.head_sha, closed_at: r.closed_at, checked_at: r.checked_at }
}

/// The stored states of these pull requests (those read so far).
pub async fn pull_states(pool: &PgPool, keys: &[PullKey]) -> sqlx::Result<Vec<PullState>> {
    let repos: Vec<String> = keys.iter().map(|k| k.0.clone()).collect();
    let numbers: Vec<i64> = keys.iter().map(|k| k.1 as i64).collect();
    let rows: Vec<StateRow> = sqlx::query_as(
        "SELECT s.repository, s.number, s.state, s.head_sha, s.closed_at, s.checked_at FROM pull_states s
         JOIN unnest($1::text[], $2::bigint[]) AS k(repository, number) ON s.repository = k.repository AND s.number = k.number",
    )
    .bind(repos)
    .bind(numbers)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(to_state).collect())
}

/// Stores a pull request's state as read now; whether its state changed
/// (or it was stored the first time). Decided by one statement, so two
/// writers at once never both say it changed: the upsert writes only when
/// the state differs, and returns a row only then; the head and the time
/// read are brought up to date otherwise.
pub async fn set_pull_state(pool: &PgPool, repository: &str, number: u64, state: PullStatus, head_sha: Option<&str>, closed_at: Option<DateTime<Utc>>) -> sqlx::Result<bool> {
    let (repository, number) = pull_key(repository, number);
    let changed: Option<i32> = sqlx::query_scalar(
        "INSERT INTO pull_states (repository, number, state, head_sha, closed_at, checked_at) VALUES ($1, $2, $3, $4, $5, now())
         ON CONFLICT (repository, number) DO UPDATE SET state = EXCLUDED.state, head_sha = EXCLUDED.head_sha, closed_at = EXCLUDED.closed_at, checked_at = now()
         WHERE pull_states.state IS DISTINCT FROM EXCLUDED.state
         RETURNING 1",
    )
    .bind(&repository)
    .bind(number as i64)
    .bind(state.name())
    .bind(head_sha)
    .bind(closed_at)
    .fetch_optional(pool)
    .await?;
    if changed.is_none() {
        sqlx::query("UPDATE pull_states SET head_sha = $3, closed_at = $4, checked_at = now() WHERE repository = $1 AND number = $2")
            .bind(&repository)
            .bind(number as i64)
            .bind(head_sha)
            .bind(closed_at)
            .execute(pool)
            .await?;
    }
    Ok(changed.is_some())
}

#[derive(sqlx::FromRow)]
struct ReactionRow {
    review_id: Uuid,
    finding_id: String,
    up: i32,
    down: i32,
    read_at: DateTime<Utc>,
}

/// The reactions read on the findings of these reviews.
pub async fn reactions_for(pool: &PgPool, ids: &[Uuid]) -> sqlx::Result<Vec<Reaction>> {
    let rows: Vec<ReactionRow> = sqlx::query_as("SELECT review_id, finding_id, up, down, read_at FROM finding_reactions WHERE review_id = ANY($1)").bind(ids).fetch_all(pool).await?;
    Ok(rows.into_iter().map(|r| Reaction { review_id: r.review_id, finding_id: r.finding_id, up: r.up.max(0) as u32, down: r.down.max(0) as u32, read_at: r.read_at }).collect())
}

/// Stores the reactions just read on one finding; whether its counts
/// changed (or were read the first time). Decided by one statement, as for
/// a pull request's state: two writers at once never both say so.
pub async fn set_reaction(pool: &PgPool, review_id: Uuid, finding_id: &str, up: u32, down: u32) -> sqlx::Result<bool> {
    let changed: Option<i32> = sqlx::query_scalar(
        "INSERT INTO finding_reactions (review_id, finding_id, up, down, read_at) VALUES ($1, $2, $3, $4, now())
         ON CONFLICT (review_id, finding_id) DO UPDATE SET up = EXCLUDED.up, down = EXCLUDED.down, read_at = now()
         WHERE (finding_reactions.up, finding_reactions.down) IS DISTINCT FROM (EXCLUDED.up, EXCLUDED.down)
         RETURNING 1",
    )
    .bind(review_id)
    .bind(finding_id)
    .bind(up as i32)
    .bind(down as i32)
    .fetch_optional(pool)
    .await?;
    if changed.is_none() {
        sqlx::query("UPDATE finding_reactions SET read_at = now() WHERE review_id = $1 AND finding_id = $2").bind(review_id).bind(finding_id).execute(pool).await?;
    }
    Ok(changed.is_some())
}

/// When a reading job last ran.
pub async fn last_ran(pool: &PgPool, job: &str) -> sqlx::Result<Option<DateTime<Utc>>> {
    sqlx::query_scalar("SELECT ran_at FROM github_reads WHERE job = $1").bind(job).fetch_optional(pool).await
}

pub async fn set_ran(pool: &PgPool, job: &str, at: DateTime<Utc>) -> sqlx::Result<()> {
    sqlx::query("INSERT INTO github_reads (job, ran_at) VALUES ($1, $2) ON CONFLICT (job) DO UPDATE SET ran_at = EXCLUDED.ran_at").bind(job).bind(at).execute(pool).await.map(|_| ())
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
            let first = set(&pool, a, "f-1", Mark::Useful, None).await.unwrap();
            assert_eq!((first.mark, first.finding_id.as_str(), first.marked_by), (Mark::Useful, "f-1", None));
            // Marked again: the mark is replaced, still one row.
            let again = set(&pool, a, "f-1", Mark::Wrong, Some("ann")).await.unwrap();
            assert!(again.mark == Mark::Wrong && again.marked_at >= first.marked_at);
            assert_eq!(again.marked_by.as_deref(), Some("ann"));
            set(&pool, a, "f-2", Mark::Useful, None).await.unwrap();
            set(&pool, b, "f-1", Mark::Useful, None).await.unwrap();
            let mut got = for_reviews(&pool, &[a]).await.unwrap();
            got.sort_by(|x, y| x.finding_id.cmp(&y.finding_id));
            assert_eq!(got.iter().map(|f| (f.finding_id.as_str(), f.mark, f.marked_by.as_deref())).collect::<Vec<_>>(), [("f-1", Mark::Wrong, Some("ann")), ("f-2", Mark::Useful, None)]);
            // Whoever marked it last, also when that is not recorded.
            assert_eq!(set(&pool, a, "f-1", Mark::Wrong, None).await.unwrap().marked_by, None);
            assert_eq!(for_reviews(&pool, &[a, b]).await.unwrap().len(), 3);
            assert!(for_reviews(&pool, &[]).await.unwrap().is_empty());
            // Taken back: true once, then false; a bad id is refused by the table.
            assert!(delete(&pool, a, "f-1").await.unwrap());
            assert!(!delete(&pool, a, "f-1").await.unwrap());
            assert!(set(&pool, a, "x-1", Mark::Useful, None).await.is_err());
            sqlx::query("DELETE FROM finding_feedback WHERE review_id = ANY($1)").bind(vec![a, b]).execute(&pool).await.unwrap();
        });
    }

    /// Against a real database only when `REVIEWER_TEST_DATABASE_URL` is set.
    #[test]
    fn states_and_reactions_are_stored_and_changes_said() {
        let Ok(url) = std::env::var("REVIEWER_TEST_DATABASE_URL") else { return };
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let pool = PgPool::connect(&url).await.unwrap();
            let mut migrator = sqlx::migrate::Migrator::with_migrations(super::super::MIGRATIONS.iter().cloned().collect());
            migrator.set_ignore_missing(true);
            migrator.run(&pool).await.unwrap();
            let repo = format!("Test/States-{}", Uuid::new_v4().simple());
            assert!(set_pull_state(&pool, &repo, 3, PullStatus::Open, Some("h1"), None).await.unwrap());
            // The same state again: not a change, but the head and time are kept up to date.
            assert!(!set_pull_state(&pool, &repo, 3, PullStatus::Open, Some("h1b"), None).await.unwrap());
            assert_eq!(pull_states(&pool, &[pull_key(&repo, 3)]).await.unwrap()[0].head_sha.as_deref(), Some("h1b"));
            assert!(set_pull_state(&pool, &repo, 3, PullStatus::Merged, Some("h2"), Some(Utc::now())).await.unwrap());
            let got = pull_states(&pool, &[pull_key(&repo, 3), pull_key(&repo, 4)]).await.unwrap();
            assert_eq!((got.len(), got[0].state, got[0].head_sha.as_deref(), got[0].repository == repo.to_lowercase()), (1, PullStatus::Merged, Some("h2"), true));
            assert!(set_pull_state(&pool, &repo, 3, PullStatus::Unknown, None, None).await.is_err());
            // Two writers at once with the same new state: exactly one says it changed.
            let (a, b) = tokio::join!(set_pull_state(&pool, &repo, 5, PullStatus::Closed, Some("h"), None), set_pull_state(&pool, &repo, 5, PullStatus::Closed, Some("h"), None));
            assert_eq!([a.unwrap(), b.unwrap()].iter().filter(|c| **c).count(), 1);
            let id = Uuid::new_v4();
            assert!(set_reaction(&pool, id, "f-1", 2, 0).await.unwrap());
            assert!(set_reaction(&pool, id, "f-2", 0, 1).await.unwrap());
            // Read again unchanged: nothing said; one count moved: that one.
            assert!(!set_reaction(&pool, id, "f-1", 2, 0).await.unwrap());
            assert!(set_reaction(&pool, id, "f-1", 3, 0).await.unwrap());
            // Two first reads at once: one change, not two.
            let (a, b) = tokio::join!(set_reaction(&pool, id, "f-3", 1, 1), set_reaction(&pool, id, "f-3", 1, 1));
            assert_eq!([a.unwrap(), b.unwrap()].iter().filter(|c| **c).count(), 1);
            assert!(set_reaction(&pool, id, "x-1", 1, 0).await.is_err());
            let mut r = reactions_for(&pool, &[id]).await.unwrap();
            r.sort_by(|a, b| a.finding_id.cmp(&b.finding_id));
            assert_eq!(r.iter().map(|x| (x.finding_id.as_str(), x.up, x.down)).collect::<Vec<_>>(), [("f-1", 3, 0), ("f-2", 0, 1), ("f-3", 1, 1)]);
            let at = Utc::now();
            set_ran(&pool, "reactions", at).await.unwrap();
            assert!(last_ran(&pool, "reactions").await.unwrap().is_some_and(|t| (t - at).num_milliseconds().abs() < 5));
            sqlx::query("DELETE FROM finding_reactions WHERE review_id = $1").bind(id).execute(&pool).await.unwrap();
            sqlx::query("DELETE FROM pull_states WHERE repository = $1").bind(repo.to_lowercase()).execute(&pool).await.unwrap();
        });
    }
}
