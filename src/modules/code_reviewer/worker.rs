//! The code reviewer's workers: each claims the oldest queued review, runs
//! it through the pipeline off the async runtime, and stores how it ended.
//! Stage changes and progress travel over a channel to a task that writes
//! them, so the run never waits on the database.

use super::model::{Progress, StoredRequest};
use super::{db, model, ReviewerState};
use crate::pipeline::{self, Request, Source, Stage};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use uuid::Uuid;

enum Report {
    Stage(Stage),
    Progress(pipeline::Progress),
}

pub async fn run(state: Arc<ReviewerState>) {
    loop {
        match db::claim(&state.pool).await {
            Ok(Some(row)) => one(&state, row.id, row.request.0).await,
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

async fn one(state: &Arc<ReviewerState>, id: Uuid, stored: StoredRequest) {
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
        Ok(Ok(done)) => db::finish(&state.pool, id, &done.review, &done.usage, &done.prompts).await,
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
