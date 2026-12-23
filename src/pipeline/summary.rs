//! The summary of the change within a run (backlog B-16, decision 0038):
//! what it is given (the redacted change, a follow-up's new commits only),
//! and the one call made beside the review. However it goes, the review is
//! as it would be without it. Whether one is wanted, and on which model, is
//! the pipeline's.

use crate::platform::log;
use crate::platform::prompts::Prompts;
use crate::platform::provider::{limit_reached, ChatModel, GivenUp, Stop};
use crate::platform::usage::{ChatUsage, Usage};
use crate::shared::change_summary::ChangeSummary;
use crate::shared::globs::Globs;
use crate::shared::types::DiffFile;
use crate::tools::summarize_changes::{self, Shown, BUDGET_CHARS};
use anyhow::{anyhow, Result};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::thread::{Scope, ScopedJoinHandle};
use std::time::Duration;

/// The tool's name in the usage.
pub(crate) const TOOL: &str = "summarize-changes";

/// New commits that add and remove fewer lines than this get no summary:
/// reading them takes less time than reading about them.
pub const TRIVIAL_LINES: usize = 10;

/// The longest a finished review waits for its summary. Then the call is
/// given up and the review goes on without one.
pub const WAIT: Duration = Duration::from_secs(20);

/// What the summary is written from.
pub(crate) struct Input {
    shown: Shown,
    /// The earlier head, for a follow-up's new commits.
    since: Option<String>,
}

impl Input {
    /// `files` as `scan_secrets::scan_and_redact` left them: every line,
    /// removed and unchanged ones and the hunk headers included, redacted.
    pub(crate) fn new(files: &[DiffFile], ignore: &Globs, since: Option<&str>) -> Input {
        Input { shown: summarize_changes::choose(files, ignore, BUDGET_CHARS), since: since.map(str::to_owned) }
    }

    /// The characters of diff in it.
    pub(crate) fn shown_chars(&self) -> usize {
        self.shown.diff.len()
    }

    /// Chooses again, within `budget` characters.
    pub(crate) fn shrink(&mut self, files: &[DiffFile], ignore: &Globs, budget: usize) {
        self.shown = summarize_changes::choose(files, ignore, budget.min(BUDGET_CHARS));
    }

    /// Why no model is asked at all, if none is.
    fn nothing_to_ask(&self) -> Option<String> {
        if let Some(why) = self.shown.nothing {
            return Some(why.into());
        }
        let n = self.shown.changed_lines;
        (self.since.is_some() && n < TRIVIAL_LINES).then(|| format!("they change {n} {}, which are quicker to read than a summary", if n == 1 { "line" } else { "lines" }))
    }

    /// The one request, exactly as sent; `None` when none is.
    pub(crate) fn request(&self, prompts: &Prompts) -> Option<(String, String)> {
        self.nothing_to_ask().is_none().then(|| summarize_changes::request(prompts, &self.shown))
    }

    /// The one call, given up once `stop` is set.
    pub(crate) fn ask(&self, llm: &dyn ChatModel, prompts: &Prompts, stop: &Stop, used: &mut ChatUsage) -> Result<ChangeSummary> {
        summarize_changes::summarize(llm, prompts, &self.shown, stop, used)
    }

    /// The characters of that request, for the estimate.
    pub(crate) fn request_chars(&self, prompts: &Prompts) -> Option<usize> {
        self.request(prompts).map(|(system, user)| system.len() + user.len())
    }
}

/// The summary while it is being written. Dropped without `finish` (the
/// review panicked), its call is given up.
pub(crate) struct Running<'s> {
    since: Option<String>,
    call: Call<'s>,
}

struct StopOnDrop(Stop);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.set();
    }
}

enum Call<'s> {
    /// Known without a call.
    Settled(Box<ChangeSummary>),
    Asked {
        answer: ScopedJoinHandle<'s, (Result<ChangeSummary>, ChatUsage)>,
        /// Closed when the thread is done.
        done: Receiver<()>,
        stop: StopOnDrop,
    },
}

