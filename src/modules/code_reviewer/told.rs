//! What the notifications module works its notices out of (B-20, decision
//! 0046), handed over by the shell: reviews of pull requests that ended,
//! what of their replies waits for a person, and until when automatic
//! reviews are held. Read only; nothing is stored for it.

use super::model::StoredRequest;
use super::{limits, ReviewerState};
use crate::platform::log;
use crate::shared::types::{Finding, Review, Severity, Status};
use anyhow::bail;
use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::types::Json;
use sqlx::PgPool;
use uuid::Uuid;

/// A review of a pull request that ended, as told.
#[derive(Debug, Clone)]
pub struct EndedReview {
    pub id: Uuid,
    pub repository: String,
    pub number: i32,
    pub head: Option<String>,
    pub rest: bool,
    pub failed: bool,
    pub incomplete: bool,
    pub only_cut: bool,
    /// Files were not reviewed for the subscription's limit (decision
    /// 0039), and when that resets, if it was reported.
    pub limited: bool,
    pub limit_until: Option<DateTime<Utc>>,
    /// The findings new in it, the worst first: not rejected by the second
    /// look, not reported before, not of a kind the team dismissed.
    pub findings: Vec<(Severity, String)>,
    /// The merge check that stands for it now (`failure` before `error`);
    /// `None` with none, or once a person passed it.
    pub check: Option<String>,
    pub pull_url: Option<String>,
    pub finished_at: DateTime<Utc>,
}

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    status: String,
    request: Json<Value>,
    result: Option<Json<Value>>,
    head_sha: Option<String>,
    rest: bool,
    finished_at: DateTime<Utc>,
    checked: Option<String>,
}

/// The most reviews one look reads, the newest: more than a day has.
const MAX: i64 = 2_000;

fn told(review: &Review) -> Vec<(Severity, String)> {
    let new = |f: &&Finding| {
        let counts = review.held(&f.id).is_none_or(|h| h.counts_for_check());
        !f.rejected() && counts && !review.follow_up.as_ref().is_some_and(|u| u.already(&f.id))
    };
    let mut out: Vec<(Severity, String)> = review.findings.iter().filter(new).map(|f| (f.severity, f.title.clone())).collect();
    out.sort_by_key(|(s, _)| *s);
    out
}

/// The reviews of pull requests that ended at or after `since`.
pub async fn ended_since(pool: &PgPool, since: DateTime<Utc>) -> sqlx::Result<Vec<EndedReview>> {
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, status, request, result, head_sha, rest, finished_at,
                (SELECT c.state FROM merge_checks c WHERE c.review_id = reviews.id AND NOT c.superseded AND c.passed_at IS NULL
                 ORDER BY array_position(ARRAY['failure', 'error', 'pending', 'success'], c.state) LIMIT 1) AS checked
         FROM reviews WHERE status IN ('done', 'failed') AND finished_at >= $1 AND request->>'pull_repo' IS NOT NULL ORDER BY finished_at DESC, id LIMIT $2",
    )
    .bind(since)
    .bind(MAX)
    .fetch_all(pool)
    .await?;
    let ended = |r: Row| {
        // Each on its own: one that cannot be read keeps no other from
        // being told. Said each time, as the review's page fails for it too.
        let read = serde_json::from_value::<StoredRequest>(r.request.0).and_then(|q| Ok((q, r.result.map(|j| serde_json::from_value::<Review>(j.0)).transpose()?)));
        let Ok((request, review)) = read else {
            log::warn("notify.review_unreadable", "a stored review could not be read, so nothing is told of it").id("review", r.id).write();
            return None;
        };
        let limited = review.as_ref().and_then(|v| v.limited.as_ref()).filter(|l| l.files > 0);
        Some(EndedReview {
            id: r.id,
            repository: request.pull_repo?,
            number: i32::try_from(request.pull_number?).ok()?,
            head: r.head_sha,
            rest: r.rest,
            failed: r.status == "failed",
            incomplete: review.as_ref().is_some_and(|v| v.status == Status::Incomplete),
            only_cut: review.as_ref().is_some_and(Review::only_cut),
            limited: limited.is_some(),
            limit_until: limited.and_then(|l| l.until),
            findings: review.as_ref().map(told).unwrap_or_default(),
            check: r.checked,
            pull_url: request.pull_url,
            finished_at: r.finished_at,
        })
    };
    Ok(rows.into_iter().rev().filter_map(ended).collect())
}

