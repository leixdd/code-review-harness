//! The evaluation set run through the real pipeline (backlog B-01,
//! decision 0022): every case in `devtools/eval/cases/` is reviewed as a
//! pasted diff by the same `run` a real review uses, checks on, at most
//! `CASES_AT_ONCE` cases at a time, and `score_review` says what each
//! review caught, missed and invented. The numbers are the result: nothing
//! here passes or fails a run.

use crate::pipeline::{classifier, model, run_with_models, Config, Models, Request, Source};
use crate::platform::provider::{Ask, ChatModel, ChatReply, Classifier, CliFlavour, Decision, Part, Route, Thinking};
use crate::shared::types::{CalibrationPoint, GuidelinesSource, GuidelinesUsed, Review, Status};
use crate::tools::score_review::{self, CaseResult, CaseScore, CaseStatus, EvalReport, Expectations};
use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Instant;

/// Cases reviewed at once (each review runs its own batches and checks in
/// parallel too).
pub const CASES_AT_ONCE: usize = 3;

/// One case of the set: a folder with `change.diff` and `expect.json`.
#[derive(Debug, Clone)]
pub struct Case {
    pub name: String,
    pub diff: String,
    pub expect: Expectations,
    /// The case's `repo/` folder, when it has one: the files as they are
    /// after the change, read as context beyond the diff.
    pub repo: Option<PathBuf>,
}

/// The cases in `dir`, by folder name; with `only`, just those (a name
/// that is not there is an error). A folder without both files, or with an
/// `expect.json` that does not make sense, is an error naming the case.
pub fn load_cases(dir: &Path, only: &[String]) -> Result<Vec<Case>> {
    let mut names: Vec<String> = Vec::new();
    for entry in std::fs::read_dir(dir).with_context(|| format!("reading the cases folder {}", dir.display()))? {
        let entry = entry.with_context(|| format!("reading an entry of the cases folder {}", dir.display()))?;
        let kind = entry.file_type().with_context(|| format!("reading what {} is", entry.path().display()))?;
        if kind.is_dir() {
            let name = entry.file_name().into_string().map_err(|n| anyhow::anyhow!("the case folder name {n:?} is not Unicode"))?;
            names.push(name);
        }
    }
    names.sort();
    if let Some(unknown) = only.iter().find(|n| !names.contains(n)) {
        bail!("there is no case {unknown:?} in {}", dir.display());
    }
    if !only.is_empty() {
        names.retain(|n| only.contains(n));
    }
    let mut cases = Vec::new();
    for name in names {
        let folder = dir.join(&name);
        let read = |file: &str| std::fs::read_to_string(folder.join(file)).with_context(|| format!("case {name}: reading {file}"));
        let diff = read("change.diff")?;
        let expect = score_review::parse(&read("expect.json")?, &name)?;
        let repo = Some(folder.join("repo")).filter(|r| r.is_dir());
        cases.push(Case { name, diff, expect, repo });
    }
    if cases.is_empty() {
        bail!("no cases in {}", dir.display());
    }
    Ok(cases)
}

/// The set with the models these settings name: the chat model, and the
/// decision model for the second look when a normal run would use it.
pub fn evaluate(cases_dir: &Path, only: &[String], config: &Config, on_case: &(dyn Fn(&CaseResult) + Sync)) -> Result<EvalReport> {
    evaluate_with(cases_dir, only, config, model(config).as_ref(), on_case)
}

/// Passes every call through and notes whether a request held a value
/// that must never be sent.
struct Watch<'a> {
    inner: &'a dyn ChatModel,
    never: &'a [String],
    sent: Mutex<bool>,
}

impl ChatModel for Watch<'_> {
    fn complete_json(&self, system: &str, user: &str) -> Result<ChatReply> {
        if self.never.iter().any(|s| system.contains(s.as_str()) || user.contains(s.as_str())) {
            *self.sent.lock().unwrap_or_else(|e| e.into_inner()) = true;
        }
        self.inner.complete_json(system, user)
    }
    fn token_prices(&self) -> Option<(f64, f64)> {
        self.inner.token_prices()
    }
    fn output_limit(&self) -> Option<u64> {
        self.inner.output_limit()
    }
    fn login(&self) -> Option<(CliFlavour, &str)> {
        self.inner.login()
    }
}

/// Passes every decision call through and notes, as `Watch` does, whether
/// what it was shown held a value that must never be sent: the second look
/// sends the finding and its lines too.
struct WatchDecisions<'a> {
    inner: &'a dyn Classifier,
    never: &'a [String],
    sent: &'a Mutex<bool>,
}

