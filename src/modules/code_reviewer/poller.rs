//! Automatic review: every `REVIEWER_POLL_SECS`, each repository with
//! automatic review on is asked for its open pull requests, and each one
//! opened since automatic review was switched on that has no review yet is
//! queued (trigger `auto`; posted when it finishes if the repository's
//! `auto_post` is on). Which ones is `model::to_auto_review`. One
//! repository's failure is recorded on it and never stops the others.

use super::model::{self, Trigger};
use super::{db, ReviewerState};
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
        if let Err(e) = db::set_polled(&state.pool, repository.id, outcome.err().as_deref()).await {
            eprintln!("automatic review: saving the look at {} failed: {e}", repository.full_name);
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
    let mut queued = 0;
    for pull in model::to_auto_review(&pulls, &reviewed, since) {
        let q = model::queue_pull(repository, pull, Trigger::Auto, None, true);
        db::insert_pull(&state.pool, Uuid::new_v4(), &q).await.map_err(|e| {
            eprintln!("automatic review: queueing #{} of {} failed: {e}", pull.number, repository.full_name);
            format!("Queueing pull request #{} failed.", pull.number)
        })?;
        queued += 1;
        state.queued.notify_one();
    }
    Ok(queued)
}
