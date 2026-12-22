//! Automatic review: every `REVIEWER_POLL_SECS`, each repository with
//! automatic review on is asked for its open pull requests, and each one
//! opened since automatic review was switched on that has no review yet is
//! queued (trigger `auto`; posted when it finishes if the repository's
//! `auto_post` is on). Which ones is `model::to_auto_review`. With the
//! repository's `review_new_commits` on, a pull request reviewed here whose
//! head moved since its newest finished review gets a follow-up review of
//! the commits since (`model::to_follow_up`), never while another review
//! of it is queued or running (`db::insert_pull`). A pull request the
//! repository's rules skip (`model::auto_skips`: a draft, a bot's, another
//! base branch) is not queued and not recorded anywhere, so the first look
//! after the rule no longer applies takes it. One repository's
//! failure is recorded on it and never stops the others.
//! Each queued review is published (`review.queued`), then, once per
//! repository per look, `queue.changed` and `pulls.changed`; a worker is
//! woken only after that, so `review.queued` comes before `review.started`.
//! A look that changed what the repository shows (its first look, a new
//! error or the error gone, reviews queued) is a `repository.changed`; a
//! look that changed only the time is not published.
//!
//! Before each look the poller asks the gate the shell handed over ("may
//! automatic reviews be queued now?", the costs module's budget). While the
//! answer is no, nothing is queued and GitHub is not asked: the pull
//! requests are not marked in any way, so the first look after the answer
//! turns to yes queues them. A change of the answer is published as
//! `repository.changed` for each repository with automatic review on, so
//! its page says why automatic review is paused.
//!
//! Where GitHub says itself that a pull request changed (`webhooks`), that
//! one is looked at as soon as it does, by the same `queue_new` as here, one
//! look of a repository at a time; the poller goes on beside it, less often.
//!
//! After each look the replies to the harness's comments are looked for, in
//! the repositories that ask for answers (`replies::look`).

use super::model::{self, Trigger};
use super::{check, db, limits, notify, replies, webhooks, ReviewerState};
use crate::platform::log;
use crate::shared::types::PullRequest;
use crate::tools::list_pull_requests;
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

pub async fn run(state: Arc<ReviewerState>, every: Duration) {
    loop {
        poll_once(&state).await;
        replies::look(&state).await;
        tokio::time::sleep(every).await;
    }
}

/// One look at every repository with automatic review on.
pub async fn poll_once(state: &Arc<ReviewerState>) {
    let repositories = match db::auto_repositories(&state.pool).await {
        Ok(r) => r,
        Err(e) => {
            log::error("poll.read_failed", "the repositories could not be read").reason(e).write();
            return;
        }
    };
    let paused = state.auto_paused_now().await;
    let changed = {
        let mut seen = state.auto_paused.lock().unwrap_or_else(|e| e.into_inner());
        let changed = *seen != paused;
        seen.clone_from(&paused);
        changed
    };
    if changed {
        if paused.is_some() {
            log::warn("poll.paused", "automatic review is paused: the repositories' pages say why").write();
        } else {
            log::info("poll.resumed", "automatic review goes on again").write();
        }
        for repository in &repositories {
            state.events.publish("repository.changed", notify::repository(repository.id));
        }
    }
    if paused.is_some() {
        // One for each repository, as every other look is counted.
        repositories.iter().for_each(|_| state.counters.poll("paused"));
        return;
    }
    let quiet = webhooks::left_out(state).await;
    for repository in repositories.into_iter().filter(|r| !quiet.contains(&r.id)) {
        let look = webhooks::look_begins(state, repository.id).await;
        let outcome = one(state, &repository).await.map(|n| n.queued.len());
        look.ended(state, matches!(outcome, Ok(0))).await;
        state.counters.poll(match &outcome {
            Ok(0) => "nothing_new",
            Ok(_) => "queued",
            Err(_) => "failed",
        });
        log::debug("poll.looked", "a repository was looked at").repository(&repository.full_name).word("status", if outcome.is_ok() { "done" } else { "failed" }).write();
        if let Ok(n) = outcome {
            if n > 0 {
                log::info("poll.queued", "pull requests were queued").repository(&repository.full_name).count("reviews", n as u64).write();
            }
        }
        let queued = *outcome.as_ref().unwrap_or(&0);
        let error = outcome.err();
        match db::set_polled(&state.pool, repository.id, error.as_deref()).await {
            Ok(()) => {
                if worth_telling(&repository, error.as_deref(), queued) {
                    state.events.publish("repository.changed", notify::repository(repository.id));
                }
            }
            Err(e) => log::error("poll.write_failed", "saving a look failed").repository(&repository.full_name).reason(e).write(),
        }
    }
}