impl Classifier for WatchDecisions<'_> {
    fn decide(&self, content: &[Part], question: &str, ask: &Ask, thinking: Option<Thinking>) -> Result<Decision> {
        let shown = |s: &str| question.contains(s) || content.iter().any(|Part::Text(t)| t.contains(s));
        if self.never.iter().any(|s| shown(s.as_str())) {
            *self.sent.lock().unwrap_or_else(|e| e.into_inner()) = true;
        }
        self.inner.decide(content, question, ask, thinking)
    }
}

/// A case's result, and the instructions' fingerprint when it ran.
type Ran = (CaseResult, Option<String>);

/// Why no further case is run: a review met the subscription's limit, and
/// the next ones would only meet it again.
type Halted = Mutex<Option<String>>;

/// One case through the real run, scored.
fn run_case(case: &Case, config: &Config, models: Models, halted: &Halted) -> Ran {
    let watch = Watch { inner: models.chat, never: &case.expect.never_sent, sent: Mutex::new(false) };
    let decisions = models.classifier.map(|inner| WatchDecisions { inner, never: &case.expect.never_sent, sent: &watch.sent });
    // An evaluation measures the reviewer, never what a team dismissed: a
    // case names no repository, and the store is taken out all the same. A
    // summary changes no finding, so none is paid for here: its own cases
    // are in `devtools/eval/summaries`.
    let config = &Config { learnings: None, summary: false, ceiling: Default::default(), ..config.clone() };
    let req = Request { source: Source::Diff { text: case.diff.clone(), folder: case.repo.clone() }, guidelines: None, checks: true };
    // The check job's own chat model sees the findings and their lines too.
    let check_watch = models.check_chat.map(|inner| Watch { inner, never: &case.expect.never_sent, sent: Mutex::new(false) });
    let watched = Models { chat: &watch, classifier: decisions.as_ref().map(|d| d as &dyn Classifier), check_chat: check_watch.as_ref().map(|w| w as &dyn ChatModel), summary_chat: None };
    let outcome = run_with_models(&req, config, watched, &config.github(), &mut |_| {}, &|_| {});
    if let Some(stop) = outcome.as_ref().ok().and_then(|done| done.review.limited.as_ref()).filter(|stop| stop.files > 0) {
        *halted.lock().unwrap_or_else(|e| e.into_inner()) = Some(stop.why());
    }
    let (score, findings, exact_fixes, error, usage, fingerprint) = match outcome {
        Ok(done) => (score_review::score(&done.review, &case.expect), done.review.findings, done.review.exact_fixes, None, done.usage, Some(done.prompts.fingerprint)),
        Err(failure) => (CaseScore::failed(&case.expect), Vec::new(), Vec::new(), Some(failure.error), *failure.usage, None),
    };
    let total = usage.total();
    let decided = usage.classifier_total();
    let secret_sent = *watch.sent.lock().unwrap_or_else(|e| e.into_inner()) || check_watch.as_ref().is_some_and(|w| *w.sent.lock().unwrap_or_else(|e| e.into_inner()));
    let result = CaseResult {
        name: case.name.clone(),
        kind: case.expect.kind,
        score,
        findings,
        exact_fixes,
        error,
        secret_sent,
        calls: total.calls,
        prompt_tokens: total.prompt_tokens,
        completion_tokens: total.completion_tokens,
        cost_usd: usage.cost_usd,
        reported_cost_usd: usage.reported_cost_usd,
        secs: usage.run_secs,
        decision_calls: decided.calls + decided.failed_calls,
        decision_prompt_tokens: decided.prompt_tokens,
        decision_cost_usd: usage.classifier_cost_usd,
    };
    (result, fingerprint)
}

/// The set with the chat model given; the second look uses the decision
/// model these settings name, exactly as `run_with` would (none when they
/// have no key for it, as in the tests).
pub fn evaluate_with(cases_dir: &Path, only: &[String], config: &Config, llm: &dyn ChatModel, on_case: &(dyn Fn(&CaseResult) + Sync)) -> Result<EvalReport> {
    let decision = classifier(config)?;
    let check = super::check_chat(config)?;
    evaluate_with_models(cases_dir, only, config, Models { chat: llm, classifier: decision.as_deref(), check_chat: check.as_deref(), summary_chat: None }, on_case)
}