/// A draft answer to send, or a withdrawal the merge check waits for.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct WaitingReply {
    pub reply: Uuid,
    pub withdrawal: bool,
    pub review: Uuid,
    pub repository: String,
    pub number: i32,
    pub at: DateTime<Utc>,
}

/// What came at or after `since` and waits now. A withdrawn finding only
/// while the repository's merge check counts it.
pub async fn waiting_since(pool: &PgPool, since: DateTime<Utc>) -> sqlx::Result<Vec<WaitingReply>> {
    sqlx::query_as(
        "SELECT r.id AS reply, false AS withdrawal, r.review_id AS review, p.full_name AS repository, r.pr_number AS number, COALESCE(r.asked_at, r.noticed_at) AS at
         FROM replies r JOIN repositories p ON p.id = r.repository_id
         WHERE r.status = 'draft' AND COALESCE(r.asked_at, r.noticed_at) >= $1
         UNION ALL
         SELECT r.id, true, w.review_id, p.full_name, r.pr_number, w.withdrawn_at
         FROM withdrawals w JOIN replies r ON r.id = w.reply_id JOIN repositories p ON p.id = r.repository_id JOIN reviews v ON v.id = w.review_id
         WHERE w.confirmed_at IS NULL AND w.found_again_in IS NULL AND w.withdrawn_at >= $1
           AND EXISTS (SELECT 1 FROM jsonb_array_elements(v.result->'findings') f WHERE f->>'id' = w.finding_id
                       AND array_position(ARRAY['critical', 'major', 'minor'], f->>'severity') <= array_position(ARRAY['critical', 'major', 'minor'], p.fail_check_at))
         ORDER BY at",
    )
    .bind(since)
    .fetch_all(pool)
    .await
}

