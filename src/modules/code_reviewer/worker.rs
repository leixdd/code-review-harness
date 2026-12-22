//! The code reviewer's workers: each claims the oldest queued review, runs
//! it through the pipeline off the async runtime, and stores how it ended.
//! Stage changes and progress travel over a channel to a task that writes
//! them, so the run never waits on the database. A pull request review
//! whose row says `post` is posted as it finishes; posting failing never
//! fails the review, and a failed review posts nothing. Each change is
//! published to the event bus once it is written (`notify`).

use super::model::Progress;
use super::{check, db, limits, model, notify, ReviewerState};
use crate::pipeline::{self, Request, Source, Stage};
use crate::shared::types::Since;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

enum Report {
    Stage(Stage),
    Progress(pipeline::Progress),
}

pub async fn run(state: Arc<ReviewerState>) {
    loop {
        let hold = limits::now(&state).await.hold().is_some();
        match db::claim(&state.pool, hold).await {
            Ok(Some(row)) => {
                state.events.publish("review.started", notify::id(row.id));
                notify::queue_changed(&state.pool, &state.events).await;
                let id = row.id;
                one(&state, row).await;
                // However it ended, its commit's check is settled.
                check::ended(&state, id).await;
            }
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

/// What a follow-up compares against: the head the earlier review covered
/// and its findings (`model::earlier_findings`), read when it starts, and
/// only once that review is checked to be a finished review of the same
/// repository and pull request at that head (`model::check_followed`).
async fn since_of(state: &ReviewerState, row: &db::ReviewRow) -> Result<Option<Since>, String> {
    let (Some(earlier), Some(head)) = (row.follows, row.since_sha.as_deref()) else { return Ok(None) };
    let unreadable = "The earlier review this one follows could not be read, so its findings could not be compared.".to_string();
    let found = db::get(&state.pool, earlier).await.map_err(|e| {
        eprintln!("review: reading the earlier review {earlier} failed: {e}");
        unreadable.clone()
    })?;
    let found = found.ok_or_else(|| unreadable.clone())?;
    model::check_followed(row, &found).map_err(str::to_string)?;
    let review = found.result.ok_or(unreadable)?;
    Ok(Some(Since { head: head.to_string(), earlier: model::earlier_findings(earlier, &review.0), unposted: model::unposted_findings(earlier, &review.0), incomplete: model::left_unreviewed(&review.0) }))
}

/// The pipeline's request for a stored one, read when the review starts.
async fn request_of(state: &ReviewerState, row: &db::ReviewRow) -> Result<Request, String> {
    let stored = &row.request.0;
    if let (Some(repo), Some(number)) = (&stored.pull_repo, stored.pull_number) {
        let since = since_of(state, row).await?;
        return Ok(Request { source: Source::Pull { repo: repo.clone(), number, since }, guidelines: stored.guidelines.clone(), checks: stored.checks });
    }
    let source = match (&stored.repo, &stored.diff_file) {
        (Some(name), _) => {
            let path = model::repo_path(&state.repos_dir, name).ok_or_else(|| format!("The checkout \"{name}\" is no longer there."))?;
            Source::Repo { path, base: stored.base.clone().unwrap_or_default(), head: stored.head.clone() }
        }
        (None, Some(file)) => {
            let text = tokio::fs::read_to_string(state.diffs_dir.join(file)).await.map_err(|_| "The pasted diff is no longer there.".to_string())?;
            Source::Diff { text, folder: None }
        }
        (None, None) => return Err("The review names nothing to review.".into()),
    };
    Ok(Request { source, guidelines: stored.guidelines.clone(), checks: stored.checks })
}

async fn one(state: &Arc<ReviewerState>, row: db::ReviewRow) {
    let request = request_of(state, &row).await;
    let (id, stored, post, follows) = (row.id, row.request.0, row.post, row.follows);
    let request = match request {
        Ok(r) => r,
        Err(why) => {
            match db::fail(&state.pool, id, &why, None, None).await {
                Ok(()) => state.events.publish("review.failed", notify::failed(id)),
                Err(e) => eprintln!("review {id}: saving the failure failed: {e}"),
            }
            notify::queue_changed(&state.pool, &state.events).await;
            return;
        }
    };

    let (tx, mut rx) = mpsc::unbounded_channel::<Report>();
    let (pool, events) = (state.pool.clone(), state.events.clone());
    let writer = tokio::spawn(async move {
        let mut progress = Progress::default();
        while let Some(report) = rx.recv().await {
            let (saved, event) = match report {
                Report::Stage(stage) => (db::set_stage(&pool, id, stage.name()).await, ("review.stage", notify::stage(id, stage.name()))),
                Report::Progress(p) => {
                    match p {
                        pipeline::Progress::Guidelines(g) => progress.guidelines = Some(g),
                        pipeline::Progress::Batch { done, total } => (progress.batches_done, progress.batches_total) = (done, total),
                        pipeline::Progress::Check { done, total } => (progress.checks_done, progress.checks_total) = (done, total),
                    }
                    (db::set_progress(&pool, id, &progress).await, ("review.progress", notify::progress(id, &progress)))
                }
            };
            match saved {
                Ok(()) => events.publish(event.0, event.1),
                Err(e) => eprintln!("review {id}: saving its progress failed: {e}"),
            }
        }
    });

    // The vulnerability sources as the Settings page has them now. If they
    // cannot be read the check does not run and the review says so; the
    // server's defaults could switch on a check someone switched off.
    // The models per job as the Settings page has them now, under the
    // environment's (decision 0032); a job that cannot run fails the review
    // with its sentence rather than run on other models than set.
    let config = match super::job_models::config_for_review(state).await {
        // Its repository's rules as they are now. Rules that cannot be read
        // fail the review: without them it could post what a rule holds back.
        Ok(c) => match db::rules_of_review(&state.pool, id).await {
            Ok(rules) => {
                check::started(state, id, rules.as_ref().and_then(|r| r.fail_check_at)).await;
                Ok(pipeline::Config { rules, ..c })
            }
            Err(e) => {
                eprintln!("review {id}: reading its repository's review rules failed: {e}");
                Err("This repository's review rules could not be read, so the review did not run.".to_string())
            }
        },
        Err(why) => Err(why),
    };
    let mut config = match config {
        Ok(c) => c,
        Err(why) => {
            drop(tx);
            let _ = writer.await;
            match db::fail(&state.pool, id, &why, None, None).await {
                Ok(()) => state.events.publish("review.failed", notify::failed(id)),
                Err(e) => eprintln!("review {id}: saving the failure failed: {e}"),
            }
            notify::queue_changed(&state.pool, &state.events).await;
            if let Some(file) = &stored.diff_file {
                let _ = tokio::fs::remove_file(state.diffs_dir.join(file)).await;
            }
            return;
        }
    };
    match db::vulnerability_sources(&state.pool).await {
        Ok(sources) => config.vuln_sources = sources,
        Err(e) => {
            eprintln!("review {id}: reading the vulnerability sources failed, so known vulnerabilities are not checked: {e}");
            config.vuln_sources = Vec::new();
            config.vuln_sources_unreadable = Some("the settings could not be read".into());
        }
    }
    // The decision check's lines (the server's flag, else the profile of
    // the decision model in force, else the instruction file's) were read
    // with the models per job.
    // What the run's output says of the subscription's limits is stored
    // as it is read.
    let reached = Arc::new(AtomicBool::new(false));
    config.cli.on_limits = Some(limits::sink(state, reached.clone()));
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

    // An automatic review the limit stopped before anything was reviewed
    // goes back to the queue and waits there, not reported as failed.
    if reached.load(Ordering::Relaxed) && nothing_done(&result) && limits::now(state).await.hold().is_some() {
        match db::requeue_auto(&state.pool, id).await {
            Ok(true) => {
                eprintln!("review {id}: the subscription's limit is reached, so it waits in the queue for the reset");
                notify::review_queued(&state.pool, &state.events, id, &stored, model::Trigger::Auto.name(), follows, true).await;
                return;
            }
            Ok(false) => {}
            Err(e) => eprintln!("review {id}: putting it back in the queue failed: {e}"),
        }
    }

    // What to publish once the end is written.
    let mut ended: Vec<(&str, serde_json::Value)> = Vec::new();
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
                    Ok(Ok(())) => {
                        let posted = post_now(state, &done.review, pull).await;
                        if let Ok(url) = &posted {
                            (state.automatic)("review.posted", format!("review {id}"), url.clone()).await;
                        }
                        Some(posted)
                    }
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
            ended.push(("review.finished", notify::finished(id, &stored, &done.review, posting.url)));
            if let Some(url) = posting.url {
                ended.push(("review.posted", notify::posted(id, url)));
            }
            if posting.error.is_some() {
                ended.push(("review.post_failed", notify::post_failed(id)));
            }
            db::finish(&state.pool, id, &done.review, &done.usage, &done.prompts, head.as_deref(), posting).await
        }
        Ok(Err(failure)) => {
            ended.push(("review.failed", notify::failed(id)));
            db::fail(&state.pool, id, &failure.error, Some(&failure.usage), Some(&failure.prompts)).await
        }
        Err(e) => {
            let error = format!("the review stopped unexpectedly: {e}");
            ended.push(("review.failed", notify::failed(id)));
            db::fail(&state.pool, id, &error, None, None).await
        }
    };
    match saved {
        Ok(()) => ended.into_iter().for_each(|(kind, data)| state.events.publish(kind, data)),
        Err(e) => eprintln!("review {id}: saving how it ended failed: {e}"),
    }
    notify::queue_changed(&state.pool, &state.events).await;
    // The pasted diff is not kept once its review has ended.
    if let Some(file) = &stored.diff_file {
        let _ = tokio::fs::remove_file(state.diffs_dir.join(file)).await;
    }
}

/// Whether a run ended with no file reviewed and nothing asked of the
/// decision model (paid per call): there is nothing to lose in running it
/// again. A review that got part of the way is kept as it is, incomplete.
fn nothing_done<E>(result: &Result<Result<pipeline::RunResult, pipeline::RunFailure>, E>) -> bool {
    let (reviewed, usage) = match result {
        Ok(Ok(done)) => (!done.review.files_reviewed.is_empty(), &done.usage),
        Ok(Err(failure)) => (false, &*failure.usage),
        Err(_) => return false,
    };
    !reviewed && usage.classifier_by_tool.is_empty()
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