/// Queues what is new in one repository; what, or why it could not look,
/// as a sentence.
pub(super) async fn one(state: &Arc<ReviewerState>, repository: &db::RepositoryRow) -> Result<Found, String> {
    // Automatic review off: GitHub is not asked (`poll_once` leaves such a
    // repository out already).
    if repository.auto_since.is_none() {
        return Ok(Found::default());
    }
    let (host, name) = (state.config.github(), repository.full_name.clone());
    let pulls = tokio::task::spawn_blocking(move || list_pull_requests::list(&host, &name))
        .await
        .map_err(|e| {
            log::error("poll.stopped", "listing the pull requests stopped unexpectedly").repository(&repository.full_name).reason(&e).write();
            format!("Listing the pull requests stopped unexpectedly: {e}")
        })?
        .map_err(|e| {
            let why = format!("{e:#}");
            // Once for each reason: GitHub may be away for hours.
            let line = if repository.last_error.as_deref() == Some(why.as_str()) { log::debug } else { log::warn };
            line("poll.github_failed", "the pull requests could not be read").repository(&repository.full_name).reason(&e).write();
            why
        })?;
    queue_new(state, repository, &pulls).await
}

/// What a look queued, and what it judged by.
#[derive(Debug, Default)]
pub(super) struct Found {
    pub queued: Vec<Uuid>,
    /// One it would have queued had a review of it queued or running.
    pub in_flight: bool,
    pub reviewed: Vec<i32>,
    pub history: Vec<db::PullHistory>,
    /// Why automatic reviews wait now for the subscription's limit, those
    /// queued here too.
    pub held: Option<limits::Hold>,
}

/// Queues what is new among these open pull requests, as GitHub gave them
/// now: the one place where automatic review is decided, for a whole look
/// and for the one pull request a webhook named. Called with the
/// repository's look held (`webhooks::look_begins`).
pub(super) async fn queue_new(state: &Arc<ReviewerState>, repository: &db::RepositoryRow, pulls: &[PullRequest]) -> Result<Found, String> {
    let Some(since) = repository.auto_since else { return Ok(Found::default()) };
    let reviewed = db::reviewed_numbers(&state.pool, repository.id).await.map_err(|e| {
        log::error("poll.read_failed", "a repository's reviews could not be read").repository(&repository.full_name).reason(e).write();
        "Reading this repository's reviews failed.".to_string()
    })?;
    let history = if repository.review_new_commits {
        db::pull_history(&state.pool, repository.id).await.map_err(|e| {
            log::error("poll.read_failed", "a repository's reviews could not be read").repository(&repository.full_name).reason(e).write();
            "Reading this repository's reviews failed.".to_string()
        })?
    } else {
        Vec::new()
    };
    let held = limits::now(state).await.hold();
    let mut queued = Vec::new();
    let mut in_flight = false;
    let mut failed = None;
    for q in to_queue(repository, pulls, &reviewed, &history, since) {
        match db::insert_pull(&state.pool, Uuid::new_v4(), &q).await {
            Ok(db::Queued::Inserted(row)) => {
                queued.push(row.id);
                check::queued(state, &row, repository.rules.0.fail_check_at).await;
                notify::queued_only(&state.pool, &state.events, row.id, &q.stored, Trigger::Auto.name(), row.follows, held.is_some()).await;
            }
            // One was queued meanwhile (the Review button), or a review
            // finished at this head meanwhile: nothing to do.
            Ok(db::Queued::InFlight) => in_flight = true,
            Ok(db::Queued::NothingNew(_)) => {}
            Err(e) => {
                log::error("poll.queue_failed", "queueing a pull request failed").repository(&repository.full_name).pull(q.number).reason(e).write();
                failed = Some(format!("Queueing pull request #{} failed.", q.number));
                break;
            }
        }
    }
    // The reviews queued before a failure are still told about and run.
    if !queued.is_empty() {
        notify::queue_changed(&state.pool, &state.events).await;
        state.events.publish("pulls.changed", notify::pulls(repository.id));
        for _ in &queued {
            state.queued.notify_one();
        }
    }
    failed.map_or(Ok(Found { queued, in_flight, reviewed, history, held }), Err)
}

