//! A run that stops asking once its login says that the subscription's
//! limit is reached (decision 0039). Every chat model of a run is asked
//! through here: after one refusal no call on that login starts any more,
//! whichever job it is for. Another provider's calls, and a model the limit
//! does not count for, go on. Known to this run alone: what other runs met
//! comes from the stored reading, which the login's model looks at itself.

use crate::platform::limits::LimitReached;
use crate::platform::provider::{limit_reached, limit_refused, not_started, ChatModel, ChatReply, CliFlavour, Stop};
use anyhow::Result;
use std::sync::{Mutex, PoisonError};

/// The limits the run's own calls met: the login, the model that was asked
/// and what was said.
#[derive(Default)]
pub(super) struct Met(Mutex<Vec<(CliFlavour, String, LimitReached)>>);

/// One job's chat model.
struct Asked<'a> {
    model: &'a dyn ChatModel,
    met: &'a Met,
    /// Its calls that ended for the limit, made or not.
    turned_away: Mutex<Option<(u32, LimitReached)>>,
}

impl Asked<'_> {
    fn ask(&self, call: impl FnOnce() -> Result<ChatReply>) -> Result<ChatReply> {
        let met = || self.met.0.lock().unwrap_or_else(PoisonError::into_inner);
        let login = self.model.login();
        let before = login.and_then(|(on, model)| met().iter().find(|(o, m, limit)| *o == on && limit.stops(m, model)).map(|(_, _, limit)| not_started(limit)));
        let reply = before.map_or_else(call, Err);
        if let Some((e, limit)) = reply.as_ref().err().and_then(|e| Some((e, limit_reached(e)?))) {
            self.turned_away.lock().unwrap_or_else(PoisonError::into_inner).get_or_insert_with(|| (0, limit.clone())).0 += 1;
            // One not made for a reading of another run's says nothing new,
            // and the next call looks at that reading again.
            if let (Some((on, model)), true) = (login, limit_refused(e)) {
                met().push((on, model.to_string(), limit.clone()));
            }
        }
        reply
    }
}

impl ChatModel for Asked<'_> {
    fn complete_json(&self, system: &str, user: &str) -> Result<ChatReply> {
        self.ask(|| self.model.complete_json(system, user))
    }

    fn complete_json_unless(&self, system: &str, user: &str, stop: &Stop) -> Result<ChatReply> {
        self.ask(|| self.model.complete_json_unless(system, user, stop))
    }

    fn token_prices(&self) -> Option<(f64, f64)> {
        self.model.token_prices()
    }

    fn output_limit(&self) -> Option<u64> {
        self.model.output_limit()
    }

    fn login(&self) -> Option<(CliFlavour, &str)> {
        self.model.login()
    }
}

/// The chat models of one run, each asked through here.
pub(super) struct Watched<'a> {
    review: Asked<'a>,
    check: Asked<'a>,
    summary: Asked<'a>,
}

impl Met {
    /// The models of the review, the check and the summary.
    pub(super) fn watch<'a>(&'a self, review: &'a dyn ChatModel, check: &'a dyn ChatModel, summary: &'a dyn ChatModel) -> Watched<'a> {
        let asked = |model| Asked { model, met: self, turned_away: Mutex::default() };
        Watched { review: asked(review), check: asked(check), summary: asked(summary) }
    }
}

