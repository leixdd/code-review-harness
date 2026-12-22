//! The insights module's reading jobs: what it needs from GitHub to say
//! what happened to findings, read in a bounded way.
//!
//! - `pull_states`, every `REVIEWER_PULL_STATES_MINS` (default 60; 0 off):
//!   for each repository with a pull request reviewed in the last 90 days,
//!   one list of its open pull requests; a reviewed pull request not in it
//!   is read once (`GitHost::pull_state`) to know whether it was merged or
//!   closed, and is not read again while it stays closed.
//! - `reactions`, every `REVIEWER_REACTIONS_MINS` (default 60; 0 off): for
//!   each review posted in the last `REVIEWER_REACTIONS_DAYS` (default 14),
//!   one list of its line comments (`GitHost::review_comments`) with their
//!   `+1` and `-1` counts, matched to findings by where the draft put them.
//!
//! Each job looks at most once a minute whether it is due (its last run is
//! stored, so a restart does not read sooner), and stops a run when the
//! rate limit GitHub last gave is low. Nothing GitHub says other than
//! states, heads, places and counts is kept; no author, no text.

use super::outcomes::{pull_key, PullKey};
use super::{db, InsightsState};
use crate::pipeline::record::ReviewRecord;
use crate::platform::log;
use crate::shared::github::{last_rate_limit, GitHost, RateLimit};
use crate::shared::types::{CommentReactions, PullStatus};
use chrono::{DateTime, Duration, Utc};
use serde_json::json;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

/// How far back pull requests are followed for their state.
pub const STATE_DAYS: i64 = 90;
/// Requests kept back for the reviews themselves: a run stops when GitHub
/// last said fewer remain than this before its reset.
pub const RESERVE: u64 = 500;

/// The reading jobs' settings and the git host they read.
#[derive(Clone)]
pub struct GitHubReads {
    pub host: Arc<dyn GitHost + Send + Sync>,
    /// Minutes between reads of reactions; 0: never.
    pub reactions_mins: u64,
    /// Reviews posted in the last this many days have their reactions read.
    pub reactions_days: i64,
    /// Minutes between reads of pull request states; 0: never.
    pub states_mins: u64,
}

impl GitHubReads {
    /// The settings as answered (no host, no token).
    pub fn describe(&self) -> serde_json::Value {
        json!({"reactions_mins": self.reactions_mins, "reactions_days": self.reactions_days, "pull_states_mins": self.states_mins})
    }
}

/// How long a low rate limit with no reset time is believed: after that
/// the jobs read again (and see a fresh one), so they never wait forever.
pub const NO_RESET_HOLD_MINS: i64 = 60;

/// Whether the rate limit last seen leaves too little to read now: under
/// `RESERVE` before its reset, or, with no reset time, for an hour after
/// it was seen.
pub fn rate_low(seen: Option<&RateLimit>, now: DateTime<Utc>) -> bool {
    seen.is_some_and(|r| {
        r.remaining < RESERVE
            && match r.resets_at {
                Some(t) => t > now,
                None => now - r.seen_at < Duration::minutes(NO_RESET_HOLD_MINS),
            }
    })
}

/// Whether a job that last ran at `last` is due again.
pub fn due(last: Option<DateTime<Utc>>, mins: u64, now: DateTime<Utc>) -> bool {
    mins > 0 && last.is_none_or(|t| now - t >= Duration::minutes(mins as i64))
}

/// The findings the listed comments are on, with their counts: a comment
/// of this posted review (`host_review_id`; one of another review is left
/// out) is matched to the draft's comment at the same path and the line it
/// was posted on (GitHub's `original_line`: its current `line` moves or
/// goes null after new commits), and only when exactly one is there (two
/// findings on one line are not guessed).
pub fn match_comments(drafted: &[(String, String, u32)], host_review_id: u64, listed: &[CommentReactions]) -> Vec<(String, u32, u32)> {
    let mut out: Vec<(String, u32, u32)> = Vec::new();
    for c in listed {
        if c.review_id.is_some_and(|id| id != host_review_id) {
            continue;
        }
        let Some(line) = c.line else { continue };
        let mut at = drafted.iter().filter(|(_, path, l)| *path == c.path && *l == line);
        if let (Some((id, _, _)), None) = (at.next(), at.next()) {
            if !out.iter().any(|(seen, _, _)| seen == id) {
                out.push((id.clone(), c.up, c.down));
            }
        }
    }
    out
}

