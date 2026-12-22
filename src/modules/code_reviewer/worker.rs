//! The code reviewer's workers: each claims the oldest queued review, runs
//! it through the pipeline off the async runtime, and stores how it ended.
//! Stage changes and progress travel over a channel to a task that writes
//! them, so the run never waits on the database. A pull request review
//! whose row says `post` is posted as it finishes; posting failing never
//! fails the review, and a failed review posts nothing. Each change is
//! published to the event bus once it is written (`notify`).

use super::model::Progress;
use super::{check, db, limits, model, notify, withdrawals, ReviewerState};
use crate::pipeline::{self, Request, Source, Stage};
use crate::platform::provider::Provider;
use crate::shared::types::{Review, Since};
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
    Ok(Some(since_review(earlier, head, &review.0, row.rest)))
}

/// What a follow-up of `review`, or (`rest`) the review of the files it
/// left out, starts from.
fn since_review(id: uuid::Uuid, head: &str, review: &Review, rest: bool) -> Since {
    Since {
        head: head.to_string(),
        earlier: model::earlier_findings(id, review),
        unposted: model::unposted_findings(id, review),
        incomplete: if rest { model::left_before(review) } else { model::left_unreviewed(review) },
        left_out: review.not_yet_reviewed().into_iter().cloned().collect(),
        rest: rest.then(|| model::rest_of(review)),
    }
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
    let (id, stored, post, follows, auto) = (row.id, row.request.0, row.post, row.follows, row.trigger == model::Trigger::Auto.name());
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
    let refused = Arc::new(AtomicBool::new(false));
    config.cli.on_limits = Some(limits::sink(state, &config.model, refused.clone()));
    let on_claude = config.provider == Provider::ClaudeCli;
    let mut result = tokio::task::spawn_blocking(move || {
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
    // waits in the queue for the reset, not reported as failed.
    if auto && on_claude && refused.load(Ordering::Relaxed) {
        match after_refusal(&result, limits::now(state).await.reached().is_some()) {
            AfterRefusal::Wait => match db::requeue_auto(&state.pool, id).await {
                Ok(true) => {
                    eprintln!("review {id}: the subscription's limit is reached, so it waits in the queue for the reset");
                    notify::review_queued(&state.pool, &state.events, id, &stored, model::Trigger::Auto.name(), follows, true).await;
                    return;
                }
                Ok(false) => {}
                Err(e) => eprintln!("review {id}: putting it back in the queue failed: {e}"),
            },
            AfterRefusal::Fail => result = result.map(refused_for_good),
            AfterRefusal::Keep => {}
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
                        let posted = post_now(state, id, &done.review, pull).await;
                        if let Ok(p) = &posted {
                            (state.automatic)("review.posted", format!("review {id}"), p.html_url.clone()).await;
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
                Some(Ok(p)) => db::Posting { url: Some(&p.html_url), note: p.note(), error: None },
                Some(Err(e)) => db::Posting { error: Some(e), ..db::Posting::default() },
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

type Ran = Result<pipeline::RunResult, pipeline::RunFailure>;

/// What becomes of an automatic review whose calls were refused for a limit.
#[derive(Debug, PartialEq)]
enum AfterRefusal {
    /// Back to the queue, until the reset.
    Wait,
    /// No time to wait for is known: put back, it would only be refused
    /// again, over and over. It fails with the reason.
    Fail,
    /// Something was done: kept as it ended.
    Keep,
}

/// `until_known`: a reached limit's reset is still to come.
fn after_refusal<E>(result: &Result<Ran, E>, until_known: bool) -> AfterRefusal {
    let found = matches!(result, Ok(Ok(done)) if !done.review.findings.is_empty());
    match (nothing_done(result), until_known) {
        (true, true) => AfterRefusal::Wait,
        // What was found without a model (a secret, a vulnerable package) is not thrown away.
        (true, false) if !found => AfterRefusal::Fail,
        _ => AfterRefusal::Keep,
    }
}

/// Whether a run ended with no file reviewed and nothing billed per call
/// (the decision model, a summary on the API): there is nothing to lose in
/// running it again, and nothing the costs would not show. A review that got part of the way is kept as it is, incomplete.
fn nothing_done<E>(result: &Result<Ran, E>) -> bool {
    let (reviewed, usage) = match result {
        // Its ceiling left every file out, and no request was refused: after
        // the reset it would end the same way.
        Ok(Ok(done)) if done.review.cut.as_ref().is_some_and(|c| !c.left_out.is_empty()) && !pipeline::requests_failed(&done.review) => return false,
        Ok(Ok(done)) => (!done.review.files_reviewed.is_empty(), &done.usage),
        Ok(Err(failure)) => (false, &*failure.usage),
        Err(_) => return false,
    };
    let charges = pipeline::record::charges(Some(usage), true);
    !reviewed && usage.classifier_by_tool.is_empty() && charges.billed_usd() == Some(0.0) && charges.given_up == 0
}

/// The run as a failure that says why, with what it used.
fn refused_for_good(ran: Ran) -> Ran {
    let error = "Claude Code refused the review: the subscription's limit is reached, and it gave no time when it resets, so there is nothing to wait for. Start the review by hand once the limit is over.".to_string();
    Err(match ran {
        Ok(done) => pipeline::RunFailure { error, usage: Box::new(done.usage), prompts: Box::new(done.prompts) },
        Err(failure) => pipeline::RunFailure { error, ..failure },
    })
}

/// Posts a finished review as drafted, off the async runtime. The posted
/// review, or why it could not be posted, as a sentence.
pub(super) async fn post_now(state: &ReviewerState, id: uuid::Uuid, review: &Review, pull: &pipeline::PullInfo) -> Result<pipeline::Posted, String> {
    let mut draft = pipeline::draft(review);
    // Not those found again on changed lines: they count again from now on.
    let again = |r: &str, f: &str| review.follow_up.iter().flat_map(|u| &u.already_reported).any(|s| s.lines_changed && s.review_id == r && s.earlier_id == f);
    let mut gone = withdrawals::confirmed(&state.pool, id, review).await.unwrap_or_else(|e| {
        // The drafted line stays, which counts every finding.
        eprintln!("review {id}: reading the withdrawn findings for its summary failed, so it counts them all: {e}");
        Vec::new()
    });
    gone.retain(|(r, f)| !again(r, f));
    model::with_check_line(review, &mut draft, None, id, &gone);
    let (config, pull) = (state.config.clone(), pull.clone());
    match tokio::task::spawn_blocking(move || pipeline::post(&draft, &pull, &config)).await {
        Ok(Ok(posted)) => {
            if let Some(note) = posted.note() {
                eprintln!("posted {}: {note}", posted.html_url);
            }
            Ok(posted)
        }
        Ok(Err(e)) => Err(format!("Posting to the pull request failed: {e:#}")),
        Err(e) => Err(format!("Posting to the pull request stopped unexpectedly: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::usage::Usage;
    use serde_json::json;

    /// A run that ended with these files reviewed and findings.
    fn ended(files: &[&str], findings: usize) -> Result<Ran, ()> {
        let finding = json!({"id": "f-1", "source": "check-secrets", "file": "a.js", "line": 1, "severity": "critical", "title": "t", "comment": "c", "suggestion": null, "check": null});
        let review = json!({"status": "incomplete", "scope": "s", "files_reviewed": files, "findings": vec![finding; findings], "skipped": [], "dropped": 0, "checked": false,
            "guidelines": {"source": "default", "stacks": [], "defaults": [], "notice": null}});
        Ok(Ok(pipeline::RunResult { review: serde_json::from_value(review).unwrap(), usage: Usage::default(), prompts: Default::default(), pull: None }))
    }

    fn failed() -> Result<Ran, ()> {
        Ok(Err(pipeline::RunFailure { error: "no part could be reviewed".into(), usage: Box::default(), prompts: Box::default() }))
    }

    /// The decision model (paid per call) was asked.
    fn paid(mut run: Result<Ran, ()>) -> Result<Ran, ()> {
        let usage = match run.as_mut().unwrap() {
            Ok(done) => &mut done.usage,
            Err(failure) => &mut *failure.usage,
        };
        usage.classifier_by_tool.insert("check-finding".into(), Default::default());
        run
    }

    #[test]
    fn nothing_is_done_only_with_no_file_reviewed_and_nothing_paid() {
        assert!(nothing_done(&ended(&[], 0)) && nothing_done(&ended(&[], 1)) && nothing_done(&failed()));
        assert!(!nothing_done(&ended(&["a.js"], 0)));
        assert!(!nothing_done(&paid(ended(&[], 0))) && !nothing_done(&paid(failed())));
        // A summary on the login is not billed: nothing lost. One on the API is, answered or given up.
        let summary = |on: &str, given_up: u64| {
            let mut usage = Usage { provider: "claude-cli".into(), ..Usage::default() };
            let used = usage.tool("summarize-changes");
            used.add_reply(Some(crate::platform::usage::TokenUsage { prompt_tokens: 1000, completion_tokens: 100 }));
            used.given_up = given_up;
            usage.on_login();
            if on == "api" {
                usage.price_tool("summarize-changes", crate::platform::usage::Prices { input_per_m: 0.3, output_per_m: 1.2, from: "settings".into() });
            }
            nothing_done(&Ok::<Ran, ()>(Err(pipeline::RunFailure { error: String::new(), usage: Box::new(usage), prompts: Box::default() })))
        };
        assert_eq!((summary("login", 0), summary("login", 1), summary("api", 0), summary("api", 1)), (true, true, false, false));
        // A run that stopped unexpectedly is reported, never run again.
        assert!(!nothing_done(&Err::<Ran, _>("panicked")));
    }

    fn cut(files: &[&str], skipped: serde_json::Value) -> Result<Ran, ()> {
        let mut run = ended(files, 0);
        let review = &mut run.as_mut().unwrap().as_mut().unwrap().review;
        review.cut = serde_json::from_value(json!({"limit": {"input_tokens": 5000}, "used": 0.0, "files": 2, "reviewed": files.len(), "left_out": [{"file": "b.md", "why": "documentation"}]})).unwrap();
        review.skipped = serde_json::from_value(skipped).unwrap();
        run
    }

    /// Its ceiling and the subscription's limit are two things: only a
    /// review whose requests the limit refused waits for the reset.
    #[test]
    fn a_review_cut_by_its_ceiling_is_not_put_back_and_one_the_limit_refused_is() {
        // Nothing fitted (and a summary was refused): the same after the reset.
        for run in [cut(&[], json!([])), cut(&["a.js"], json!([]))] {
            assert_eq!((after_refusal(&run, true), after_refusal(&run, false)), (AfterRefusal::Keep, AfterRefusal::Keep));
        }
        // What fitted was sent and refused: nothing is lost by waiting.
        let refused = cut(&[], json!([{"file": "a.js", "reason": "the review request got no usable answer (limit)", "by_design": false}]));
        assert_eq!(after_refusal(&refused, true), AfterRefusal::Wait);
    }

    #[test]
    fn a_follow_up_and_the_rest_start_from_what_the_ceiling_left_out() {
        let Ok(Ok(done)) = cut(&["a.js"], json!([])) else { unreachable!() };
        let mut review = done.review;
        (review.status, review.findings) = (crate::shared::types::Status::Incomplete, Vec::new());
        let id = uuid::Uuid::from_u128(3);
        let names = |s: &Since| s.left_out.iter().map(|f| f.file.clone()).collect::<Vec<_>>();
        let (next, rest) = (since_review(id, "h", &review, false), since_review(id, "h", &review, true));
        // The file left out is known by name: nothing else is unreviewed.
        assert_eq!((names(&next), next.incomplete, next.rest.is_none()), (vec!["b.md".to_string()], false, true));
        let r = rest.rest.as_ref().unwrap();
        assert_eq!((names(&rest), rest.incomplete, r.files.clone(), r.before), (vec!["b.md".to_string()], false, vec!["b.md".to_string()], 1));
        // A request that failed as well: a follow-up of the commits since does
        // not cover it, the rest does.
        review.skipped = serde_json::from_value(json!([{"file": "c.js", "reason": "failed", "by_design": false}])).unwrap();
        let (next, rest) = (since_review(id, "h", &review, false), since_review(id, "h", &review, true));
        assert_eq!((next.incomplete, rest.incomplete, rest.rest.unwrap().files), (true, false, vec!["b.md".to_string(), "c.js".to_string()]));
    }

    #[test]
    fn a_refused_review_waits_for_a_known_reset_and_else_fails_with_the_reason() {
        for run in [ended(&[], 0), failed()] {
            assert_eq!((after_refusal(&run, true), after_refusal(&run, false)), (AfterRefusal::Wait, AfterRefusal::Fail));
            let Ok(Err(f)) = run.map(refused_for_good) else { panic!("not a failure") };
            assert!(f.error.contains("limit is reached") && f.error.contains("no time when it resets"));
        }
        for kept in [ended(&["a.js"], 0), paid(ended(&[], 0)), paid(failed()), Err(())] {
            assert_eq!((after_refusal(&kept, true), after_refusal(&kept, false)), (AfterRefusal::Keep, AfterRefusal::Keep));
        }
        // What was found without a model is reported, not lost.
        assert_eq!((after_refusal(&ended(&[], 1), true), after_refusal(&ended(&[], 1), false)), (AfterRefusal::Wait, AfterRefusal::Keep));
    }
}