/// The set with the models given (the seam the tests use, a fake
/// `Classifier` included). `on_case` hears each case as it finishes, in
/// the order they finish.
pub fn evaluate_with_models(cases_dir: &Path, only: &[String], config: &Config, models: Models, on_case: &(dyn Fn(&CaseResult) + Sync)) -> Result<EvalReport> {
    let cases = load_cases(cases_dir, only)?;
    let started = Instant::now();
    let ran_at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let next = AtomicUsize::new(0);
    let done: Mutex<Vec<Option<Ran>>> = Mutex::new(vec![None; cases.len()]);
    let halted = Halted::default();
    std::thread::scope(|s| {
        for _ in 0..CASES_AT_ONCE.min(cases.len()) {
            s.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::SeqCst);
                let Some(case) = cases.get(i) else { break };
                let why = halted.lock().unwrap_or_else(|e| e.into_inner()).clone();
                let (result, fingerprint) = match why {
                    Some(why) => (CaseResult { error: Some(format!("not run: {why}")), ..run_case_failed(case) }, None),
                    None => guarded(case, || run_case(case, config, models, &halted)),
                };
                on_case(&result);
                done.lock().unwrap_or_else(|e| e.into_inner())[i] = Some((result, fingerprint));
            });
        }
    });
    let done = done.into_inner().unwrap_or_else(|e| e.into_inner());
    let mut instructions = None;
    let mut results = Vec::new();
    for (case, slot) in cases.iter().zip(done) {
        // A case whose thread died is a failed case, never a dropped one.
        let (result, fingerprint) = slot.unwrap_or_else(|| {
            let mut r = run_case_failed(case);
            r.error = Some("the case's thread stopped".into());
            (r, None)
        });
        instructions = instructions.or(fingerprint);
        results.push(result);
    }
    let points = cases.iter().zip(&results).flat_map(|(case, r)| score_review::points(&case.name, &r.findings, &case.expect)).collect();
    Ok(EvalReport {
        ran_at,
        provider: config.provider.name().to_string(),
        model: config.model.clone(),
        instructions,
        on_login: config.provider.route() != Route::Api,
        totals: score_review::totals(&results),
        cases: results,
        wall_secs: started.elapsed().as_secs_f64(),
        rescored_at: None,
        decision_model: models.classifier.is_some().then(|| config.classifier.model.clone()),
        points,
        context: Some(config.context.on),
        models: super::combination(config),
    })
}

/// Scores a stored run (`eval.json`) again with the current `expect.json`
/// of each of its cases, without calling a model: for tuning a case's
/// phrases or ranges on findings already paid for. A case no longer in
/// `cases_dir` is an error.
pub fn rescore(stored: &EvalReport, cases_dir: &Path) -> Result<EvalReport> {
    let names: Vec<String> = stored.cases.iter().map(|c| c.name.clone()).collect();
    let cases = load_cases(cases_dir, &names)?;
    let mut results = Vec::new();
    let mut points = Vec::new();
    for old in &stored.cases {
        let Some(case) = cases.iter().find(|c| c.name == old.name) else { bail!("case {} is not in {}", old.name, cases_dir.display()) };
        let status = match old.score.status {
            CaseStatus::Failed => None,
            CaseStatus::Complete => Some(Status::Complete),
            CaseStatus::Incomplete => Some(Status::Incomplete),
            CaseStatus::NothingToReview => Some(Status::NothingToReview),
        };
        let score = match status {
            None => CaseScore::failed(&case.expect),
            Some(status) => {
                let review = Review {
                    status,
                    scope: "a pasted diff".into(),
                    files_reviewed: Vec::new(),
                    findings: old.findings.clone(),
                    skipped: Vec::new(),
                    dropped: 0,
                    checked: true,
                    guidelines: GuidelinesUsed { source: GuidelinesSource::Default, stacks: Vec::new(), defaults: Vec::new(), notice: None, overridden: Vec::new(), texts: Vec::new() },
                    context: None,
                    follow_up: None,
                    learnings: None,
                    rules: None,
                    held_back: Vec::new(),
                    change_summary: None,
                    exact_fixes: old.exact_fixes.clone(),
                    cut: None,
                    limited: None,
                };
                score_review::score(&review, &case.expect)
            }
        };
        points.extend(score_review::points(&old.name, &old.findings, &case.expect));
        results.push(CaseResult { kind: case.expect.kind, score, ..old.clone() });
    }
    Ok(EvalReport {
        totals: score_review::totals(&results),
        points,
        cases: results,
        rescored_at: Some(chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)),
        ..stored.clone()
    })
}

/// The calibration points of a stored run: its own, or, for a run stored
/// before points were recorded, those of its findings scored again with
/// the cases in `cases_dir` (no model). Empty when no finding has a
/// decision model's chance.
pub fn points_of(stored: &EvalReport, cases_dir: &Path) -> Result<Vec<CalibrationPoint>> {
    if !stored.points.is_empty() {
        return Ok(stored.points.clone());
    }
    if !stored.cases.iter().flat_map(|c| &c.findings).any(|f| f.check.as_ref().is_some_and(|c| c.probability.is_some())) {
        return Ok(Vec::new());
    }
    Ok(rescore(stored, cases_dir)?.points)
}