/// Starts the loop when there is something to read with.
pub fn spawn(state: Arc<InsightsState>) {
    let Some(reads) = state.reads.clone() else { return };
    if state.reviews.is_none() || (reads.reactions_mins == 0 && reads.states_mins == 0) {
        return;
    }
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        loop {
            for (job, mins) in [("pull_states", reads.states_mins), ("reactions", reads.reactions_mins)] {
                if let Err(e) = maybe_run(&state, &reads, job, mins).await {
                    log::error("insights.round_failed", "a round of reading pull requests or reactions did not finish").word("job", job).reason(e).write();
                }
            }
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        }
    });
}

async fn maybe_run(state: &InsightsState, reads: &GitHubReads, job: &str, mins: u64) -> anyhow::Result<()> {
    let now = Utc::now();
    if !due(db::last_ran(&state.pool, job).await?, mins, now) {
        return Ok(());
    }
    if rate_low(last_rate_limit().as_ref(), now) {
        log::warn("insights.rate_low", "not read now: GitHub's rate limit is low").one_of("job", job, &["pull_states", "reactions"]).write();
        return Ok(());
    }
    db::set_ran(&state.pool, job, now).await?;
    match job {
        "pull_states" => read_pull_states(state, reads).await,
        _ => read_reactions(state, reads).await,
    }
}

/// Runs blocking host calls off the async runtime.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> anyhow::Result<T> + Send + 'static) -> anyhow::Result<T> {
    tokio::task::spawn_blocking(f).await?
}

/// The reviewed pull requests, by repository: its name as reviewed and the numbers.
fn reviewed_pulls(records: &[ReviewRecord]) -> BTreeMap<String, (String, Vec<u64>)> {
    let mut by: BTreeMap<String, (String, Vec<u64>)> = BTreeMap::new();
    for r in records.iter().filter(|r| r.source == "pull") {
        if let (Some(repo), Some(n)) = (&r.repository, r.pull_number) {
            let e = by.entry(repo.to_lowercase()).or_insert_with(|| (repo.clone(), Vec::new()));
            if !e.1.contains(&n) {
                e.1.push(n);
            }
        }
    }
    by
}

/// What to do about one reviewed pull request: store it open with the
/// head the open list gave; skip it (closed or merged before, and still
/// not open: final, not read again); or read it once to know whether it
/// was merged or closed.
#[derive(Debug, PartialEq)]
pub enum StateStep {
    Open(String),
    Skip,
    Read,
}

pub fn state_step(open_head: Option<&String>, stored: Option<PullStatus>) -> StateStep {
    match (open_head, stored) {
        (Some(head), _) => StateStep::Open(head.clone()),
        (None, Some(PullStatus::Closed | PullStatus::Merged)) => StateStep::Skip,
        (None, _) => StateStep::Read,
    }
}

