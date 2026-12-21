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
use crate::shared::github::{last_rate_limit, GitHost, RateLimit};
use crate::shared::types::CommentReactions;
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

/// Whether the rate limit last seen leaves too little to read now.
pub fn rate_low(seen: Option<&RateLimit>, now: DateTime<Utc>) -> bool {
    seen.is_some_and(|r| r.remaining < RESERVE && r.resets_at.is_none_or(|t| t > now))
}

/// Whether a job that last ran at `last` is due again.
pub fn due(last: Option<DateTime<Utc>>, mins: u64, now: DateTime<Utc>) -> bool {
    mins > 0 && last.is_none_or(|t| now - t >= Duration::minutes(mins as i64))
}

/// The findings the listed comments are on, with their counts: a comment
/// is matched to the draft's comment at the same path and line, and only
/// when exactly one is there (two findings on one line are not guessed).
pub fn match_comments(drafted: &[(String, String, u32)], listed: &[CommentReactions]) -> Vec<(String, u32, u32)> {
    let mut out: Vec<(String, u32, u32)> = Vec::new();
    for c in listed {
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
                    eprintln!("insights: reading {job} failed: {e:#}");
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
        eprintln!("insights: {job} not read now: GitHub's rate limit is low");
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

/// Reads the states of the pull requests reviewed in the last 90 days;
/// publishes `insights.outcomes` for each whose state changed.
pub async fn read_pull_states(state: &InsightsState, reads: &GitHubReads) -> anyhow::Result<()> {
    let Some(reviews) = &state.reviews else { return Ok(()) };
    let (records, _) = (reviews.finished_since)(Utc::now() - Duration::days(STATE_DAYS)).await?;
    let pulls = reviewed_pulls(&records);
    let keys: Vec<PullKey> = pulls.values().flat_map(|(repo, ns)| ns.iter().map(|n| pull_key(repo, *n))).collect();
    let stored: HashMap<PullKey, String> = db::pull_states(&state.pool, &keys).await?.into_iter().map(|s| (pull_key(&s.repository, s.number), s.state)).collect();
    for (repo, numbers) in pulls.into_values() {
        if rate_low(last_rate_limit().as_ref(), Utc::now()) {
            eprintln!("insights: stopped reading pull request states: GitHub's rate limit is low");
            break;
        }
        let host = reads.host.clone();
        let name = repo.clone();
        let open = match blocking(move || host.open_pulls(&name)).await {
            Ok(list) => list.into_iter().map(|p| (p.number, p.head_sha)).collect::<HashMap<u64, String>>(),
            Err(e) => {
                eprintln!("insights: the open pull requests of {repo} could not be read: {e:#}");
                continue;
            }
        };
        for n in numbers {
            let before = stored.get(&pull_key(&repo, n));
            let (now_state, head, closed_at) = match open.get(&n) {
                Some(head) => ("open".to_string(), Some(head.clone()), None),
                // Closed or merged before: final unless it is open again.
                None if before.is_some_and(|s| s != "open") => continue,
                None => {
                    if rate_low(last_rate_limit().as_ref(), Utc::now()) {
                        break;
                    }
                    let host = reads.host.clone();
                    let name = repo.clone();
                    match blocking(move || host.pull_state(&name, n)).await {
                        Ok(s) => (s.state, Some(s.head_sha), s.closed_at),
                        Err(e) => {
                            eprintln!("insights: the state of pull request #{n} of {repo} could not be read: {e:#}");
                            continue;
                        }
                    }
                }
            };
            let was = db::set_pull_state(&state.pool, &repo, n, &now_state, head.as_deref(), closed_at).await?;
            if was.as_deref() != Some(now_state.as_str()) {
                state.events.publish("insights.outcomes", json!({"repository": repo, "pull_number": n, "state": now_state}));
            }
        }
    }
    Ok(())
}

/// Reads the reactions on the line comments of the reviews posted in the
/// last `reactions_days`; publishes `insights.reactions` for each review
/// whose counts changed.
pub async fn read_reactions(state: &InsightsState, reads: &GitHubReads) -> anyhow::Result<()> {
    let Some(reviews) = &state.reviews else { return Ok(()) };
    let since = Utc::now() - Duration::days(reads.reactions_days);
    let (records, _) = (reviews.finished_since)(since).await?;
    for r in records.iter().filter(|r| r.status == "done" && r.posted_at.is_some_and(|t| t >= since)) {
        let (Some(posted), Some(repo), Some(number)) = (&r.posted, &r.repository, r.pull_number) else { continue };
        let Some(host_id) = posted.host_review_id else { continue };
        if posted.comments.is_empty() {
            continue;
        }
        if rate_low(last_rate_limit().as_ref(), Utc::now()) {
            eprintln!("insights: stopped reading reactions: GitHub's rate limit is low");
            break;
        }
        let host = reads.host.clone();
        let name = repo.clone();
        let listed = match blocking(move || host.review_comments(&name, number, host_id)).await {
            Ok(l) => l,
            Err(e) => {
                eprintln!("insights: the comments of review {} could not be read: {e:#}", r.id);
                continue;
            }
        };
        let matched = match_comments(&posted.comments, &listed);
        let changed = db::set_reactions(&state.pool, r.id, &matched).await?;
        if !changed.is_empty() {
            state.events.publish("insights.reactions", json!({"review_id": r.id, "findings": changed.len()}));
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
        assert!(rate_low(Some(&seen(100, None)), now));
    }

    #[test]
    fn comments_are_matched_by_place_and_two_on_one_line_are_not_guessed() {
        let drafted = vec![("f-1".to_string(), "a.ts".to_string(), 3), ("f-2".to_string(), "b.ts".to_string(), 7), ("f-3".to_string(), "b.ts".to_string(), 7), ("f-4".to_string(), "c.ts".to_string(), 1)];
        let c = |path: &str, line: Option<u32>, up, down| CommentReactions { path: path.into(), line, up, down };
        let listed = vec![c("a.ts", Some(3), 2, 1), c("b.ts", Some(7), 5, 0), c("b.ts", Some(7), 0, 5), c("z.ts", Some(1), 1, 0), c("c.ts", None, 1, 0)];
        assert_eq!(match_comments(&drafted, &listed), [("f-1".to_string(), 2, 1)]);
        // A comment left out of an edited post is simply not listed.
        assert!(match_comments(&drafted, &[]).is_empty());
    }
}