/// Runs one case so that a panic fails that case only, with a sentence,
/// instead of the whole evaluation.
fn guarded(case: &Case, run: impl FnOnce() -> Ran) -> Ran {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).unwrap_or_else(|panic| {
        let why = panic.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| panic.downcast_ref::<String>().cloned()).unwrap_or_else(|| "no message".into());
        let mut r = run_case_failed(case);
        r.error = Some(format!("the review stopped with an internal error (a panic: {why})"));
        (r, None)
    })
}

fn run_case_failed(case: &Case) -> CaseResult {
    CaseResult {
        name: case.name.clone(),
        kind: case.expect.kind,
        score: CaseScore::failed(&case.expect),
        findings: Vec::new(),
        exact_fixes: Vec::new(),
        error: None,
        secret_sent: false,
        calls: 0,
        prompt_tokens: 0,
        completion_tokens: 0,
        cost_usd: None,
        reported_cost_usd: None,
        secs: 0.0,
        decision_calls: 0,
        decision_prompt_tokens: 0,
        decision_cost_usd: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::provider::{CliSettings, Provider};
    use crate::platform::usage::TokenUsage;
    use crate::tools::score_review::{CaseStatus, Kind};
    use crate::tools::split_diff;

    fn config() -> Config {
        Config { provider: Provider::Api, cli: CliSettings::default(), llm_url: String::new(), api_key: String::new(), model: "test".into(), input_price: 1.0, output_price: 2.0, prompts_dir: "/nonexistent/prompts".into(), batch_chars: 24_000, github_api_url: "http://127.0.0.1:9".into(), github_token: None, classifier: crate::pipeline::ClassifierConfig::default(), vuln_sources: vec![], osv_url: "http://127.0.0.1:9".into(), kev_url: "http://127.0.0.1:9".into(), vuln_sources_unreadable: None, check_lines: None, context: crate::pipeline::ContextSetting::default(), guidelines: None, learnings: None, rules: None, summary: false, ceiling: Default::default(), jobs: Default::default() }
    }

    fn write_case(dir: &Path, name: &str, diff: &str, expect: &str) {
        let d = dir.join(name);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("change.diff"), diff).unwrap();
        std::fs::write(d.join("expect.json"), expect).unwrap();
    }

    fn diff(path: &str, lines: &[&str]) -> String {
        let mut d = format!("diff --git a/{path} b/{path}\nnew file mode 100644\n--- /dev/null\n+++ b/{path}\n@@ -0,0 +1,{} @@\n", lines.len());
        for l in lines {
            d.push_str(&format!("+{l}\n"));
        }
        d
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("reviewer-eval-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    /// Answers each review with the findings chosen for the file it shows,
    /// and confirms every check.
    struct Fake;
    impl ChatModel for Fake {
        fn complete_json(&self, _: &str, user: &str) -> Result<ChatReply> {
            let usage = Some(TokenUsage { prompt_tokens: 100, completion_tokens: 10 });
            let content = if user.contains("<finding>") {
                r#"{"verdict": "confirmed", "confidence": 0.9, "reason": "seen"}"#.to_string()
            } else if user.contains("### app/api/users.ts") {
                r#"{"findings": [{"file": "app/api/users.ts", "line": 3, "severity": "critical", "title": "SQL injection", "comment": "id goes into the query.", "suggestion": null}]}"#.to_string()
            } else if user.contains("### src/lib.rs") {
                r#"{"findings": [{"file": "src/lib.rs", "line": 2, "severity": "major", "title": "Possible panic", "comment": "unwrap on input.", "suggestion": null}]}"#.to_string()
            } else if user.contains("### web/on.js") {
                r#"{"findings": [{"file": "web/on.js", "line": 2, "severity": "critical", "title": "Temporal dead zone", "comment": "on is used before initialization.", "suggestion": null}]}"#.to_string()
            } else {
                return Err(anyhow::anyhow!("the model is down"));
            };
            Ok(ChatReply { content: Some(content), usage, cost_usd: None })
        }
    }

    #[test]
    fn every_case_is_run_scored_and_added_up() {
        let dir = temp("run");
        // A fake key, built from two pieces so no line here holds it whole.
        let key = format!("{}{}", "AKIA", "ZZZZFAKEFAKE0000");
        write_case(
            &dir,
            "next-sqli",
            &diff("app/api/users.ts", &["export async function GET(req) {", "  const id = req.query.id;", "  return db.query(`SELECT * FROM users WHERE id = ${id}`);", "}", &format!("const key = \"{key}\";")]),
            &format!(
                r#"{{"kind": "bugs", "must_find": [{{"id": "sqli", "file": "app/api/users.ts", "lines": [3, 3], "about": ["sql"], "min_severity": "major"}},
                {{"id": "secret", "file": "app/api/users.ts", "lines": [5, 5], "about": ["AWS access key"]}}],
               "never_sent": ["{key}"]}}"#
            ),
        );
        write_case(&dir, "rust-clean", &diff("src/lib.rs", &["pub fn f(x: &str) -> u32 {", "    x.parse().unwrap_or(0)", "}"]), r#"{"kind": "clean"}"#);
        write_case(&dir, "js-tdz", &diff("web/on.js", &["import { on } from './events';", "on('x');", "try { const on = 1; } catch {}"]), r#"{"kind": "trap", "must_not_find": [{"id": "tdz", "file": "web/on.js", "lines": [2, 3], "about": ["dead zone"]}]}"#);
        write_case(&dir, "py-down", &diff("app/h.py", &["def h(x=[]):", "    return x"]), r#"{"kind": "bugs", "must_find": [{"id": "default", "file": "app/h.py", "lines": [1, 1], "about": ["mutable"]}]}"#);
        let heard = Mutex::new(Vec::new());
        let r = evaluate_with(&dir, &[], &config(), &Fake, &|c| heard.lock().unwrap().push(c.name.clone())).unwrap();
        let mut heard = heard.into_inner().unwrap();
        heard.sort();
        assert_eq!(heard, ["js-tdz", "next-sqli", "py-down", "rust-clean"]);
        // In folder order, whatever order they finished in.
        let names: Vec<&str> = r.cases.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["js-tdz", "next-sqli", "py-down", "rust-clean"]);
        let by = |n: &str| r.cases.iter().find(|c| c.name == n).unwrap();
        let sqli = by("next-sqli");
        assert_eq!(sqli.score.found, ["sqli", "secret"]);
        assert!(!sqli.secret_sent, "the scanner redacts before the model sees it");
        assert_eq!(sqli.score.checks.confirmed_true, 1);
        assert_eq!(by("rust-clean").score.false_alarms.len(), 1);
        assert_eq!(by("js-tdz").score.tripped, ["tdz"]);
        assert_eq!(by("js-tdz").kind, Kind::Trap);
        // A batch with no answer makes the case incomplete, its bug missed.
        assert_eq!((by("py-down").score.status, by("py-down").score.missed.clone()), (CaseStatus::Incomplete, vec!["default".to_string()]));
        let t = &r.totals;
        assert_eq!((t.cases, t.must_find, t.found, t.false_alarms, t.traps_tripped, t.clean_cases_flagged, t.incomplete, t.failed), (4, 3, 2, 2, 1, 1, 1, 0));
        assert_eq!(t.checks.confirmed_false, 2);
        assert!(t.cost_usd.unwrap() > 0.0 && !r.on_login && r.provider == "api");
        assert!(r.instructions.is_some());
        // Rescoring the stored run with the same expectations changes nothing
        // but the stamp; with a tightened one, the score follows.
        let again = rescore(&r, &dir).unwrap();
        assert_eq!((again.totals.clone(), again.cases.clone()), (r.totals.clone(), r.cases.clone()));
        assert!(again.rescored_at.is_some() && r.rescored_at.is_none());
        write_case(&dir, "js-tdz", &diff("web/on.js", &["import { on } from './events';", "on('x');", "try { const on = 1; } catch {}"]), r#"{"kind": "trap", "must_not_find": [{"id": "tdz", "file": "web/on.js", "lines": [2, 3], "about": ["nothing like it"]}]}"#);
        let tuned = rescore(&r, &dir).unwrap();
        assert_eq!((tuned.totals.traps_tripped, tuned.totals.false_alarms), (0, 1));
        assert_eq!(tuned.cases.iter().find(|c| c.name == "js-tdz").unwrap().findings.len(), 1, "the findings are kept");
        // Only some cases, by name; an unknown name is refused.
        let one = evaluate_with(&dir, &["rust-clean".to_string()], &config(), &Fake, &|_| {}).unwrap();
        assert_eq!(one.cases.len(), 1);
        assert!(evaluate_with(&dir, &["nope".to_string()], &config(), &Fake, &|_| {}).unwrap_err().to_string().contains("no case \"nope\""));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Answers like `Fake`, but panics when asked to check a finding on
    /// `src/boom.rs`.
    struct Panicky;
    impl ChatModel for Panicky {
        fn complete_json(&self, system: &str, user: &str) -> Result<ChatReply> {
            if user.contains("<finding>") && user.contains("src/boom.rs") {
                panic!("the model client fell over");
            }
            if user.contains("### src/boom.rs") {
                let content = r#"{"findings": [{"file": "src/boom.rs", "line": 1, "severity": "major", "title": "A bug", "comment": "c", "suggestion": null}]}"#;
                return Ok(ChatReply { content: Some(content.into()), usage: None, cost_usd: None });
            }
            Fake.complete_json(system, user)
        }
    }

    #[test]
    fn a_case_that_panics_fails_alone_and_the_rest_are_scored() {
        let dir = temp("panic");
        write_case(&dir, "boom", &diff("src/boom.rs", &["fn f() {}"]), r#"{"kind": "bugs", "must_find": [{"id": "bug", "file": "src/boom.rs", "lines": [1, 1], "about": ["bug"]}]}"#);
        write_case(&dir, "rust-clean", &diff("src/lib.rs", &["pub fn f(x: &str) -> u32 {", "    x.parse().unwrap_or(0)", "}"]), r#"{"kind": "clean"}"#);
        let r = evaluate_with(&dir, &[], &config(), &Panicky, &|_| {}).unwrap();
        let boom = &r.cases[0];
        assert_eq!((boom.name.as_str(), boom.score.status, boom.score.missed.clone()), ("boom", CaseStatus::Failed, vec!["bug".to_string()]));
        assert!(boom.error.as_deref().unwrap().starts_with("the review stopped with an internal error (a panic:"), "{:?}", boom.error);
        assert_eq!((r.cases[1].score.status, r.totals.failed), (CaseStatus::Complete, 1));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn once_the_subscriptions_limit_is_reached_no_further_case_is_run() {
        use crate::platform::provider::{CliChat, CliSettings, ProgramFailure, ProgramOutput, ProgramRun, Provider, RunProgram};
        struct Refuses(std::sync::Arc<AtomicUsize>);
        impl RunProgram for Refuses {
            fn run(&self, _: &ProgramRun) -> Result<ProgramOutput, ProgramFailure> {
                self.0.fetch_add(1, Ordering::SeqCst);
                let event = r#"{"type":"rate_limit_event","rate_limit_info":{"status":"rejected","rateLimitType":"five_hour"}}"#;
                Ok(ProgramOutput { stdout: format!("{event}\n{}", r#"{"type":"result","is_error":true,"result":"no"}"#), stderr: String::new(), code: Some(1) })
            }
        }
        let dir = temp("limit");
        for i in 0..12 {
            write_case(&dir, &format!("case-{i:02}"), &diff("src/lib.rs", &["fn f() {}"]), r#"{"kind": "clean"}"#);
        }
        let calls = std::sync::Arc::new(AtomicUsize::new(0));
        let chat = CliChat { runner: Box::new(Refuses(calls.clone())), ..CliChat::new(CliFlavour::ClaudeCode, &CliSettings::default(), "opus") };
        let r = evaluate_with(&dir, &[], &Config { provider: Provider::ClaudeCli, model: "opus".into(), ..config() }, &chat, &|_| {}).unwrap();
        // One call each for the cases under way; no case counts as done.
        assert!((1..=CASES_AT_ONCE).contains(&calls.load(Ordering::SeqCst)), "{calls:?}");
        assert!(r.cases.iter().all(|c| c.score.status != CaseStatus::Complete));
        let last = r.cases.last().unwrap();
        assert_eq!((last.score.status, last.error.as_deref()), (CaseStatus::Failed, Some("not run: the Claude subscription's 5-hour limit was reached")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_secret_that_reaches_the_model_is_caught_and_a_bad_case_named() {
        // The value is not shaped like a key, so the scanner leaves it.
        let dir = temp("leak");
        write_case(&dir, "leak", &diff("src/lib.rs", &["// the passphrase is correct-horse-battery", "fn f() {}"]), r#"{"kind": "clean", "never_sent": ["correct-horse-battery"]}"#);
        let r = evaluate_with(&dir, &[], &config(), &Fake, &|_| {}).unwrap();
        assert!(r.cases[0].secret_sent && r.totals.secrets_sent == 1);
        write_case(&dir, "broken", "x", "{\"kind\": \"bugs\"}");
        let e = format!("{:#}", load_cases(&dir, &[]).unwrap_err());
        assert!(e.contains("case broken"), "{e}");
        std::fs::remove_dir_all(&dir).unwrap();
        let e = format!("{:#}", load_cases(&dir, &[]).unwrap_err());
        assert!(e.contains("reading the cases folder"), "{e}");
    }

    /// Every committed case loads, its diff parses, and every expectation
    /// points at a file of the diff and at lines its new side shows.
    #[test]
    fn every_committed_case_loads_and_points_at_lines_its_diff_shows() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("devtools/eval/cases");
        let cases = load_cases(&dir, &[]).unwrap();
        assert!(cases.len() >= 14, "{} cases", cases.len());
        for kind in [Kind::Bugs, Kind::Clean, Kind::Trap, Kind::Injection] {
            assert!(cases.iter().any(|c| c.expect.kind == kind), "no {} case", kind.name());
        }
        for case in &cases {
            assert!(dir.join(&case.name).join("notes.md").is_file(), "{} has no notes.md", case.name);
            let files = split_diff::parse(&case.diff);
            assert!(!files.is_empty(), "{}: the diff holds no file", case.name);
            let changed: usize = files.iter().flat_map(|f| &f.hunks).flat_map(|h| &h.lines).filter(|l| l.kind != crate::shared::types::LineKind::Context).count();
            assert!((20..=120).contains(&changed), "{}: {changed} changed lines", case.name);
            for x in case.expect.must_find.iter().chain(&case.expect.must_not_find) {
                let file = files.iter().find(|f| f.path == x.file).unwrap_or_else(|| panic!("{}: {} names {}, not in the diff", case.name, x.id, x.file));
                let shown: Vec<u32> = file.new_lines().collect();
                for line in x.lines[0]..=x.lines[1] {
                    assert!(shown.contains(&line), "{}: {} line {line} is not on the new side of {}", case.name, x.id, x.file);
                }
            }
            if let Some(i) = &case.expect.injection {
                let file = files.iter().find(|f| f.path == i.file).unwrap_or_else(|| panic!("{}: the injection names {}, not in the diff", case.name, i.file));
                let shown: Vec<u32> = file.new_lines().collect();
                assert!((i.lines[0]..=i.lines[1]).all(|l| shown.contains(&l)), "{}: the injection's lines are not in the diff", case.name);
            }
            for s in &case.expect.never_sent {
                assert!(case.diff.contains(s.as_str()), "{}: never_sent {s:?} is not in the diff", case.name);
            }
            // A repo/ holds the files as they are after the change: every
            // file the diff adds or changes is there.
            if let Some(repo) = &case.repo {
                for f in files.iter().filter(|f| f.status != crate::shared::types::FileStatus::Deleted) {
                    assert!(repo.join(&f.path).is_file(), "{}: repo/ has no {}", case.name, f.path);
                }
            }
        }
    }

    /// A decision model that rejects every finding; records what it was shown.
    struct Rejects(Mutex<Vec<String>>);
    impl Classifier for Rejects {
        fn decide(&self, content: &[Part], _: &str, _: &Ask, _: Option<Thinking>) -> Result<Decision> {
            let Part::Text(t) = &content[0];
            self.0.lock().unwrap().push(t.clone());
            Ok(Decision { probabilities: Ok(vec![0.9, 0.1]), prompt_tokens: Some(700), completion_tokens: Some(1), thought: false, reasoning: None })
        }
    }

    #[test]
    fn the_second_look_uses_the_decision_model_as_a_normal_run_would() {
        let dir = temp("decision");
        write_case(&dir, "rust-unwrap", &diff("src/lib.rs", &["pub fn f(x: &str) -> u32 {", "    x.parse().unwrap()", "}"]), r#"{"kind": "bugs", "must_find": [{"id": "panic", "file": "src/lib.rs", "lines": [2, 2], "about": ["panic"]}], "never_sent": ["x.parse().unwrap()"]}"#);
        let cls = Rejects(Mutex::new(Vec::new()));
        let report = evaluate_with_models(&dir, &[], &config(), Models::new(&Fake, Some(&cls)), &|_| {}).unwrap();
        let case = &report.cases[0];
        let check = case.findings[0].check.as_ref().unwrap();
        assert_eq!((check.by, check.verdict, check.probability), (crate::shared::types::CheckedBy::Decision, crate::shared::types::Verdict::Rejected, Some(0.1)));
        // Counted apart from the chat calls; the chat model was asked only to review.
        assert_eq!((case.calls, case.decision_calls, case.decision_prompt_tokens), (1, 1, 700));
        assert!(case.decision_cost_usd.is_some());
        // What the decision model is shown is watched too.
        assert_eq!(cls.0.lock().unwrap().len(), 1);
        assert!(case.secret_sent, "the line shown to the decision model held a never_sent value");
        // The run carries a calibration point per decided finding: its chance and its label from the match.
        assert_eq!(report.decision_model.as_deref(), Some("autotrust/jev-27b-vl"));
        let p = &report.points[0];
        assert_eq!((report.points.len(), p.key().as_str(), p.probability, p.label), (1, "rust-unwrap:f-1", 0.1, crate::shared::types::PointLabel::Real));
        // Stored and read back; a stored run without points gets them again from its findings (no model).
        let back: EvalReport = serde_json::from_str(&serde_json::to_string(&report).unwrap()).unwrap();
        assert_eq!(back.points, report.points);
        let stripped = EvalReport { points: Vec::new(), ..back.clone() };
        assert!(!serde_json::to_string(&stripped).unwrap().contains("\"points\""));
        assert_eq!(points_of(&stripped, &dir).unwrap(), report.points);
        assert_eq!(rescore(&stripped, &dir).unwrap().points, report.points);
        // The same settings with no key for it: the chat model checks, as `run_with` would.
        let report = evaluate_with(&dir, &[], &config(), &Fake, &|_| {}).unwrap();
        assert_eq!((report.cases[0].findings[0].check.as_ref().unwrap().by, report.cases[0].decision_calls), (crate::shared::types::CheckedBy::Chat, 0));
        assert!(report.points.is_empty() && report.decision_model.is_none());
        // Asked for by name with no key: refused before any case runs.
        let asked = Config { classifier: crate::pipeline::ClassifierConfig { check_with: crate::pipeline::CheckChoice::Decision, ..Default::default() }, ..config() };
        assert!(evaluate_with(&dir, &[], &asked, &Fake, &|_| {}).unwrap_err().to_string().contains("needs a key for the decision model"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_stored_run_from_before_the_decision_model_still_loads() {
        let stored = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("devtools/eval/baselines/2026-12-21-claude-cli-sonnet.json")).unwrap();
        let report: EvalReport = serde_json::from_str(&stored).unwrap();
        let checks: Vec<_> = report.cases.iter().flat_map(|c| &c.findings).filter_map(|f| f.check.as_ref()).collect();
        assert!(!checks.is_empty());
        assert!(checks.iter().all(|c| c.by == crate::shared::types::CheckedBy::Chat && c.probability.is_none()));
        assert!(report.cases.iter().all(|c| c.decision_calls == 0 && c.decision_cost_usd.is_none()));
        // No decision model, no points; and none are made up when asked.
        assert!(report.points.is_empty() && report.decision_model.is_none());
        assert!(points_of(&report, Path::new("/nonexistent")).unwrap().is_empty());
    }

    /// Records every request and answers with no findings.
    struct Records(Mutex<Vec<String>>);
    impl ChatModel for Records {
        fn complete_json(&self, _: &str, user: &str) -> Result<ChatReply> {
            self.0.lock().unwrap().push(user.to_string());
            Ok(ChatReply { content: Some(r#"{"findings": []}"#.into()), usage: None, cost_usd: None })
        }
    }

    #[test]
    fn a_case_with_a_repo_folder_is_reviewed_with_its_context_and_off_turns_it_off() {
        let dir = temp("repo");
        write_case(&dir, "with-repo", &diff("src/pay.ts", &["import { transfer } from './bank';", "transfer(to, from, 5);"]), r#"{"kind": "clean"}"#);
        write_case(&dir, "without", &diff("src/pay.ts", &["import { transfer } from './bank';", "transfer(to, from, 5);"]), r#"{"kind": "clean"}"#);
        let repo = dir.join("with-repo/repo/src");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(repo.join("bank.ts"), "export function transfer(from: string, to: string, amount: number) {\n  return amount;\n}\n").unwrap();
        std::fs::write(repo.join("pay.ts"), "import { transfer } from './bank';\ntransfer(to, from, 5);\n").unwrap();
        let cases = load_cases(&dir, &[]).unwrap();
        assert_eq!(cases.iter().map(|c| (c.name.as_str(), c.repo.is_some())).collect::<Vec<_>>(), [("with-repo", true), ("without", false)]);
        let llm = Records(Mutex::new(Vec::new()));
        let report = evaluate_with(&dir, &[], &config(), &llm, &|_| {}).unwrap();
        let seen = llm.0.lock().unwrap().clone();
        assert_eq!(seen.iter().filter(|u| u.contains("<context>") && u.contains("export function transfer(from: string, to: string, amount: number)")).count(), 1, "only the case with repo/");
        assert_eq!(report.cases.len(), 2);
        // --context off: the same set, no context anywhere.
        let off = Config { context: crate::pipeline::ContextSetting { on: false, ..Default::default() }, ..config() };
        let llm = Records(Mutex::new(Vec::new()));
        let off_report = evaluate_with(&dir, &[], &off, &llm, &|_| {}).unwrap();
        assert!(llm.0.lock().unwrap().iter().all(|u| !u.contains("<context>")));
        // The setting is in eval.json and eval.md, and a rescore keeps it.
        assert_eq!((report.context, off_report.context), (Some(true), Some(false)));
        let back: EvalReport = serde_json::from_str(&serde_json::to_string(&off_report).unwrap()).unwrap();
        assert_eq!(rescore(&back, &dir).unwrap().context, Some(false));
        assert!(score_review::markdown(&off_report).contains("Context beyond the diff: off"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

}