/// Reads the states of the pull requests reviewed in the last 90 days;
/// publishes `insights.outcomes` for each whose state changed. A host error
/// or a failed write for one is logged and the others are still read.
pub async fn read_pull_states(state: &InsightsState, reads: &GitHubReads) -> anyhow::Result<()> {
    let Some(reviews) = &state.reviews else { return Ok(()) };
    let (records, more) = (reviews.finished_since)(Utc::now() - Duration::days(STATE_DAYS)).await?;
    if more {
        log::warn("insights.too_many", "more reviews finished than are read at once; the pull requests of the oldest are not read now").count("days", STATE_DAYS).write();
    }
    let pulls = reviewed_pulls(&records);
    let keys: Vec<PullKey> = pulls.values().flat_map(|(repo, ns)| ns.iter().map(|n| pull_key(repo, *n))).collect();
    let stored: HashMap<PullKey, PullStatus> = db::pull_states(&state.pool, &keys).await?.into_iter().map(|s| (pull_key(&s.repository, s.number), s.state)).collect();
    'repos: for (repo, numbers) in pulls.into_values() {
        if rate_low(last_rate_limit().as_ref(), Utc::now()) {
            log::warn("insights.rate_low", "stopped reading pull request states: GitHub's rate limit is low").write();
            break;
        }
        let host = reads.host.clone();
        let name = repo.clone();
        let open = match blocking(move || host.open_pulls(&name)).await {
            Ok(list) => list.into_iter().map(|p| (p.number, p.head_sha)).collect::<HashMap<u64, String>>(),
            Err(e) => {
                log::warn("insights.read_failed", "the open pull requests could not be read").repository(&repo).reason(e).write();
                continue;
            }
        };
        for n in numbers {
            let (now_state, head, closed_at) = match state_step(open.get(&n), stored.get(&pull_key(&repo, n)).copied()) {
                StateStep::Open(head) => (PullStatus::Open, Some(head), None),
                StateStep::Skip => continue,
                StateStep::Read => {
                    if rate_low(last_rate_limit().as_ref(), Utc::now()) {
                        log::warn("insights.rate_low", "stopped reading pull request states: GitHub's rate limit is low").write();
                        break 'repos;
                    }
                    let host = reads.host.clone();
                    let name = repo.clone();
                    match blocking(move || host.pull_state(&name, n)).await {
                        Ok(s) => (s.state, Some(s.head_sha), s.closed_at),
                        Err(e) => {
                            log::warn("insights.read_failed", "a pull request's state could not be read").repository(&repo).pull(n).reason(e).write();
                            continue;
                        }
                    }
                }
            };
            if now_state == PullStatus::Unknown {
                continue;
            }
            match db::set_pull_state(&state.pool, &repo, n, now_state, head.as_deref(), closed_at).await {
                Ok(true) => state.events.publish("insights.outcomes", json!({"repository": repo, "pull_number": n, "state": now_state})),
                Ok(false) => {}
                Err(e) => log::error("insights.write_failed", "a pull request's state could not be stored").repository(&repo).pull(n).reason(e).write(),
            }
        }
    }
    Ok(())
}

