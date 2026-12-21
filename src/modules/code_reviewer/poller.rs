//! Automatic review: every `REVIEWER_POLL_SECS`, each repository with
//! automatic review on is asked for its open pull requests, and each one
//! opened since automatic review was switched on that has no review yet is
//! queued (trigger `auto`; posted when it finishes if the repository's
//! `auto_post` is on). Which ones is `model::to_auto_review`. With the
//! repository's `review_new_commits` on, a pull request reviewed here whose
//! head moved since its newest finished review gets a follow-up review of
//! the commits since (`model::to_follow_up`), never while another review
//! of it is queued or running (`db::insert_pull`). One repository's
//! failure is recorded on it and never stops the others.
//! Each queued review is published (`review.queued`), then, once per
//! repository per look, `queue.changed` and `pulls.changed`; a worker is
//! woken only after that, so `review.queued` comes before `review.started`.
//! A look that changed what the repository shows (its first look, a new
//! error or the error gone, reviews queued) is a `repository.changed`; a
//! look that changed only the time is not published.

use super::model::{self, Trigger};
use super::{db, notify, ReviewerState};
use crate::tools::list_pull_requests;
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

pub async fn run(state: Arc<ReviewerState>, every: Duration) {
    loop {
        poll_once(&state).await;
        tokio::time::sleep(every).await;
    }
}

/// One look at every repository with automatic review on.
pub async fn poll_once(state: &Arc<ReviewerState>) {
    let repositories = match db::auto_repositories(&state.pool).await {
        Ok(r) => r,
        Err(e) => {
            eprintln!("automatic review: reading the repositories failed: {e}");
            return;
        }
    };
    for repository in repositories {
        let outcome = one(state, &repository).await;
        if let Ok(n) = outcome {
            if n > 0 {
                eprintln!("automatic review: queued {n} pull request(s) of {}", repository.full_name);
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
            Err(e) => eprintln!("automatic review: saving the look at {} failed: {e}", repository.full_name),
        }
    }
}

/// Queues what is new in one repository; how many, or why it could not
/// look, as a sentence.
async fn one(state: &Arc<ReviewerState>, repository: &db::RepositoryRow) -> Result<usize, String> {
    let Some(since) = repository.auto_since else { return Ok(0) };
    let (host, name) = (state.config.github(), repository.full_name.clone());
    let pulls = tokio::task::spawn_blocking(move || list_pull_requests::list(&host, &name))
        .await
        .map_err(|e| format!("Listing the pull requests stopped unexpectedly: {e}"))?
        .map_err(|e| format!("{e:#}"))?;
    let reviewed = db::reviewed_numbers(&state.pool, repository.id).await.map_err(|e| {
        eprintln!("automatic review: reading the reviews of {} failed: {e}", repository.full_name);
        "Reading this repository's reviews failed.".to_string()
    })?;
    let mut to_queue: Vec<model::QueuedPull> = model::to_auto_review(&pulls, &reviewed, since).into_iter().map(|p| model::queue_pull(repository, p, Trigger::Auto, None, true)).collect();
    // New commits on pull requests reviewed here: a follow-up each.
    if repository.review_new_commits {
        let history = db::pull_history(&state.pool, repository.id).await.map_err(|e| {
            eprintln!("automatic review: reading the reviews of {} failed: {e}", repository.full_name);
            "Reading this repository's reviews failed.".to_string()
        })?;
        for (pull, follows, head) in model::to_follow_up(&pulls, &history) {
            to_queue.push(model::queue_pull(repository, pull, Trigger::Auto, None, true).following(Some((follows, head))));
        }
    }
    let mut queued = 0;
    let mut failed = None;
    for q in to_queue {
        match db::insert_pull(&state.pool, Uuid::new_v4(), &q).await {
            Ok(Some(row)) => {
                queued += 1;
                notify::queued_only(&state.pool, &state.events, row.id, &q.stored, Trigger::Auto.name(), q.follows).await;
            }
            // One was queued meanwhile (the Review button): it covers it.
            Ok(None) => {}
            Err(e) => {
                eprintln!("automatic review: queueing #{} of {} failed: {e}", q.number, repository.full_name);
                failed = Some(format!("Queueing pull request #{} failed.", q.number));
                break;
            }
        }
    }
    // The reviews queued before a failure are still told about and run.
    if queued > 0 {
        notify::queue_changed(&state.pool, &state.events).await;
        state.events.publish("pulls.changed", notify::pulls(repository.id));
        for _ in 0..queued {
            state.queued.notify_one();
        }
    }
    failed.map_or(Ok(queued), Err)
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