/// What one look queues: a first review of each pull request opened since
/// `auto_since` with none (`model::to_auto_review`), and, with the
/// repository's `review_new_commits` on, a follow-up of each pull request
/// reviewed here whose head moved (`model::to_follow_up`; the review it
/// follows is chosen when it is inserted). `history` is empty when the
/// switch is off. None the repository's rules skip.
fn to_queue(repository: &db::RepositoryRow, pulls: &[PullRequest], reviewed: &[i32], history: &[db::PullHistory], since: chrono::DateTime<chrono::Utc>) -> Vec<model::QueuedPull> {
    let pulls: Vec<PullRequest> = pulls.iter().filter(|p| model::auto_skips(&repository.rules.0, p).is_empty()).cloned().collect();
    let mut out: Vec<model::QueuedPull> = model::to_auto_review(&pulls, reviewed, since).into_iter().map(|p| model::queue_pull(repository, p, Trigger::Auto, None, true)).collect();
    if repository.review_new_commits {
        for (pull, _, _) in model::to_follow_up(&pulls, history) {
            out.push(model::queue_pull(repository, pull, Trigger::Auto, None, true).following());
        }
    }
    out
}

/// Whether a look changed what the repository shows, apart from the time
/// of the look: its first look, its error, or reviews queued.
fn worth_telling(before: &db::RepositoryRow, error: Option<&str>, queued: usize) -> bool {
    before.last_polled_at.is_none() || before.last_error.as_deref() != error || queued > 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_look_queues_first_reviews_and_follow_ups_only_with_the_switch_on() {
        let now = chrono::Utc::now();
        let mut r = db::RepositoryRow { id: Uuid::nil(), full_name: "o/n".into(), auto_review: true, auto_since: Some(now), auto_post: true, last_polled_at: None, last_error: None, created_at: now, reviews: 0, review_new_commits: true, replies_error: None, rules: Default::default() };
        let pull = |number: u64, head: char| PullRequest { number, title: "t".into(), author: "a".into(), author_is_bot: false, draft: false, head_sha: head.to_string().repeat(40), base_ref: "main".into(), head_ref: "f".into(), html_url: "u".into(), created_at: now, updated_at: now };
        let old = "a".repeat(40);
        // #1 new since the switch; #2 reviewed at an older head; #3 reviewed, a review running; #4 reviewed and failed at this head.
        let pulls = [pull(1, 'b'), pull(2, 'c'), pull(3, 'd'), pull(4, 'e')];
        let h = |n: i32, in_flight: bool, newest: String| db::PullHistory { pr_number: n, in_flight, newest_head: Some(newest), done_id: Some(Uuid::nil()), done_head: Some(old.clone()) };
        let history = [h(2, false, old.clone()), h(3, true, old.clone()), h(4, false, "e".repeat(40))];
        let got: Vec<(i32, bool)> = to_queue(&r, &pulls, &[2, 3, 4], &history, now).iter().map(|q| (q.number, q.follow)).collect();
        assert_eq!(got, [(1, false), (2, true)]);
        // The switch off: first reviews only, never a follow-up.
        r.review_new_commits = false;
        let got: Vec<(i32, bool)> = to_queue(&r, &pulls, &[2, 3, 4], &history, now).iter().map(|q| (q.number, q.follow)).collect();
        assert_eq!(got, [(1, false)]);
    }

    #[test]
    fn a_look_skips_what_the_rules_skip_and_takes_a_draft_once_it_is_ready() {
        let now = chrono::Utc::now();
        let mut r = db::RepositoryRow { id: Uuid::nil(), full_name: "o/n".into(), auto_review: true, auto_since: Some(now), auto_post: true, last_polled_at: None, last_error: None, created_at: now, reviews: 0, review_new_commits: true, replies_error: None, rules: Default::default() };
        let pull = |number: u64, head: char| PullRequest { number, title: "t".into(), author: "a".into(), author_is_bot: false, draft: false, head_sha: head.to_string().repeat(40), base_ref: "main".into(), head_ref: "f".into(), html_url: "u".into(), created_at: now, updated_at: now };
        let old = "a".repeat(40);
        let history = [db::PullHistory { pr_number: 5, in_flight: false, newest_head: Some(old.clone()), done_id: Some(Uuid::nil()), done_head: Some(old) }];
        // #1 a draft, #2 a bot's, #3 into develop, #4 plain, #5 reviewed with new commits, now a draft.
        let mut pulls = [PullRequest { draft: true, ..pull(1, 'b') }, PullRequest { author_is_bot: true, ..pull(2, 'b') }, PullRequest { base_ref: "develop".into(), ..pull(3, 'b') }, pull(4, 'b'), PullRequest { draft: true, ..pull(5, 'b') }];
        let got = |r: &db::RepositoryRow, pulls: &[PullRequest]| to_queue(r, pulls, &[5], &history, now).iter().map(|q| (q.number, q.follow)).collect::<Vec<_>>();
        // The defaults, as before the rules: all but the drafts.
        assert_eq!(got(&r, &pulls), [(2, false), (3, false), (4, false)]);
        r.rules.0.base_branches = vec!["main".into()];
        r.rules.0.skip_bots = true;
        assert_eq!(got(&r, &pulls), [(4, false)]);
        // Ready: taken on the next look, the first review and the follow-up.
        pulls[0].draft = false;
        pulls[4].draft = false;
        assert_eq!(got(&r, &pulls), [(1, false), (4, false), (5, true)]);
        r.rules = Default::default();
        r.rules.0.skip_drafts = false;
        pulls[0].draft = true;
        assert_eq!(got(&r, &pulls), [(1, false), (2, false), (3, false), (4, false), (5, true)]);
    }

    #[test]
    fn a_look_that_changed_only_its_time_is_not_published() {
        let now = chrono::Utc::now();
        let r = db::RepositoryRow {
            id: Uuid::nil(),
            full_name: "o/n".into(),
            auto_review: true,
            auto_since: Some(now),
            auto_post: false,
            last_polled_at: Some(now),
            last_error: None,
            created_at: now,
            reviews: 0,
            review_new_commits: true,
            replies_error: None,
            rules: Default::default(),
        };
        assert!(!worth_telling(&r, None, 0));
        assert!(worth_telling(&r, None, 1));
        assert!(worth_telling(&r, Some("GitHub said no."), 0));
        assert!(worth_telling(&db::RepositoryRow { last_polled_at: None, ..r.clone() }, None, 0));
        let failing = db::RepositoryRow { last_error: Some("GitHub said no.".into()), ..r };
        assert!(!worth_telling(&failing, Some("GitHub said no."), 0));
        assert!(worth_telling(&failing, None, 0));
    }
}