/// Reads the reactions on the line comments of the reviews posted in the
/// last `reactions_days`; publishes `insights.reactions` for each review
/// whose counts changed. A host error or a failed write is logged and the
/// rest still read.
pub async fn read_reactions(state: &InsightsState, reads: &GitHubReads) -> anyhow::Result<()> {
    let Some(reviews) = &state.reviews else { return Ok(()) };
    let since = Utc::now() - Duration::days(reads.reactions_days);
    let (records, more) = (reviews.finished_since)(since).await?;
    if more {
        log::warn("insights.too_many", "more reviews finished than are read at once; the reactions on the oldest are not read now").count("days", reads.reactions_days).write();
    }
    for r in records.iter().filter(|r| r.status == "done" && r.posted_at.is_some_and(|t| t >= since)) {
        let (Some(posted), Some(repo), Some(number)) = (&r.posted, &r.repository, r.pull_number) else { continue };
        let Some(host_id) = posted.host_review_id else { continue };
        if posted.comments.is_empty() {
            continue;
        }
        if rate_low(last_rate_limit().as_ref(), Utc::now()) {
            log::warn("insights.rate_low", "stopped reading reactions: GitHub's rate limit is low").write();
            break;
        }
        let host = reads.host.clone();
        let name = repo.clone();
        let listed = match blocking(move || host.review_comments(&name, number, host_id)).await {
            Ok(l) => l,
            Err(e) => {
                log::warn("insights.read_failed", "a posted review's comments could not be read").review(r.id).reason(e).write();
                continue;
            }
        };
        let mut changed = 0;
        for (finding, up, down) in match_comments(&posted.comments, host_id, &listed) {
            match db::set_reaction(&state.pool, r.id, &finding, up, down).await {
                Ok(true) => changed += 1,
                Ok(false) => {}
                Err(e) => log::error("insights.write_failed", "a finding's reactions could not be stored").review(r.id).finding(&finding).reason(e).write(),
            }
        }
        if changed > 0 {
            state.events.publish("insights.reactions", json!({"review_id": r.id, "findings": changed}));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    #[test]
    fn a_job_is_due_once_per_interval_and_never_when_off() {
        let now = t("2026-12-21T12:00:00Z");
        assert!(due(None, 60, now));
        assert!(!due(Some(t("2026-12-21T11:30:00Z")), 60, now));
        assert!(due(Some(t("2026-12-21T11:00:00Z")), 60, now));
        assert!(!due(None, 0, now) && !due(Some(t("2000-01-01T00:00:00Z")), 0, now));
    }

    #[test]
    fn a_low_rate_limit_stops_reading_until_it_resets() {
        let now = t("2026-12-21T12:00:00Z");
        let seen = |remaining, reset: Option<&str>| RateLimit { remaining, limit: Some(5000), resets_at: reset.map(t), seen_at: now };
        assert!(!rate_low(None, now));
        assert!(!rate_low(Some(&seen(4000, Some("2026-12-21T12:30:00Z"))), now));
        assert!(rate_low(Some(&seen(100, Some("2026-12-21T12:30:00Z"))), now));
        // Reset since: the window is new.
        assert!(!rate_low(Some(&seen(100, Some("2026-12-21T11:59:00Z"))), now));
        // No reset time: believed for an hour after it was seen, not forever.
        assert!(rate_low(Some(&seen(100, None)), now));
        let old = RateLimit { seen_at: t("2026-12-21T10:30:00Z"), ..seen(100, None) };
        assert!(!rate_low(Some(&old), now));
    }

    #[test]
    fn comments_are_matched_by_place_and_two_on_one_line_are_not_guessed() {
        let drafted = vec![("f-1".to_string(), "a.ts".to_string(), 3), ("f-2".to_string(), "b.ts".to_string(), 7), ("f-3".to_string(), "b.ts".to_string(), 7), ("f-4".to_string(), "c.ts".to_string(), 1)];
        let c = |review: Option<u64>, path: &str, line: Option<u32>, up, down| CommentReactions { review_id: review, path: path.into(), line, up, down };
        let listed = vec![c(Some(9), "a.ts", Some(3), 2, 1), c(Some(9), "b.ts", Some(7), 5, 0), c(Some(9), "b.ts", Some(7), 0, 5), c(Some(9), "z.ts", Some(1), 1, 0), c(Some(9), "c.ts", None, 1, 0)];
        assert_eq!(match_comments(&drafted, 9, &listed), [("f-1".to_string(), 2, 1)]);
        // A comment of another review at the same place is not this one's.
        assert!(match_comments(&drafted, 9, &[c(Some(8), "a.ts", Some(3), 4, 0)]).is_empty());
        // A comment left out of an edited post is simply not listed.
        assert!(match_comments(&drafted, 9, &[]).is_empty());
    }

    #[test]
    fn an_outdated_comment_is_matched_by_the_line_it_was_posted_on() {
        // GitHub's shape after new commits: `line` null, `original_line` kept.
        let v = serde_json::json!([{"pull_request_review_id": 9, "path": "a.ts", "line": null, "original_line": 3, "original_commit_id": "c1", "commit_id": "c2", "reactions": {"+1": 1, "-1": 2, "total_count": 3}},
                                   {"pull_request_review_id": 9, "path": "a.ts", "line": 3, "original_line": 9, "reactions": {"+1": 7, "-1": 0, "total_count": 7}}]);
        let listed: Vec<CommentReactions> = serde_json::from_value::<Vec<serde_json::Value>>(v)
            .unwrap()
            .iter()
            .map(|c| CommentReactions {
                review_id: c["pull_request_review_id"].as_u64(),
                path: c["path"].as_str().unwrap().into(),
                line: c["original_line"].as_u64().or(c["line"].as_u64()).map(|n| n as u32),
                up: c["reactions"]["+1"].as_u64().unwrap() as u32,
                down: c["reactions"]["-1"].as_u64().unwrap() as u32,
            })
            .collect();
        let drafted = vec![("f-1".to_string(), "a.ts".to_string(), 3), ("f-2".to_string(), "a.ts".to_string(), 9)];
        // The comment now shown on line 3 was posted on line 9: it is f-2's.
        assert_eq!(match_comments(&drafted, 9, &listed), [("f-1".to_string(), 1, 2), ("f-2".to_string(), 7, 0)]);
    }

    #[test]
    fn a_pull_request_is_read_once_when_it_leaves_the_open_list_and_not_again_while_closed() {
        let head = "h".to_string();
        assert_eq!(state_step(Some(&head), None), StateStep::Open("h".into()));
        // Closed before and open again (reopened): open.
        assert_eq!(state_step(Some(&head), Some(PullStatus::Merged)), StateStep::Open("h".into()));
        assert_eq!(state_step(None, Some(PullStatus::Open)), StateStep::Read);
        assert_eq!(state_step(None, None), StateStep::Read);
        assert_eq!(state_step(None, Some(PullStatus::Closed)), StateStep::Skip);
        assert_eq!(state_step(None, Some(PullStatus::Merged)), StateStep::Skip);
        assert_eq!(state_step(None, Some(PullStatus::Unknown)), StateStep::Read);
    }

    /// The `insights.outcomes` events published so far, as (number, state).
    async fn drain(heard: &mut crate::server::events::Subscription) -> Vec<(u64, String)> {
        let mut got = Vec::new();
        while let Ok(crate::server::events::Received::Event(e)) = tokio::time::timeout(std::time::Duration::from_millis(50), heard.next()).await {
            got.push((e.data["pull_number"].as_u64().unwrap(), e.data["state"].as_str().unwrap().to_string()));
        }
        got.sort();
        got
    }

    /// A git host whose open pull requests and states the test sets, and
    /// that counts the reads of one pull request's state.
    struct Host {
        open: std::sync::Mutex<Vec<(u64, &'static str)>>,
        states: std::sync::Mutex<HashMap<u64, PullStatus>>,
        reads: std::sync::atomic::AtomicUsize,
    }
    impl GitHost for Host {
        fn repository(&self, _: &str) -> anyhow::Result<crate::shared::types::RepoInfo> {
            unreachable!()
        }
        fn open_pulls(&self, _: &str) -> anyhow::Result<Vec<crate::shared::types::PullRequest>> {
            let now = Utc::now();
            Ok(self.open.lock().unwrap().iter().map(|(n, h)| crate::shared::types::PullRequest { number: *n, title: "t".into(), author: "a".into(), author_is_bot: false, draft: false, head_sha: h.to_string(), base_ref: "main".into(), head_ref: "f".into(), html_url: "u".into(), created_at: now, updated_at: now }).collect())
        }
        fn pull(&self, _: &str, _: u64) -> anyhow::Result<crate::shared::types::PullRequest> {
            unreachable!()
        }
        fn pull_diff(&self, _: &str, _: u64) -> anyhow::Result<String> {
            unreachable!()
        }
        fn file_at(&self, _: &str, _: &str, _: &str) -> anyhow::Result<Option<String>> {
            unreachable!()
        }
        fn post_review(&self, _: &str, _: u64, _: &crate::shared::types::ReviewPost) -> anyhow::Result<crate::shared::types::PostedReview> {
            unreachable!()
        }
        fn pull_state(&self, _: &str, n: u64) -> anyhow::Result<crate::shared::types::PullState> {
            self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let state = *self.states.lock().unwrap().get(&n).ok_or_else(|| anyhow::anyhow!("no such pull request"))?;
            Ok(crate::shared::types::PullState { state, head_sha: "hz".into(), closed_at: Some(Utc::now()) })
        }
    }

    /// Against a real database only when `REVIEWER_TEST_DATABASE_URL` is set.
    #[test]
    fn states_are_read_open_to_closed_not_again_while_closed_and_reopened_with_one_event_per_change() {
        let Ok(url) = std::env::var("REVIEWER_TEST_DATABASE_URL") else { return };
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let pool = sqlx::PgPool::connect(&url).await.unwrap();
            let mut migrator = sqlx::migrate::Migrator::with_migrations(super::super::MIGRATIONS.iter().cloned().collect());
            migrator.set_ignore_missing(true);
            migrator.run(&pool).await.unwrap();
            let repo = format!("test/jobs-{}", uuid::Uuid::new_v4().simple());
            let records: Vec<ReviewRecord> = [7u64, 8]
                .iter()
                .map(|n| {
                    let row = crate::pipeline::record::Row { id: uuid::Uuid::new_v4(), status: "done".into(), created_at: Utc::now(), started_at: None, finished_at: Some(Utc::now()), source: "pull".into(), repository: Some(repo.clone()), pull_number: Some(*n), trigger: "auto".into(), cost_usd: None, follows: None, head_sha: None, posted_at: None, posted_url: None };
                    crate::pipeline::record::record(row, None, None, None)
                })
                .collect();
            let records = Arc::new(records);
            let finished: super::super::FinishedSince = Arc::new(move |_| {
                let r = records.clone();
                Box::pin(async move { Ok(((*r).clone(), false)) })
            });
            let none_one: Arc<dyn Fn(uuid::Uuid) -> super::super::Answer<Option<ReviewRecord>> + Send + Sync> = Arc::new(|_| Box::pin(async { Ok(None) }));
            let none_pull: super::super::OfPulls = Arc::new(|_| Box::pin(async { Ok((Vec::new(), false)) }));
            let queue: Arc<dyn Fn() -> super::super::Answer<super::super::QueueNow> + Send + Sync> = Arc::new(|| Box::pin(async { anyhow::bail!("not here") }));
            let reviews = super::super::Reviews { finished_since: finished, finished_one: none_one, of_pulls: none_pull, queue_now: queue };
            let host = Arc::new(Host { open: std::sync::Mutex::new(vec![(7, "h7"), (8, "h8")]), states: std::sync::Mutex::new(HashMap::new()), reads: Default::default() });
            let reads = GitHubReads { host: host.clone(), reactions_mins: 0, reactions_days: 14, states_mins: 1 };
            let events = crate::server::events::Events::new();
            let mut heard = events.subscribe();
            let state = InsightsState { pool: pool.clone(), events, reviews: Some(reviews), reads: Some(reads.clone()), handed: Default::default(), started: Utc::now(), readings: Default::default() };
            // Both open: stored, one event each; no single read.
            read_pull_states(&state, &reads).await.unwrap();
            assert_eq!(drain(&mut heard).await, [(7, "open".to_string()), (8, "open".to_string())]);
            // Unchanged: no event.
            read_pull_states(&state, &reads).await.unwrap();
            assert!(drain(&mut heard).await.is_empty());
            assert_eq!(host.reads.load(std::sync::atomic::Ordering::SeqCst), 0);
            // #8 merged: read once, one event; then not read again while closed.
            *host.open.lock().unwrap() = vec![(7, "h7")];
            host.states.lock().unwrap().insert(8, PullStatus::Merged);
            read_pull_states(&state, &reads).await.unwrap();
            assert_eq!(drain(&mut heard).await, [(8, "merged".to_string())]);
            read_pull_states(&state, &reads).await.unwrap();
            assert!(drain(&mut heard).await.is_empty());
            assert_eq!(host.reads.load(std::sync::atomic::Ordering::SeqCst), 1);
            let stored = db::pull_states(&pool, &[pull_key(&repo, 8)]).await.unwrap();
            assert_eq!((stored[0].state, stored[0].head_sha.as_deref()), (PullStatus::Merged, Some("hz")));
            // Reopened: open again, one event.
            *host.open.lock().unwrap() = vec![(7, "h7"), (8, "h8b")];
            read_pull_states(&state, &reads).await.unwrap();
            assert_eq!(drain(&mut heard).await, [(8, "open".to_string())]);
            sqlx::query("DELETE FROM pull_states WHERE repository = $1").bind(&repo).execute(&pool).await.unwrap();
        });
    }
}