impl<'s> Running<'s> {
    /// Starts the call on a thread of its own, unless there is nothing to
    /// ask or the model set for it cannot be used (`problem`).
    pub(crate) fn start<'e>(scope: &'s Scope<'s, 'e>, input: Input, problem: Option<String>, llm: &'s dyn ChatModel, prompts: &'s Prompts) -> Running<'s> {
        let since = input.since.clone();
        let settled = |s| Running { since: since.clone(), call: Call::Settled(Box::new(s)) };
        if let Some(why) = input.nothing_to_ask() {
            return settled(ChangeSummary::none(&why, since.clone()));
        }
        if let Some(problem) = problem {
            log::warn("summary.none", "no summary of the change: the model set for it cannot be used").say(|| format!("  no summary of the change: {problem}"));
            return settled(ChangeSummary::failed("the model set for it cannot be used", problem, since.clone()));
        }
        let stop = Stop::default();
        let (open, done) = channel();
        let answer = scope.spawn({
            let (stop, review) = (stop.clone(), log::about_now());
            move || {
                let _review = review.here();
                let _open = open;
                let mut used = ChatUsage::default();
                let r = input.ask(llm, prompts, &stop, &mut used);
                (r, used)
            }
        });
        Running { since, call: Call::Asked { answer, done, stop: StopOnDrop(stop) } }
    }

    pub(crate) fn is_finished(&self) -> bool {
        match &self.call {
            Call::Settled(_) => true,
            Call::Asked { answer, .. } => answer.is_finished(),
        }
    }

    /// Waits for it, for at most `limit`, then gives its call up; counts
    /// what it used, as far as known, and answers the summary or why there
    /// is none.
    pub(crate) fn finish(self, limit: Duration, usage: &mut Usage) -> ChangeSummary {
        let (result, used) = match self.call {
            Call::Settled(s) => return *s,
            Call::Asked { answer, done, stop } => {
                if done.recv_timeout(limit) == Err(RecvTimeoutError::Timeout) {
                    stop.0.set();
                }
                answer.join().unwrap_or_else(|_| (Err(anyhow!("the summary's thread panicked")), ChatUsage::default()))
            }
        };
        usage.tool(TOOL).add(&used);
        match result {
            Ok(s) => ChangeSummary { since: self.since, ..s },
            Err(e) if super::budget::refused(&e) => ChangeSummary::failed(&e.to_string(), "its call was not made".into(), self.since),
            Err(e) if e.is::<GivenUp>() => {
                log::warn("summary.given_up", "the summary of the change was not ready: its call was given up").say(|| "  the summary of the change was not ready: its call was given up".to_string());
                ChangeSummary::failed("it was not ready in time", if limit.is_zero() { "its call was given up: no request of the review was answered".into() } else { format!("its call was given up {} s after the rest of the review was done", limit.as_secs_f32()) }, self.since)
            }
            Err(e) if limit_reached(&e).is_some() => ChangeSummary::failed("the subscription's limit was reached", "its call was refused or not made".into(), self.since),
            Err(e) => {
                log::warn("summary.failed", "the change could not be summarised").reason(&e).say(|| format!("  the change could not be summarised: {e:#}"));
                let detail = format!("{e:#}").lines().next().unwrap_or("").chars().take(300).collect();
                ChangeSummary::failed("the model gave no usable answer", detail, self.since)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::jobs::Globals;
    use super::super::tests::config;
    use super::super::{apply_jobs, estimate, run_with_models, summary_problem, Config, Job, JobChoice, JobSettings, KeySources, Models, Request, Source, Stage};
    use super::*;
    use crate::platform::provider::{ChatReply, Provider};
    use crate::platform::usage::TokenUsage;
    use crate::shared::types::{ReviewRules, Status};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    const DIFF: &str = "diff --git a/a.rs b/a.rs
--- a/a.rs
+++ b/a.rs
@@ -1,2 +1,3 @@
 fn main() {
-    old();
+    new();
+    more();
 }
";
    const SUMMARY: &str = r#"{"overview": "Calls new and more.", "files": [{"files": ["a.rs"], "what": "Swaps a call."}]}"#;

    /// The chat model of both jobs. The summary's call waits for the
    /// review's and the other way round, so one after the other would time
    /// out. `None`: that job's calls fail.
    struct Both {
        summary: Option<&'static str>,
        review: Option<&'static str>,
        seen: Mutex<Vec<bool>>,
    }
    impl ChatModel for Both {
        fn complete_json(&self, _: &str, user: &str) -> Result<ChatReply> {
            let mine = user.contains("<files>");
            self.seen.lock().unwrap().push(mine);
            let until = Instant::now() + Duration::from_secs(10);
            while self.summary.is_some() && !self.seen.lock().unwrap().contains(&!mine) {
                assert!(Instant::now() < until, "the two calls did not run side by side");
                std::thread::sleep(Duration::from_millis(5));
            }
            let content = if mine { self.summary } else { self.review }.ok_or_else(|| anyhow!("HTTP 500 at <b>host</b>"))?;
            Ok(ChatReply { content: Some(content.into()), usage: Some(TokenUsage { prompt_tokens: 1000, completion_tokens: 100 }), cost_usd: None })
        }
    }
    fn both(summary: Option<&'static str>, review: Option<&'static str>) -> Both {
        Both { summary, review, seen: Mutex::new(Vec::new()) }
    }
    fn request() -> Request {
        Request { source: Source::Diff { text: DIFF.into(), folder: None }, guidelines: None, checks: true }
    }
    fn asked(llm: &Both) -> usize {
        llm.seen.lock().unwrap().iter().filter(|mine| **mine).count()
    }

    #[test]
    fn it_runs_beside_the_review_once_and_is_counted_and_only_when_switched_on() {
        let on = Config { rules: Some(ReviewRules { summary: true, ..ReviewRules::default() }), ..config() };
        let llm = both(Some(SUMMARY), Some(r#"{"findings": []}"#));
        let done = run_with_models(&request(), &on, Models::new(&llm, None), &on.github(), &mut |_| {}, &|_| {}).unwrap();
        let s = done.review.change_summary.unwrap();
        assert_eq!((s.overview.as_str(), s.title().as_str(), s.not_described.len()), ("Calls new and more.", "Summary of the change", 0));
        assert_eq!((done.review.status, asked(&llm)), (Status::Complete, 1));
        assert_eq!((done.usage.by_tool[TOOL].calls, done.usage.total().calls), (1, 2));
        assert!((done.usage.billed_for(TOOL).unwrap() - 0.0012).abs() < 1e-12);
        assert!(done.review.rules.unwrap().line().unwrap().contains("a summary of the change added"));
        // Off, and off with rules that do not ask for it: no call.
        for off in [config(), Config { rules: Some(ReviewRules::default()), ..config() }] {
            let llm = both(None, Some(r#"{"findings": []}"#));
            let done = run_with_models(&request(), &off, Models::new(&llm, None), &off.github(), &mut |_| {}, &|_| {}).unwrap();
            assert_eq!((done.review.change_summary, asked(&llm), done.usage.by_tool.contains_key(TOOL)), (None, 0, false));
        }
    }

    #[test]
    fn one_that_fails_leaves_the_review_complete_and_says_so_and_a_failed_review_counts_it() {
        let on = Config { summary: true, ..config() };
        for (reply, calls) in [(None, 0), (Some("no"), 1)] {
            let llm = both(reply, Some(r#"{"findings": []}"#));
            let done = run_with_models(&request(), &on, Models::new(&llm, None), &on.github(), &mut |_| {}, &|_| {}).unwrap();
            let s = done.review.change_summary.as_ref().unwrap();
            assert_eq!((done.review.status, asked(&llm), done.usage.by_tool[TOOL].calls), (Status::Complete, 1, calls));
            assert_eq!((s.failed, s.no_summary().unwrap().as_str()), (true, "No summary of the change: the model gave no usable answer."));
            // Why in detail is for the review, not for the pull request.
            let post = super::super::draft(&done.review);
            assert!(post.body.contains("No summary of the change: the model gave no usable answer.") && post.change_summary.is_none() && !post.body.contains("HTTP 500"));
            assert_eq!(super::super::report_markdown(&done.review, None).contains("(HTTP 500 at &lt;b>host&lt;/b>)"), reply.is_none());
        }
        // The review's own calls fail: it ends as it would without a summary.
        let llm = both(Some(SUMMARY), None);
        let done = run_with_models(&request(), &on, Models::new(&llm, None), &on.github(), &mut |_| {}, &|_| {});
        let usage = match done {
            Ok(done) => {
                assert_eq!(done.review.status, Status::Incomplete);
                done.usage
            }
            Err(f) => *f.usage,
        };
        assert_eq!(usage.by_tool[TOOL].calls, 1);
    }

    #[test]
    fn no_line_of_a_key_reaches_the_summarys_model_wherever_it_is() {
        // Built from pieces: no line of this file holds a whole key.
        let id = |n: &str| ["AKIA", "IOSFODNN7ABCDE", n].concat();
        let (begin, end) = (["-----BEGIN RSA ", "PRIVATE KEY-----"].concat(), ["-----END RSA ", "PRIVATE KEY-----"].concat());
        let body = |n: u32| format!("MIIEow{n}IBAAKCAQEAtsQfPlantedBody{n}Zz9Kq0dVxW3uYb7LmNcRtGh5JpEaSd");
        let pem = |mark: &str, n: u32| format!("{mark}{begin}\n{mark}{}\n{mark}{}\n{mark}{end}\n", body(n), body(n + 1));
        let diff = format!(
            "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1,11 +1,11 @@ const HEAD: &str = \"{}\";\n-const OLD: &str = \"{}\";\n+const NEW: &str = \"{}\";\n const KEPT: &str = \"{}\";\n{}{}{}",
            id("H1"), id("R2"), id("A3"), id("U4"), pem("-", 1), pem(" ", 3), pem("+", 5)
        );
        struct Keeps(Mutex<Vec<String>>);
        impl ChatModel for Keeps {
            fn complete_json(&self, system: &str, user: &str) -> Result<ChatReply> {
                let mine = user.contains("<files>");
                if mine {
                    self.0.lock().unwrap().push(format!("{system}{user}"));
                }
                Ok(ChatReply { content: Some(if mine { SUMMARY } else { r#"{"findings": []}"# }.into()), usage: None, cost_usd: None })
            }
        }
        let llm = Keeps(Mutex::default());
        let on = Config { summary: true, ..config() };
        let request = Request { source: Source::Diff { text: diff, folder: None }, guidelines: None, checks: true };
        run_with_models(&request, &on, Models::new(&llm, None), &on.github(), &mut |_| {}, &|_| {}).unwrap();
        let sent = llm.0.lock().unwrap().join("");
        assert!(sent.contains("const OLD: &str = ") && sent.contains("const KEPT: &str = ") && sent.contains("[REDACTED]"), "{sent}");
        assert!(!sent.contains("AKIA") && !sent.contains("PlantedBody"), "{sent}");
    }

    /// The summary's model never answers until its call is given up; the
    /// review's answers, or fails.
    struct Hangs {
        review: Option<&'static str>,
        /// The summary's call has started: the review answers only after that, or
        /// there might be no call yet to give up.
        asked: std::sync::atomic::AtomicBool,
        given_up: std::sync::atomic::AtomicBool,
    }
    impl ChatModel for Hangs {
        fn complete_json(&self, _: &str, _: &str) -> Result<ChatReply> {
            let until = Instant::now() + Duration::from_secs(60);
            while !self.asked.load(std::sync::atomic::Ordering::SeqCst) {
                assert!(Instant::now() < until, "the summary was never asked for");
                std::thread::sleep(Duration::from_millis(1));
            }
            let content = self.review.ok_or_else(|| anyhow!("HTTP 500"))?;
            Ok(ChatReply { content: Some(content.into()), usage: Some(TokenUsage { prompt_tokens: 1000, completion_tokens: 100 }), cost_usd: None })
        }
        fn complete_json_unless(&self, _: &str, _: &str, stop: &Stop) -> Result<ChatReply> {
            self.asked.store(true, std::sync::atomic::Ordering::SeqCst);
            let until = Instant::now() + Duration::from_secs(60);
            while !stop.is_set() {
                assert!(Instant::now() < until, "never given up");
                std::thread::sleep(Duration::from_millis(5));
            }
            self.given_up.store(true, std::sync::atomic::Ordering::SeqCst);
            Err(GivenUp { started: true }.into())
        }
    }

    #[test]
    fn a_review_that_failed_reports_at_once_whatever_the_summary_does() {
        let on = Config { summary: true, ..config() };
        // No request of the review was answered.
        let llm = Hangs { review: None, asked: Default::default(), given_up: Default::default() };
        let at = Instant::now();
        let done = run_with_models(&request(), &on, Models::new(&llm, None), &on.github(), &mut |s| assert_ne!(s, Stage::Summary), &|_| {}).unwrap();
        // Well within the time a finished one waits.
        assert!(at.elapsed() < WAIT / 2, "{:?}", at.elapsed());
        assert!(llm.given_up.load(std::sync::atomic::Ordering::SeqCst) && done.review.status == Status::Incomplete);
        // One that ends in an error part-way: the second look's lines cannot be used.
        struct Unasked;
        impl crate::platform::provider::Classifier for Unasked {
            fn decide(&self, _: &[crate::platform::provider::Part], _: &str, _: &crate::platform::provider::Ask, _: Option<crate::platform::provider::Thinking>) -> Result<crate::platform::provider::Decision> {
                Err(anyhow!("not asked"))
            }
        }
        let unusable = Config { check_lines: Some(super::super::CheckLines { confirm_at: 0.3, reject_at: 0.7, source: crate::platform::usage::LinesSource::Flag }), ..on };
        let finding = r#"{"findings": [{"file": "a.rs", "line": 2, "severity": "major", "title": "T", "comment": "C"}]}"#;
        let llm = Hangs { review: Some(finding), asked: Default::default(), given_up: Default::default() };
        let at = Instant::now();
        let failed = run_with_models(&request(), &unusable, Models::new(&llm, Some(&Unasked)), &unusable.github(), &mut |_| {}, &|_| {}).unwrap_err();
        assert!(at.elapsed() < WAIT / 2 && failed.error.contains("must be lower"), "{:?} {}", at.elapsed(), failed.error);
        assert_eq!((failed.usage.by_tool[TOOL].given_up, failed.usage.by_tool[TOOL].calls, failed.usage.billed_for(TOOL)), (1, 0, None));
    }

    #[test]
    fn a_finished_review_waits_a_bounded_time_then_goes_on_and_says_so() {
        let llm = Hangs { review: None, asked: Default::default(), given_up: Default::default() };
        let prompts = Prompts::built_in(&[&summarize_changes::DECLARATION]);
        let input = || Input::new(&crate::tools::split_diff::parse(DIFF), &Globs::none(), None);
        let mut usage = Usage::new("m");
        let at = Instant::now();
        let s = std::thread::scope(|s| Running::start(s, input(), None, &llm, &prompts).finish(Duration::from_millis(300), &mut usage));
        assert!(at.elapsed() >= Duration::from_millis(300) && at.elapsed() < Duration::from_secs(10), "{:?}", at.elapsed());
        assert_eq!((s.failed, s.no_summary().unwrap().as_str()), (true, "No summary of the change: it was not ready in time."));
        assert_eq!(s.detail.as_deref(), Some("its call was given up 0.3 s after the rest of the review was done"));
        assert_eq!((usage.by_tool[TOOL].given_up, usage.by_tool[TOOL].failed_calls), (1, 0));
        // Let go of without being finished, it is given up too.
        std::thread::scope(|s| drop(Running::start(s, input(), None, &llm, &prompts)));
    }

    #[test]
    fn a_model_that_cannot_be_used_is_said_and_nothing_is_asked() {
        let job = JobChoice::new(Some("api".into()), None, None, Some("http://127.0.0.1:9/v1".into()));
        let keys = KeySources { novita_key: Some("n".into()), ..KeySources::default() };
        let mut on = Config { summary: true, jobs: JobSettings { globals: Globals::default(), env: [(Job::Summary, job)].into(), keys, ..JobSettings::default() }, ..config() };
        apply_jobs(&mut on, true).unwrap();
        assert!(summary_problem(&on).unwrap().contains("REVIEWER_SUMMARY_API_KEY"));
        let llm = both(None, Some(r#"{"findings": []}"#));
        let done = run_with_models(&request(), &on, Models::new(&llm, None), &on.github(), &mut |_| {}, &|_| {}).unwrap();
        let s = done.review.change_summary.unwrap();
        assert_eq!((asked(&llm), done.review.status, s.no_summary().unwrap().as_str()), (0, Status::Complete, "No summary of the change: the model set for it cannot be used."));
        assert!(!done.usage.jobs.contains_key("summary") && done.usage.jobs.contains_key("review"));
        assert!(estimate(&request(), &on).unwrap().0.summary.is_none());
    }

    #[test]
    fn its_own_model_is_asked_and_priced_apart_and_the_estimate_counts_it() {
        let job = JobChoice::new(Some("api".into()), Some("s".into()), None, None);
        let keys = KeySources { novita_key: Some("n".into()), ..KeySources::default() };
        let globals = Globals { provider: Some(Provider::ClaudeCli), llm_url: Some("http://127.0.0.1:9/v1".into()), ..Globals::default() };
        let keys = KeySources { api_key: Some("k".into()), ..keys };
        let mut on = Config { summary: true, jobs: JobSettings { globals, env: [(Job::Summary, job)].into(), keys, ..JobSettings::default() }, ..config() };
        apply_jobs(&mut on, true).unwrap();
        let (review, own) = (both(None, Some(r#"{"findings": []}"#)), Mutex::new(0));
        struct Own<'a>(&'a Mutex<u32>);
        impl ChatModel for Own<'_> {
            fn complete_json(&self, _: &str, _: &str) -> Result<ChatReply> {
                *self.0.lock().unwrap() += 1;
                Ok(ChatReply { content: Some(SUMMARY.into()), usage: Some(TokenUsage { prompt_tokens: 1000, completion_tokens: 100 }), cost_usd: None })
            }
        }
        let own_model = Own(&own);
        let mut stages = Vec::new();
        let done = run_with_models(&request(), &on, Models { summary_chat: Some(&own_model), ..Models::new(&review, None) }, &on.github(), &mut |s| stages.push(s), &|_| {}).unwrap();
        assert_eq!((asked(&review), *own.lock().unwrap()), (0, 1));
        // The review on a login, the summary billed: only that is a charge.
        assert!((done.usage.other_billed_usd.unwrap() - 0.0012).abs() < 1e-12 && done.usage.cost_usd.is_none());
        assert_eq!(super::super::billed_apart(&done.usage, 4), ["the summary's own chat model: $0.0012"]);
        assert_eq!(done.usage.jobs["summary"].line(), "api s (effort low) at 127.0.0.1:9");
        assert_eq!(stages.iter().filter(|s| **s == Stage::Summary).count(), usize::from(done.usage.stages.contains_key("summary")));
        let e = estimate(&request(), &on).unwrap().0;
        assert!(e.summary.as_ref().unwrap().billed_usd.unwrap() > 0.0 && e.total_usd == 0.0 && !e.priced);
        assert!(super::super::summary_estimate(&e, true).unwrap().contains("billed per call: about $"));
        // And with it off, none.
        assert!(estimate(&request(), &Config { summary: false, ..on }).unwrap().0.summary.is_none());
    }

    #[test]
    fn a_trivial_follow_up_gets_none_and_a_first_review_of_the_same_size_does() {
        let files = |n: usize| {
            let lines: String = (0..n).map(|i| format!("+line {i}\n")).collect();
            crate::tools::split_diff::parse(&format!("diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1,0 +1,{n} @@\n{lines}"))
        };
        let nine = Input::new(&files(TRIVIAL_LINES - 1), &Globs::none(), Some("0123456789"));
        assert_eq!(nine.nothing_to_ask().unwrap(), "they change 9 lines, which are quicker to read than a summary");
        assert!(Input::new(&files(TRIVIAL_LINES), &Globs::none(), Some("0123456789")).nothing_to_ask().is_none());
        assert!(Input::new(&files(1), &Globs::none(), None).nothing_to_ask().is_none());
    }
}
