//! The code reviewer's workers: each claims the oldest queued review, runs
//! it through the pipeline off the async runtime, and stores how it ended.
//! Stage changes and progress travel over a channel to a task that writes
//! them, so the run never waits on the database. A pull request review
//! whose row says `post` is posted as it finishes; posting failing never
//! fails the review, and a failed review posts nothing. Each change is
//! published to the event bus once it is written (`notify`).

use super::model::Progress;
use super::{check, db, limits, model, notify, observed, withdrawals, ReviewerState};
use crate::pipeline::{self, Request, Source, Stage};
use crate::platform::log::{self, Reason, Told};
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
                log::error("review.claim_failed", "claiming a review failed").reason(e).write();
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        }
    }
}

/// What a follow-up compares against: the head the earlier review covered
/// and its findings (`model::earlier_findings`), read when it starts, and
/// only once that review is checked to be a finished review of the same
/// repository and pull request at that head (`model::check_followed`).
async fn since_of(state: &ReviewerState, row: &db::ReviewRow) -> Result<Option<Since>, Told> {
    let (Some(earlier), Some(head)) = (row.follows, row.since_sha.as_deref()) else { return Ok(None) };
    let unreadable = Told::ours("The earlier review this one follows could not be read, so its findings could not be compared.", &[]);
    let found = db::get(&state.pool, earlier).await.map_err(|e| {
        log::error("review.read_failed", "the earlier review could not be read").review(row.id).id("follows", earlier).reason(e).write();
        unreadable.clone()
    })?;
    let found = found.ok_or_else(|| unreadable.clone())?;
    model::check_followed(row, &found).map_err(|why| Told::ours(why, &[]))?;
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
async fn request_of(state: &ReviewerState, row: &db::ReviewRow) -> Result<Request, Told> {
    let stored = &row.request.0;
    if let (Some(repo), Some(number)) = (&stored.pull_repo, stored.pull_number) {
        let since = since_of(state, row).await?;
        return Ok(Request { source: Source::Pull { repo: repo.clone(), number, since }, guidelines: stored.guidelines.clone(), checks: stored.checks });
    }
    let source = match (&stored.repo, &stored.diff_file) {
        (Some(name), _) => {
            let path = model::repo_path(&state.repos_dir, name).ok_or_else(|| Told::instead("the checkout is no longer there", &[], format!("The checkout \"{name}\" is no longer there.")))?;
            Source::Repo { path, base: stored.base.clone().unwrap_or_default(), head: stored.head.clone() }
        }
        (None, Some(file)) => {
            let text = tokio::fs::read_to_string(state.diffs_dir.join(file)).await.map_err(|e| Told::instead("the pasted diff could not be read: {}", &[&e.why()], "The pasted diff is no longer there."))?;
            Source::Diff { text, folder: None }
        }
        (None, None) => return Err(Told::ours("The review names nothing to review.", &[])),
    };
    Ok(Request { source, guidelines: stored.guidelines.clone(), checks: stored.checks })
}

async fn one(state: &Arc<ReviewerState>, row: db::ReviewRow) {
    let told = observed::began(&row);
    let request = request_of(state, &row).await;
    let (id, stored, post, follows, auto) = (row.id, row.request.0, row.post, row.follows, row.trigger == model::Trigger::Auto.name());
    let request = match request {
        Ok(r) => r,
        Err(why) => {
            match db::fail(&state.pool, id, &why.to_string(), None, None).await {
                Ok(()) => state.events.publish("review.failed", notify::failed(id)),
                Err(e) => log::error("review.write_failed", "saving the failure failed").review(id).reason(e).write(),
            }
            told.ended(&state.counters, told.failed(None, &why));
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
                Err(e) => log::error("review.write_failed", "saving its progress failed").review(id).reason(e).write(),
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
                log::error("review.read_failed", "its repository's review rules could not be read").review(id).reason(e).write();
                Err(Told::ours("This repository's review rules could not be read, so the review did not run.", &[]))
            }
        },
        Err(why) => Err(why),
    };
    let mut config = match config {
        Ok(c) => c,
        Err(why) => {
            drop(tx);
            let _ = writer.await;
            match db::fail(&state.pool, id, &why.to_string(), None, None).await {
                Ok(()) => state.events.publish("review.failed", notify::failed(id)),
                Err(e) => log::error("review.write_failed", "saving the failure failed").review(id).reason(e).write(),
            }
            told.ended(&state.counters, told.failed(None, &why));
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
            log::error("review.read_failed", "the vulnerability sources could not be read, so known vulnerabilities are not checked").review(id).reason(e).write();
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
    config.cli.limits_known = Some(limits::last_read(state));
    let on_claude = config.provider == Provider::ClaudeCli;
    let mut result = tokio::task::spawn_blocking(move || {
        let _review = log::about(id).here();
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
    // Refused itself, or not asked since another review just was.
    let limited = match &result {
        Ok(Ok(done)) => done.review.limited.as_ref().filter(|l| l.files > 0),
        _ => None,
    };
    if auto && on_claude && (limited.is_some() || refused.load(Ordering::Relaxed)) {
        // A reset that has come meanwhile is one to go on after as well.
        let known = limited.is_some_and(|l| l.until.is_some()) || limits::now(state).await.reached().is_some();
        match after_refusal(&result, known) {
            AfterRefusal::Wait => match db::requeue_auto(&state.pool, id).await {
                Ok(true) => {
                    if let Ok(run) = &result {
                        told.put_back(&state.counters, run.as_ref().map_or_else(|f| &*f.usage, |done| &done.usage));
                    }
                    log::info("review.waits", "the subscription's limit is reached, so it waits in the queue for the reset").review(id).write();
                    notify::review_queued(&state.pool, &state.events, id, &stored, model::Trigger::Auto.name(), follows, true).await;
                    return;
                }
                Ok(false) => {}
                Err(e) => log::error("review.write_failed", "putting it back in the queue failed").review(id).reason(e).write(),
            },
            AfterRefusal::Fail => result = result.map(refused_for_good),
            AfterRefusal::Keep => {}
        }
    }

    // What to publish once the end is written.
    let mut ended: Vec<(&str, serde_json::Value)> = Vec::new();
    let end;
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
                        log::error("review.read_failed", "its repository could not be read before posting").review(id).reason(e).write();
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
            end = told.done(&done);
            db::finish(&state.pool, id, &done.review, &done.usage, &done.prompts, head.as_deref(), posting).await
        }
        Ok(Err(failure)) => {
            ended.push(("review.failed", notify::failed(id)));
            end = told.failed(Some(&failure.usage), &failure.why);
            db::fail(&state.pool, id, &failure.error, Some(&failure.usage), Some(&failure.prompts)).await
        }
        Err(e) => {
            let error = format!("the review stopped unexpectedly: {e}");
            ended.push(("review.failed", notify::failed(id)));
            end = told.failed(None, &e);
            db::fail(&state.pool, id, &error, None, None).await
        }
    };
    match saved {
        Ok(()) => ended.into_iter().for_each(|(kind, data)| state.events.publish(kind, data)),
        Err(e) => log::error("review.write_failed", "saving how it ended failed").review(id).reason(e).write(),
    }
    // It ended, whether or not that could be saved.
    told.ended(&state.counters, end);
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
        // Its ceiling left files out, and no request was refused: after the
        // reset it would end the same way.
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
    let error = "Claude Code refused the review: the subscription's limit is reached, and it gave no time when it resets, so there is nothing to wait for. Start the review by hand once the limit is over.";
    let (error, why) = (error.to_string(), error.why());
    Err(match ran {
        Ok(done) => pipeline::RunFailure { error, why, usage: Box::new(done.usage), prompts: Box::new(done.prompts) },
        Err(failure) => pipeline::RunFailure { error, why, ..failure },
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
        log::warn("review.withdrawn_not_read", "reading the withdrawn findings for the posted summary failed, so it counts them all").review(id).reason(e).write();
        Vec::new()
    });
    gone.retain(|(r, f)| !again(r, f));
    model::with_check_line(review, &mut draft, None, id, &gone);
    let (config, pull) = (state.config.clone(), pull.clone());
    let (pull_repo, pull_number) = (pull.repo.clone(), pull.number);
    match tokio::task::spawn_blocking(move || pipeline::post(&draft, &pull, &config)).await {
        Ok(Ok(posted)) => {
            if let Some(note) = posted.note() {
                log::warn("review.posted_with_note", "GitHub refused the review as it was, and took it in a simpler form").review(id).repository(&pull_repo).pull(pull_number).word("note", note).write();
            }
            Ok(posted)
        }
        Ok(Err(e)) => {
            log::warn("review.not_posted", "a review could not be posted").review(id).repository(&pull_repo).pull(pull_number).reason(&e).write();
            Err(format!("Posting to the pull request failed: {e:#}"))
        }
        Err(e) => {
            log::error("review.not_posted", "posting a review stopped unexpectedly").review(id).repository(&pull_repo).pull(pull_number).reason(&e).write();
            Err(format!("Posting to the pull request stopped unexpectedly: {e}"))
        }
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
        Ok(Err(pipeline::RunFailure { error: "no part could be reviewed".into(), why: Default::default(), usage: Box::default(), prompts: Box::default() }))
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
            nothing_done(&Ok::<Ran, ()>(Err(pipeline::RunFailure { error: String::new(), why: Default::default(), usage: Box::new(usage), prompts: Box::default() })))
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

    /// The counters after each end, through `one`: done, failed, put back in
    /// the queue, and an end that could not be saved. Each once, and what the
    /// calls used in every case. `claude` is a script; only when
    /// `REVIEWER_TEST_DATABASE_URL` names a database.
    #[cfg(unix)]
    #[test]
    fn every_end_is_counted_once_also_when_it_cannot_be_saved() {
        use std::os::unix::fs::PermissionsExt;
        let Ok(url) = std::env::var("REVIEWER_TEST_DATABASE_URL") else { return };
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let schema = format!("ends_{}", uuid::Uuid::new_v4().simple());
            let mut state = Arc::try_unwrap(super::super::check::tests::module(&url, &schema, Default::default()).await).ok().unwrap();
            let pool = state.pool.clone();
            let dir = std::env::temp_dir().join(&schema);
            std::fs::create_dir_all(&dir).unwrap();
            let claude = dir.join("claude");
            state.config.cli.claude_bin = claude.display().to_string();
            let answers = move |events: &[serde_json::Value]| {
                let lines: Vec<String> = events.iter().map(|e| format!("echo '{e}'\n")).collect();
                std::fs::write(&claude, format!("#!/bin/sh\ncat > /dev/null\n{}", lines.concat())).unwrap();
                std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
            };
            state.config.jobs.globals.provider = Some(Provider::ClaudeCli);
            state.diffs_dir = dir.clone();
            let state = Arc::new(state);
            let review = |n: u32, auto: bool, file: bool| {
                let (state, name) = (state.clone(), format!("{n}.diff"));
                if file {
                    std::fs::write(dir.join(&name), "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1 +1 @@\n-fn a() {}\n+fn b() {}\n").unwrap();
                }
                async move {
                    let id = uuid::Uuid::new_v4();
                    let stored = model::StoredRequest { repo: None, base: None, head: None, diff_file: Some(name), guidelines: None, checks: false, pull_repo: None, pull_number: None, pull_url: None };
                    db::insert(&state.pool, id, &stored).await.unwrap();
                    if auto {
                        let repository = uuid::Uuid::new_v4();
                        db::insert_repository(&state.pool, repository, "o/r").await.unwrap().unwrap();
                        sqlx::query("UPDATE reviews SET trigger = 'auto', repository_id = $2 WHERE id = $1").bind(id).bind(repository).execute(&state.pool).await.unwrap();
                    }
                    let row = db::claim(&state.pool, false).await.unwrap().unwrap();
                    assert_eq!(row.id, id);
                    one(&state, row).await;
                    // Reviews by outcome, those timed, and the calls' input tokens.
                    let c = state.counters.snapshot();
                    let status: String = sqlx::query_scalar("SELECT status FROM reviews WHERE id = $1").bind(id).fetch_one(&state.pool).await.unwrap();
                    (status, c.reviews.clone(), c.durations.iter().sum::<u64>(), c.used.values().map(|u| u.input_tokens).sum::<u64>())
                }
            };
            let ran = tokio::spawn({
                let state = state.clone();
                let counted = |complete, failed| std::collections::BTreeMap::from([("complete", complete), ("failed", failed), ("incomplete", 0), ("nothing_to_review", 0)]);
                let result = json!({"type": "result", "subtype": "success", "is_error": false, "result": "{\"findings\": []}", "usage": {"input_tokens": 7, "output_tokens": 1}});
                let limit = json!({"type": "rate_limit_event", "rate_limit_info": {"status": "rejected", "rateLimitType": "five_hour", "resetsAt": chrono::Utc::now().timestamp() + 3600}});
                let refused = json!({"type": "result", "subtype": "success", "is_error": true, "result": "usage limit reached"});
                answers(std::slice::from_ref(&result));
                let done = review(1, false, true);
                // Its diff is gone before it starts.
                let failed = review(2, false, false);
                let unsaved = review(3, false, true);
                let unsaved_start = review(4, false, false);
                let put_back = review(5, true, true);
                let answers_refused = move || answers(&[limit, refused]);
                async move {
                    assert_eq!(done.await, ("done".into(), counted(1, 0), 1, 7));
                    assert_eq!(failed.await, ("failed".into(), counted(1, 1), 2, 7));
                    sqlx::raw_sql("CREATE FUNCTION no_end() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'no'; END $$; CREATE TRIGGER no_end BEFORE UPDATE ON reviews FOR EACH ROW WHEN (NEW.status IN ('done', 'failed')) EXECUTE FUNCTION no_end()").execute(&state.pool).await.unwrap();
                    assert_eq!(unsaved.await, ("running".into(), counted(2, 1), 3, 14));
                    assert_eq!(unsaved_start.await, ("running".into(), counted(2, 2), 4, 14));
                    sqlx::raw_sql("DROP TRIGGER no_end ON reviews; UPDATE reviews SET status = 'done' WHERE status = 'running'").execute(&state.pool).await.unwrap();
                    answers_refused();
                    assert_eq!(put_back.await, ("queued".into(), counted(2, 2), 4, 14));
                    // It asked the model, which is told of, and is still to end.
                    assert!(state.counters.snapshot().used.values().map(|u| u.no_answer).sum::<u64>() > 0);
                }
            })
            .await;
            sqlx::query(sqlx::AssertSqlSafe(format!("DROP SCHEMA {schema} CASCADE"))).execute(&pool).await.unwrap();
            let _ = std::fs::remove_dir_all(&dir);
            ran.unwrap();
        });
    }

    /// A limit through `one`, with `claude` a script that writes a line per
    /// call: by hand it ends incomplete after the calls under way, an old
    /// reading does not keep it from its first call, and an automatic one
    /// waits whether it was refused itself or another review was. Only when
    /// `REVIEWER_TEST_DATABASE_URL` names a database.
    #[cfg(unix)]
    #[test]
    fn a_reached_limit_ends_a_review_by_hand_as_incomplete_and_puts_an_automatic_one_back_once() {
        use crate::platform::limits::{merge, read_events};
        use std::os::unix::fs::PermissionsExt;
        let Ok(url) = std::env::var("REVIEWER_TEST_DATABASE_URL") else { return };
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let schema = format!("stops_{}", uuid::Uuid::new_v4().simple());
            let mut state = Arc::try_unwrap(super::super::check::tests::module(&url, &schema, Default::default()).await).ok().unwrap();
            let pool = state.pool.clone();
            let dir = std::env::temp_dir().join(&schema);
            std::fs::create_dir_all(&dir).unwrap();
            let (claude, made) = (dir.join("claude"), dir.join("made"));
            state.config.cli.claude_bin = claude.display().to_string();
            state.config.jobs.globals.provider = Some(Provider::ClaudeCli);
            state.config.batch_chars = 2_000;
            state.diffs_dir = dir.clone();
            let state = Arc::new(state);
            let now = chrono::Utc::now();
            let event = move |status: &str| json!({"type": "rate_limit_event", "rate_limit_info": {"status": status, "rateLimitType": "five_hour", "resetsAt": now.timestamp() + 3600}}).to_string();
            let answers = {
                let made = made.clone();
                move |refused: bool| {
                    let result = json!({"type": "result", "is_error": refused, "result": if refused { "no" } else { "{\"findings\": []}" }, "usage": {"input_tokens": if refused { 0 } else { 7 }, "output_tokens": 0}});
                    std::fs::write(&claude, format!("#!/bin/sh\ncat > /dev/null\necho x >> '{}'\necho '{}'\necho '{result}'\n", made.display(), event(if refused { "rejected" } else { "allowed" }))).unwrap();
                    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
                }
            };
            // A reading another review brought, read at `at`.
            let read = |at: chrono::DateTime<chrono::Utc>| read_events(&event("rejected"), at).unwrap();
            let store = {
                let state = state.clone();
                move |reading: crate::platform::limits::Reading| {
                    let state = state.clone();
                    async move {
                        let at = reading.read_at;
                        db::save_limits(&state.pool, "claude-cli", reading, at, merge).await.unwrap();
                    }
                }
            };
            let forget = {
                let pool = pool.clone();
                move || {
                    let pool = pool.clone();
                    async move { sqlx::query("DELETE FROM subscription_limits").execute(&pool).await.unwrap() }
                }
            };
            let (old, fresh) = (read(now - chrono::Duration::minutes(5)), read(now + chrono::Duration::minutes(5)));
            let calls = move || std::fs::read_to_string(&made).unwrap_or_default().lines().count();
            let ran = tokio::spawn({
                let (state, dir) = (state.clone(), dir.clone());
                async move {
                    let add = |auto: bool| {
                        let (state, dir) = (state.clone(), dir.clone());
                        async move {
                            let id = uuid::Uuid::new_v4();
                            let diff: String = (0..12).map(|i| format!("diff --git a/f{i}.rs b/f{i}.rs\nnew file mode 100644\n--- /dev/null\n+++ b/f{i}.rs\n@@ -0,0 +1 @@\n+const A: &str = \"{}\";\n", "x".repeat(1500))).collect();
                            std::fs::write(dir.join(format!("{id}.diff")), diff).unwrap();
                            let stored = model::StoredRequest { repo: None, base: None, head: None, diff_file: Some(format!("{id}.diff")), guidelines: None, checks: false, pull_repo: None, pull_number: None, pull_url: None };
                            db::insert(&state.pool, id, &stored).await.unwrap();
                            if auto {
                                let repository = uuid::Uuid::new_v4();
                                db::insert_repository(&state.pool, repository, &format!("o/{}", id.simple())).await.unwrap().unwrap();
                                sqlx::query("UPDATE reviews SET trigger = 'auto', repository_id = $2 WHERE id = $1").bind(id).bind(repository).execute(&state.pool).await.unwrap();
                            }
                            id
                        }
                    };
                    let work = || async {
                        let hold = limits::now(&state).await.hold().is_some();
                        let row = db::claim(&state.pool, hold).await.unwrap()?;
                        let id = row.id;
                        one(&state, row).await;
                        db::get(&state.pool, id).await.unwrap()
                    };
                    // By hand, with an old reading that says it is reached: it
                    // makes its first calls, and they are all it makes.
                    answers(true);
                    store(old.clone()).await;
                    add(false).await;
                    let row = work().await.unwrap();
                    let review = row.result.unwrap().0;
                    let made = calls();
                    assert!((1..=3).contains(&made), "{made}");
                    assert_eq!((row.status.as_str(), review.status, review.limited.as_ref().map(|l| l.files)), ("done", crate::shared::types::Status::Incomplete, Some(12)));
                    assert!(review.headline().contains("12 files were not reviewed. It resets at"), "{}", review.headline());
                    // The reading was wrong by now: it runs whole.
                    answers(false);
                    forget().await;
                    store(old).await;
                    add(false).await;
                    assert_eq!((work().await.unwrap().result.unwrap().0.status, calls() - made), (crate::shared::types::Status::Complete, 12));
                    // Automatic: refused itself, it waits and is not taken up again.
                    answers(true);
                    let waits = add(true).await;
                    let before = calls();
                    assert_eq!(work().await.unwrap().status, "queued");
                    assert!((1..=3).contains(&(calls() - before)));
                    let before = calls();
                    assert!(work().await.is_none() && calls() == before);
                    // Over, but another review is refused while it runs: back
                    // in the queue without a call of its own.
                    forget().await;
                    let row = db::claim(&state.pool, false).await.unwrap().unwrap();
                    assert_eq!(row.id, waits);
                    store(fresh).await;
                    one(&state, row).await;
                    assert_eq!((db::get(&state.pool, waits).await.unwrap().unwrap().status.as_str(), calls()), ("queued", before));
                    // Open again: it runs once, whole, and counts only that.
                    forget().await;
                    answers(false);
                    let row = work().await.unwrap();
                    let used = row.usage.unwrap().0.total();
                    assert_eq!((row.id, row.status.as_str(), used.calls, used.prompt_tokens, calls() - before), (waits, "done", 12, 84, 12));
                }
            })
            .await;
            sqlx::query(sqlx::AssertSqlSafe(format!("DROP SCHEMA {schema} CASCADE"))).execute(&pool).await.unwrap();
            let _ = std::fs::remove_dir_all(&dir);
            ran.unwrap();
        });
    }
}