/// Until when automatic reviews are held for the subscription's limit;
/// `None`: they are not. An error when that cannot be read now: it is then
/// neither.
pub async fn held_until(state: &ReviewerState) -> anyhow::Result<Option<DateTime<Utc>>> {
    let now = limits::now(state).await;
    if now.provider.is_none() || now.problem.is_some() {
        bail!("the subscription's limits could not be read");
    }
    Ok(now.hold().map(|h| h.until))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::code_reviewer::{check, db};
    use chrono::Duration;
    use serde_json::json;
    use std::sync::Arc;

    fn finding(id: &str, severity: &str) -> Value {
        json!({ "id": id, "file": "a.rs", "line": 1, "severity": severity, "title": format!("{severity} {id}"), "comment": "c", "suggestion": null, "source": "review-changes", "check": null })
    }

    fn review(more: Value) -> Value {
        let mut v = json!({ "status": "complete", "scope": "s", "files_reviewed": ["a.rs"], "findings": [], "skipped": [], "dropped": 0, "checked": true, "guidelines": { "source": "default", "stacks": [], "defaults": [], "notice": null } });
        v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        v
    }

    #[test]
    fn told_are_the_new_findings_that_count_the_worst_first() {
        let rejected = json!({ "id": "r", "file": "a.rs", "line": 1, "severity": "critical", "title": "r", "comment": "c", "suggestion": null, "source": "review-changes", "check": { "verdict": "rejected", "confidence": null, "reason": "no" } });
        let v: Review = serde_json::from_value(review(json!({
            "findings": [finding("a", "minor"), finding("b", "critical"), rejected, finding("d", "critical"), finding("e", "major")],
            "held_back": [{ "finding_id": "d", "reason": { "kind": "dismissed", "learning": "x" } }],
        })))
        .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(told(&v).iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>(), ["critical b", "major e", "minor a"]);
        let mut again = v;
        again.follow_up = Some(crate::shared::types::FollowUp { already_reported: vec![crate::shared::types::SameAs { finding_id: "b".into(), review_id: "x".into(), earlier_id: "f-1".into(), lines_changed: false }], ..Default::default() });
        assert_eq!(told(&again).len(), 2);
    }

    /// Against a real Postgres, in tables of its own; only with
    /// `REVIEWER_TEST_DATABASE_URL`.
    fn with_module<F: std::future::Future<Output = ()> + Send + 'static>(body: impl FnOnce(Arc<ReviewerState>) -> F) {
        let Ok(url) = std::env::var("REVIEWER_TEST_DATABASE_URL") else { return };
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let schema = format!("told_{}", Uuid::new_v4().simple());
            let state = check::tests::module(&url, &schema, Default::default()).await;
            let pool = state.pool.clone();
            let ran = tokio::spawn(body(state)).await;
            sqlx::query(sqlx::AssertSqlSafe(format!("DROP SCHEMA {schema} CASCADE"))).execute(&pool).await.unwrap();
            ran.unwrap();
        });
    }

    /// A stored review of o/r that ended `ago` minutes ago.
    async fn stored(pool: &PgPool, number: i32, status: &str, result: Option<Value>, ago: i64) -> Uuid {
        let id = Uuid::new_v4();
        let request = json!({ "checks": false, "pull_repo": "o/r", "pull_number": number, "pull_url": format!("https://github.com/o/r/pull/{number}") });
        let ended = ["done", "failed"].contains(&status).then(|| Utc::now() - Duration::minutes(ago));
        sqlx::query("INSERT INTO reviews (id, request, status, result, finished_at, pr_number, head_sha) VALUES ($1, $2, $3, $4, $5, $6, 'abc')").bind(id).bind(request).bind(status).bind(result).bind(ended).bind(number).execute(pool).await.unwrap();
        id
    }

    #[test]
    fn what_ended_is_read_in_order_with_the_check_that_stands_and_an_odd_row_left_out() {
        with_module(|state| async move {
            let pool = state.pool.clone();
            let since = Utc::now() - Duration::minutes(60);
            let old = stored(&pool, 1, "done", Some(review(json!({}))), 90).await;
            let failed = stored(&pool, 2, "failed", None, 50).await;
            // Its result is of another version.
            stored(&pool, 3, "done", Some(json!({ "status": "who knows" })), 45).await;
            let until = Utc::now() + Duration::hours(2);
            let limited = stored(&pool, 4, "done", Some(review(json!({ "status": "incomplete", "limited": { "window": "five_hour", "until": until, "files": 3, "unchecked": 0 }, "findings": [finding("a", "critical")] }))), 40).await;
            // Only second looks were stopped: the review is whole.
            let whole = stored(&pool, 5, "done", Some(review(json!({ "limited": { "files": 0, "unchecked": 2 } }))), 30).await;
            stored(&pool, 6, "queued", None, 0).await;
            stored(&pool, 7, "running", None, 0).await;
            // A pasted diff.
            sqlx::query("INSERT INTO reviews (id, request, status, finished_at) VALUES ($1, '{\"checks\": false}', 'failed', now())").bind(Uuid::new_v4()).execute(&pool).await.unwrap();
            for (id, n, sha, state, superseded, passed) in [(limited, 4, "a", "success", false, false), (limited, 4, "b", "error", false, false), (limited, 4, "c", "failure", true, false), (failed, 2, "a", "error", false, true), (whole, 5, "a", "error", false, false), (whole, 5, "b", "failure", false, false)] {
                sqlx::query("INSERT INTO merge_checks (review_id, sha, repo, pr_number, fail_at, state, description, superseded, passed_at, pass_reason) VALUES ($1, $2, 'o/r', $3, 'major', $4, 'd', $5, CASE WHEN $6 THEN now() END, CASE WHEN $6 THEN 'fine' END)")
                    .bind(id).bind(sha).bind(n).bind(state).bind(superseded).bind(passed).execute(&pool).await.unwrap();
            }
            let got = ended_since(&pool, since).await.unwrap();
            assert_eq!(got.iter().map(|e| e.id).collect::<Vec<_>>(), [failed, limited, whole]);
            // A check a person passed, or one another review has now, does
            // not stand; the worst that does is told.
            assert_eq!(got.iter().map(|e| e.check.as_deref()).collect::<Vec<_>>(), [None, Some("error"), Some("failure")]);
            assert_eq!((got[0].failed, got[0].incomplete, got[0].limited), (true, false, false));
            assert_eq!((got[1].failed, got[1].incomplete, got[1].only_cut, got[1].limited, got[1].limit_until, got[1].findings.len()), (false, true, false, true, Some(until), 1));
            assert_eq!((got[2].incomplete, got[2].limited, got[2].limit_until), (false, false, None));
            assert_eq!(ended_since(&pool, since - Duration::hours(1)).await.unwrap()[0].id, old);
            // More than a look reads: the newest are.
            sqlx::query("INSERT INTO reviews (id, request, status, finished_at) SELECT gen_random_uuid(), $1, 'failed', now() + make_interval(secs => n) FROM generate_series(1, $2) n").bind(json!({ "checks": false, "pull_repo": "o/r", "pull_number": 9 })).bind(MAX as i32).execute(&pool).await.unwrap();
            let got = ended_since(&pool, since).await.unwrap();
            assert!(got.len() == MAX as usize && got.iter().all(|e| e.number == 9) && got.windows(2).all(|w| w[0].finished_at <= w[1].finished_at));
        });
    }

    #[test]
    fn a_withdrawal_waits_only_where_the_merge_check_counts_it() {
        with_module(|state| async move {
            let pool = state.pool.clone();
            let since = Utc::now() - Duration::minutes(5);
            let reply = |review: Uuid, repository: Uuid, finding: &'static str, status: &'static str, n: i64| {
                let pool = pool.clone();
                async move {
                    let id = Uuid::new_v4();
                    sqlx::query("INSERT INTO replies (id, comment_id, repository_id, review_id, finding_id, pr_number, root_id, author, association, body, url, written_at, status) VALUES ($1, $2, $3, $4, $5, 1, 1, 'ann', 'OWNER', 'b', 'u', now(), $6)")
                        .bind(id).bind(n).bind(repository).bind(review).bind(finding).bind(status).execute(&pool).await.unwrap();
                    id
                }
            };
            let mut n = 0;
            for (line, counted) in [(None, vec![]), (Some("critical"), vec!["c"]), (Some("major"), vec!["c", "m"]), (Some("minor"), vec!["c", "m", "n"])] {
                let repository = Uuid::new_v4();
                db::insert_repository(&pool, repository, &format!("o/{}", line.unwrap_or("none"))).await.unwrap();
                sqlx::query("UPDATE repositories SET fail_check_at = $2 WHERE id = $1").bind(repository).bind(line).execute(&pool).await.unwrap();
                let review = stored(&pool, 1, "done", Some(review(json!({ "findings": [finding("c", "critical"), finding("m", "major"), finding("n", "minor"), finding("t", "trivial")] }))), 1).await;
                let mut of = std::collections::HashMap::new();
                for f in ["c", "m", "n", "t"] {
                    n += 1;
                    let id = reply(review, repository, f, "answered", n).await;
                    of.insert(id, f);
                    sqlx::query("INSERT INTO withdrawals (review_id, finding_id, reply_id) VALUES ($1, $2, $3)").bind(review).bind(f).bind(id).execute(&pool).await.unwrap();
                }
                let got = waiting_since(&pool, since).await.unwrap();
                let mut names: Vec<&str> = got.iter().filter(|w| w.withdrawal).map(|w| of[&w.reply]).collect();
                names.sort_unstable();
                assert_eq!(names, counted, "{line:?}");
                // Confirmed by an admin, or found again: nothing to do.
                sqlx::query("UPDATE withdrawals SET confirmed_at = CASE WHEN finding_id = 'c' THEN now() END, found_again_in = CASE WHEN finding_id <> 'c' THEN review_id END").execute(&pool).await.unwrap();
                assert_eq!(waiting_since(&pool, since).await.unwrap().len(), 0);
                // A draft waits whatever the merge check is.
                n += 1;
                let draft = reply(review, repository, "t", "draft", n).await;
                let got = waiting_since(&pool, since).await.unwrap();
                assert_eq!(got.iter().map(|w| (w.reply, w.withdrawal, w.number)).collect::<Vec<_>>(), [(draft, false, 1)]);
                assert_eq!(waiting_since(&pool, Utc::now() + Duration::minutes(1)).await.unwrap().len(), 0);
                sqlx::query("DELETE FROM replies").execute(&pool).await.unwrap();
            }
        });
    }
}
