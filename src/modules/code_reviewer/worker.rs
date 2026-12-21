//! The code reviewer's workers: each claims the oldest queued review, runs
//! it through the pipeline off the async runtime, and stores how it ended.
//! Stage changes and progress travel over a channel to a task that writes
//! them, so the run never waits on the database. A pull request review
//! whose row says `post` is posted as it finishes; posting failing never
//! fails the review, and a failed review posts nothing.

use super::model::{Progress, StoredRequest};
use super::{db, model, ReviewerState};
use crate::pipeline::{self, Request, Source, Stage};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

enum Report {
    Stage(Stage),
    Progress(pipeline::Progress),
}

pub async fn run(state: Arc<ReviewerState>) {
    loop {
        match db::claim(&state.pool).await {
            Ok(Some(row)) => one(&state, row).await,
            Ok(None) => {
                // Woken when a review is queued; the timeout covers a wake
                // that another worker took and rows requeued elsewhere.
                let _ = tokio::time::timeout(Duration::from_secs(5), state.queued.notified()).await;
            }
            Err(e) => {
                eprintln!("claiming a review failed: {e}");
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        }
    }
}

/// The pipeline's request for a stored one, read when the review starts.
async fn request_of(state: &ReviewerState, stored: &StoredRequest) -> Result<Request, String> {
    if let (Some(repo), Some(number)) = (&stored.pull_repo, stored.pull_number) {
        return Ok(Request { source: Source::Pull { repo: repo.clone(), number }, guidelines: stored.guidelines.clone(), checks: stored.checks });
    }
    let source = match (&stored.repo, &stored.diff_file) {
        (Some(name), _) => {
            let path = model::repo_path(&state.repos_dir, name).ok_or_else(|| format!("The checkout \"{name}\" is no longer there."))?;
            Source::Repo { path, base: stored.base.clone().unwrap_or_default(), head: stored.head.clone() }
        }
        (None, Some(file)) => {
            let text = tokio::fs::read_to_string(state.diffs_dir.join(file)).await.map_err(|_| "The pasted diff is no longer there.".to_string())?;
            Source::Diff { text }
        }
        (None, None) => return Err("The review names nothing to review.".into()),
    };
    Ok(Request { source, guidelines: stored.guidelines.clone(), checks: stored.checks })
}

async fn one(state: &Arc<ReviewerState>, row: db::ReviewRow) {
    let (id, stored, post) = (row.id, row.request.0, row.post);
    let request = match request_of(state, &stored).await {
        Ok(r) => r,
        Err(why) => {
            if let Err(e) = db::fail(&state.pool, id, &why, None, None).await {
                eprintln!("review {id}: saving the failure failed: {e}");
            }
            return;
        }
    };

    let (tx, mut rx) = mpsc::unbounded_channel::<Report>();
    let pool = state.pool.clone();
    let writer = tokio::spawn(async move {
        let mut progress = Progress::default();
        while let Some(report) = rx.recv().await {
            let saved = match report {
                Report::Stage(stage) => db::set_stage(&pool, id, stage.name()).await,
                Report::Progress(p) => {
                    match p {
                        pipeline::Progress::Guidelines(g) => progress.guidelines = Some(g),
                        pipeline::Progress::Batch { done, total } => (progress.batches_done, progress.batches_total) = (done, total),
                        pipeline::Progress::Check { done, total } => (progress.checks_done, progress.checks_total) = (done, total),
                    }
                    db::set_progress(&pool, id, &progress).await
                }
            };
            if let Err(e) = saved {
                eprintln!("review {id}: saving its progress failed: {e}");
            }
        }
    });

    let config = state.config.clone();
    let result = tokio::task::spawn_blocking(move || {
        let progress_tx = tx.clone();
        pipeline::run(
            &request,
            &config,
            &mut |stage| {
                let _ = tx.send(Report::Stage(stage));
            },
            &move |p| {
                let _ = progress_tx.send(Report::Progress(p));
            },
        )
    })
    .await;
    // Every report is written before the end is, so the end is never
    // overwritten by a late stage.
    let _ = writer.await;

    let saved = match result {
        Ok(Ok(done)) => {
            let head = done.pull.as_ref().map(|p| p.head_sha.clone());
            let posted = match (&done.pull, post) {
                // Only while its repository is still connected, read again now.
                // Removing a repository also turns `post` off for its running
                // reviews, so one claimed as it was removed does not post
                // either. One window is left, and accepted: a removal after
                // this read and before GitHub answers; that review is posted.
                (Some(pull), true) => match db::repository_of(&state.pool, id).await.map(model::may_post_automatically) {
                    Ok(Ok(())) => Some(post_now(state, &done.review, pull).await),
                    Ok(Err(why)) => Some(Err(why.to_string())),
                    Err(e) => {
                        eprintln!("review {id}: reading its repository before posting failed: {e}");
                        Some(Err("Not posted: whether its repository is still connected could not be read.".to_string()))
                    }
                },
                _ => None,
            };
            let posting = match &posted {
                Some(Ok(url)) => db::Posting { url: Some(url), error: None },
                Some(Err(e)) => db::Posting { url: None, error: Some(e) },
                None => db::Posting::default(),
            };
            db::finish(&state.pool, id, &done.review, &done.usage, &done.prompts, head.as_deref(), posting).await
        }
        Ok(Err(failure)) => db::fail(&state.pool, id, &failure.error, Some(&failure.usage), Some(&failure.prompts)).await,
        Err(e) => db::fail(&state.pool, id, &format!("the review stopped unexpectedly: {e}"), None, None).await,
    };
    if let Err(e) = saved {
        eprintln!("review {id}: saving how it ended failed: {e}");
    }
    // The pasted diff is not kept once its review has ended.
    if let Some(file) = &stored.diff_file {
        let _ = tokio::fs::remove_file(state.diffs_dir.join(file)).await;
    }
}

/// Posts a finished review as drafted, off the async runtime. The posted
/// review's address, or why it could not be posted, as a sentence.
async fn post_now(state: &ReviewerState, review: &crate::shared::types::Review, pull: &pipeline::PullInfo) -> Result<String, String> {
    let (config, review, pull) = (state.config.clone(), review.clone(), pull.clone());
    match tokio::task::spawn_blocking(move || pipeline::post(&pipeline::draft(&review), &pull, &config)).await {
        Ok(Ok(posted)) => {
            if !posted.inline {
                eprintln!("posted {} with the line comments in the summary: GitHub would not take them on lines", posted.html_url);
            }
            Ok(posted.html_url)
        }
        Ok(Err(e)) => Err(format!("Posting to the pull request failed: {e:#}")),
        Err(e) => Err(format!("Posting to the pull request stopped unexpectedly: {e}")),
    }
}