impl Watched<'_> {
    pub(super) fn review(&self) -> &dyn ChatModel {
        &self.review
    }

    pub(super) fn check(&self) -> &dyn ChatModel {
        &self.check
    }

    pub(super) fn summary(&self) -> &dyn ChatModel {
        &self.summary
    }

    /// How many second looks were turned away, and by which limit.
    pub(super) fn not_checked(&self) -> Option<(u32, LimitReached)> {
        self.check.turned_away.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::config;
    use super::super::{run_with_models, Config, Models, Request, RunResult, Source};
    use crate::platform::limits::{read_events, LimitsKnown, Reading};
    use crate::platform::provider::{Ask, ChatModel, ChatReply, Classifier, CliChat, CliFlavour, CliSettings, Decision, Part, ProgramFailure, ProgramOutput, ProgramRun, Provider, RunProgram, Thinking};
    use crate::platform::usage::TokenUsage;
    use crate::shared::ceiling::Ceiling;
    use crate::shared::types::{Status, Verdict};
    use crate::tools::report;
    use anyhow::Result;
    use chrono::{Duration, Utc};
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    /// The calls made, each by its job.
    type Calls = Arc<Mutex<Vec<&'static str>>>;

    /// `claude` in a stand-in: answers its first calls, then `then`.
    struct Agent {
        calls: Calls,
        answers: usize,
        then: fn() -> String,
    }

    fn event(info: serde_json::Value) -> String {
        json!({"type": "rate_limit_event", "rate_limit_info": info}).to_string()
    }
    fn result(error: bool, text: &str) -> String {
        json!({"type": "result", "subtype": "success", "is_error": error, "result": text, "usage": {"input_tokens": if error { 0 } else { 1000 }, "output_tokens": 0}}).to_string()
    }
    /// Refused, with a reset an hour from now.
    fn limit() -> String {
        format!("{}\n{}", event(json!({"status": "rejected", "rateLimitType": "five_hour", "resetsAt": Utc::now().timestamp() + 3600})), result(true, "You've hit your session limit"))
    }
    /// Refused for the limit of one family of models.
    fn limit_of_opus() -> String {
        format!("{}\n{}", event(json!({"status": "rejected", "rateLimitType": "seven_day_opus"})), result(true, "no"))
    }
    /// An ordinary failure, whatever its words say.
    fn overloaded() -> String {
        result(true, "API Error: 429 usage limit reached, retry after 2 s")
    }

    impl RunProgram for Agent {
        fn run(&self, run: &ProgramRun) -> Result<ProgramOutput, ProgramFailure> {
            let job = if run.stdin.contains("<finding>") { "check" } else if run.stdin.contains("<files>") { "summary" } else { "review" };
            let n = {
                let mut calls = self.calls.lock().unwrap();
                calls.push(job);
                calls.len()
            };
            std::thread::sleep(std::time::Duration::from_millis(3));
            if n > self.answers {
                return Ok(ProgramOutput { stdout: (self.then)(), stderr: String::new(), code: Some(1) });
            }
            let file = run.stdin.lines().find_map(|l| l.strip_prefix("### ")?.split([' ', '(']).next()).unwrap_or("");
            let text = match job {
                "check" => r#"{"verdict": "confirmed", "confidence": 0.9, "reason": "yes"}"#.to_string(),
                "summary" => r#"{"overview": "Adds lines.", "files": []}"#.to_string(),
                _ => json!({"findings": [{"file": file, "line": 1, "severity": "major", "title": "T", "comment": "The usage limit is reached.", "suggestion": null}]}).to_string(),
            };
            Ok(ProgramOutput { stdout: result(false, &text), stderr: String::new(), code: Some(0) })
        }
    }

    fn agent(flavour: CliFlavour, model: &str, calls: &Calls, answers: usize, then: fn() -> String) -> CliChat {
        CliChat { runner: Box::new(Agent { calls: calls.clone(), answers, then }), ..CliChat::new(flavour, &CliSettings::default(), model) }
    }

    /// Forty files, one to a request.
    fn forty() -> Request {
        let text = (0..40).map(|i| format!("diff --git a/src/f{i:02}.rs b/src/f{i:02}.rs\nnew file mode 100644\n--- /dev/null\n+++ b/src/f{i:02}.rs\n@@ -0,0 +1 @@\n+const A: &str = \"{}\";\n", "x".repeat(1500))).collect();
        Request { source: Source::Diff { text, folder: None }, guidelines: None, checks: true }
    }

    fn login() -> Config {
        Config { provider: Provider::ClaudeCli, model: "opus".into(), batch_chars: 2_000, ..config() }
    }

    fn run(config: &Config, models: Models) -> RunResult {
        run_with_models(&forty(), config, models, &config.github(), &mut |_| {}, &|_| {}).unwrap()
    }

    fn count(calls: &Calls, job: &str) -> usize {
        calls.lock().unwrap().iter().filter(|c| **c == job).count()
    }

    #[test]
    fn a_reached_limit_ends_the_review_after_the_calls_under_way_where_it_took_120() {
        // Not a limit: each of the 40 requests is asked three times, as every
        // failure is, and as a reached limit was before.
        let calls = Calls::default();
        let done = run(&login(), Models::new(&agent(CliFlavour::ClaudeCode, "opus", &calls, 0, overloaded), None));
        assert_eq!((calls.lock().unwrap().len(), done.review.limited, done.review.status), (120, None, Status::Incomplete));

        let calls = Calls::default();
        let done = run(&Config { summary: true, ..login() }, Models::new(&agent(CliFlavour::ClaudeCode, "opus", &calls, 0, limit), None));
        // Three requests at once and the summary beside them.
        let made = calls.lock().unwrap().len();
        assert!((1..=4).contains(&made), "{made}");
        let used = done.usage.total();
        assert_eq!((used.failed_calls, used.retries, used.calls), (made as u64, 0, 0));
        let stop = done.review.limited.clone().unwrap();
        assert_eq!((stop.window.as_deref(), stop.files, stop.unchecked), (Some("five_hour"), 40, 0));
        assert_eq!((done.review.status, done.review.files_reviewed.len(), done.review.skipped.len()), (Status::Incomplete, 0, 40));
        assert!(super::super::stopped_by_limit(&done.review) && super::super::requests_failed(&done.review));
        assert_eq!(done.review.change_summary.as_ref().unwrap().no_summary().unwrap(), "No summary of the change: the subscription's limit was reached.");
        // The same words wherever the review is read.
        let said = format!("Review incomplete: the Claude subscription's 5-hour limit was reached, so 40 files were not reviewed. It resets at {}. 0 files reviewed, no findings so far. This is not a clean result.", stop.until.unwrap().format("%Y-%m-%d %H:%M UTC"));
        assert_eq!(report::headline(&done.review), said);
        assert!(report::markdown(&done.review).contains(&said) && super::super::draft(&done.review).body.contains("so 40 files were not reviewed. It resets at"));
    }

    #[test]
    fn what_was_found_before_the_limit_is_kept_and_no_second_look_is_asked_for_on_that_login() {
        let calls = Calls::default();
        let done = run(&login(), Models::new(&agent(CliFlavour::ClaudeCode, "opus", &calls, 10, limit), None));
        assert_eq!(count(&calls, "check"), 0);
        assert!((11..=13).contains(&count(&calls, "review")), "{:?}", calls);
        let r = &done.review;
        let stop = r.limited.as_ref().unwrap();
        assert_eq!((r.files_reviewed.len(), r.findings.len(), stop.files, stop.unchecked), (10, 10, 30, 10));
        assert!(r.findings.iter().all(|f| f.check.as_ref().is_some_and(|c| c.verdict == Verdict::NotChecked && c.reason == "The check was not made: the Claude subscription's 5-hour limit was reached.")));
        assert!(r.headline().contains("30 files were not reviewed and 10 findings were not checked a second time") && r.headline().contains("10 files reviewed, 10 findings so far"), "{}", r.headline());
        // Met only by the second looks: every file was read, and it is said.
        let calls = Calls::default();
        let r = run(&login(), Models::new(&agent(CliFlavour::ClaudeCode, "opus", &calls, 40, limit), None)).review;
        assert!((1..=4).contains(&count(&calls, "check")));
        assert_eq!((r.status, r.limited.as_ref().map(|l| (l.files, l.unchecked))), (Status::Complete, Some((0, 40))));
        assert!(r.headline().contains("The Claude subscription's 5-hour limit was reached, so 40 findings were not checked a second time."), "{}", r.headline());
        assert!(!super::super::stopped_by_limit(&r));
    }

    /// The decision model and a chat model on the API.
    struct Elsewhere(Calls);
    impl Classifier for Elsewhere {
        fn decide(&self, _: &[Part], _: &str, _: &Ask, _: Option<Thinking>) -> Result<Decision> {
            self.0.lock().unwrap().push("decision");
            Ok(Decision { probabilities: Ok(vec![0.05, 0.95]), prompt_tokens: Some(10), completion_tokens: Some(1), thought: false, reasoning: None })
        }
    }
    impl ChatModel for Elsewhere {
        fn complete_json(&self, _: &str, _: &str) -> Result<ChatReply> {
            self.0.lock().unwrap().push("api");
            Ok(ChatReply { content: Some(r#"{"findings": []}"#.into()), usage: Some(TokenUsage { prompt_tokens: 10, completion_tokens: 1 }), cost_usd: None })
        }
    }

    #[test]
    fn a_job_elsewhere_goes_on_for_what_was_found_and_does_nothing_for_nothing() {
        let (calls, api) = (Calls::default(), Calls::default());
        let other = Elsewhere(api.clone());
        let r = run(&login(), Models::new(&agent(CliFlavour::ClaudeCode, "opus", &calls, 5, limit), Some(&other))).review;
        assert_eq!((r.findings.len(), count(&api, "decision"), r.limited.unwrap().unchecked), (5, 5, 0));
        // Nothing was found, so there is nothing to look at.
        api.lock().unwrap().clear();
        run(&login(), Models::new(&agent(CliFlavour::ClaudeCode, "opus", &Calls::default(), 0, limit), Some(&other)));
        assert_eq!(count(&api, "decision"), 0);
        // The review is on the API and only its summary on the login.
        let summary = agent(CliFlavour::ClaudeCode, "opus", &calls, 0, limit);
        let config = Config { summary: true, provider: Provider::Api, ..login() };
        let r = run(&config, Models { summary_chat: Some(&summary), ..Models::new(&other, None) }).review;
        assert_eq!((r.status, count(&api, "api"), r.limited.is_none()), (Status::Complete, 40, true));
    }

    #[test]
    fn a_limit_of_one_family_of_models_stops_only_that_family() {
        let (review, summary) = (Calls::default(), Calls::default());
        let (on_sonnet, on_opus) = (agent(CliFlavour::ClaudeCode, "sonnet", &review, 99, limit), agent(CliFlavour::ClaudeCode, "opus", &summary, 0, limit_of_opus));
        let config = Config { summary: true, model: "sonnet".into(), ..login() };
        let r = run(&config, Models { summary_chat: Some(&on_opus), ..Models::new(&on_sonnet, None) }).review;
        assert_eq!((r.status, count(&review, "review"), summary.lock().unwrap().len(), r.limited), (Status::Complete, 40, 1, None));
    }

    /// OpenCode's output has no field that says a limit is reached: an error
    /// that reads like one is asked again as any other, and stops nothing.
    #[test]
    fn open_codes_errors_are_tried_as_any_failure() {
        fn error() -> String {
            json!({"type": "error", "error": {"name": "APIError", "data": {"message": "usage limit reached", "statusCode": 429}}}).to_string() + "\n" + &limit()
        }
        let calls = Calls::default();
        let r = run(&Config { provider: Provider::OpenCodeCli, ..login() }, Models::new(&agent(CliFlavour::OpenCode, "opus", &calls, 0, error), None)).review;
        assert_eq!((calls.lock().unwrap().len(), r.limited), (120, None));
    }

    #[test]
    fn under_a_ceiling_the_files_the_limit_stopped_are_not_said_to_be_the_ceilings() {
        let calls = Calls::default();
        let config = Config { ceiling: Ceiling { max_cost: None, max_input_tokens: Some(1_000_000) }, ..login() };
        let r = run(&config, Models::new(&agent(CliFlavour::ClaudeCode, "opus", &calls, 6, limit), None)).review;
        assert!(calls.lock().unwrap().len() <= 9);
        assert_eq!((r.cut, r.limited.map(|l| l.files)), (None, Some(34)));
    }

    /// Another run's refusal, in the reading both share: this run stops at
    /// its next call; one read before it started, or taken back by a newer
    /// one, stops nothing.
    #[test]
    fn another_reviews_refusal_stops_the_next_call_and_an_old_or_newer_reading_does_not() {
        type Shared = Arc<Mutex<Option<Reading>>>;
        let read = |ago: i64, status: &str| read_events(&event(json!({"status": status, "rateLimitType": "five_hour", "resetsAt": Utc::now().timestamp() + 3600})), Utc::now() - Duration::seconds(ago));
        let known = |shared: &Shared| {
            let shared = shared.clone();
            Some(LimitsKnown(Arc::new(move || shared.lock().unwrap().clone())))
        };
        // Old: it was reached before this review started, which finds out for itself.
        let (calls, shared) = (Calls::default(), Shared::new(Mutex::new(read(60, "rejected"))));
        let r = run(&login(), Models::new(&CliChat { limits_known: known(&shared), ..agent(CliFlavour::ClaudeCode, "opus", &calls, 99, limit) }, None)).review;
        assert_eq!((r.status, count(&calls, "review")), (Status::Complete, 40));
        // Met by another one while this runs: no call of its own is refused.
        *shared.lock().unwrap() = read(-1, "rejected");
        let calls = Calls::default();
        let done = run(&login(), Models::new(&CliChat { limits_known: known(&shared), ..agent(CliFlavour::ClaudeCode, "opus", &calls, 99, limit) }, None));
        assert_eq!((calls.lock().unwrap().len(), done.usage.total().failed_calls, done.review.limited.map(|l| l.files)), (0, 0, Some(40)));
        // Open again by the time of the next call.
        let model = CliChat { limits_known: known(&shared), ..agent(CliFlavour::ClaudeCode, "opus", &calls, 99, limit) };
        assert!(model.complete_json("s", "u").is_err());
        *shared.lock().unwrap() = read(-1, "allowed");
        assert!(model.complete_json("s", "u").is_ok());
    }
}
