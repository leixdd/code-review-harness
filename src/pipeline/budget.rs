//! A review's ceiling (backlog B-06, decision 0041). Two guards: before
//! the first call the files that fit are chosen from the estimate, riskiest
//! first (`choose`); and every model call of the run, retries included,
//! asks the running total first (`Metered`), since an estimate can be
//! wrong. A call that does not fit is refused before it is sent. Without a
//! ceiling none of this is in the run's way.

use crate::platform::provider::{spent, Ask, ChatModel, ChatReply, Classifier, Decision, GivenUp, Part, Spent, Stop, Thinking};
use crate::platform::usage::TokenUsage;
use crate::shared::ceiling::Limit;
use crate::shared::types::{DiffFile, Finding, Hunk};
use crate::tools::estimate::{decision_check_input_tokens, CHARS_PER_TOKEN, CHECK_INPUT_TOKENS, review_output_tokens, CHECK_OUTPUT_TOKENS, FINDINGS_PER_BATCH, SUMMARY_OUTPUT_TOKENS};
use crate::tools::read_context::FINDING_BUDGET_CHARS;
use anyhow::{Error, Result};
use std::collections::HashSet;
use std::sync::Mutex;

/// The input tokens a command-line agent adds to every request with its own
/// instructions, and what our four characters to a token miss: 1,870 to
/// 2,650 on 23 single requests of the evaluation set's stored run on Claude
/// Code (decision 0041). The most of them: room is kept rather than missed.
pub(super) const LOGIN_CALL_TOKENS: f64 = 2_650.0;

/// The part of a ceiling the summary of the change may use, and the diff it
/// is shown however low the ceiling is (what it was shown of any change
/// before it had more room).
const SUMMARY_SHARE: f64 = 0.2;
const LEAST_SUMMARY_CHARS: usize = 24_000;

/// What a token of a job counts, in the ceiling's own unit, and the input
/// tokens every call of it has beside what we send.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Rate {
    input: f64,
    output: f64,
    extra: f64,
}

impl Rate {
    /// Input tokens: a login counts them, whatever a token costs elsewhere.
    pub(super) fn tokens(login: bool) -> Rate {
        Rate { input: 1.0, output: 0.0, extra: if login { LOGIN_CALL_TOKENS } else { 0.0 } }
    }

    /// US dollars, from the prices per million input and output tokens.
    pub(super) fn usd((input, output): (f64, f64)) -> Rate {
        Rate { input: input / 1_000_000.0, output: output / 1_000_000.0, extra: 0.0 }
    }

    /// A call that sends `input` tokens and gets `output` back.
    fn call(&self, input: f64, output: f64) -> f64 {
        (input + self.extra) * self.input + output * self.output
    }

    /// What the provider counted for a call: what it adds is in it already.
    fn counted(&self, input: f64, output: f64) -> f64 {
        Rate { extra: 0.0, ..*self }.call(input, output)
    }
}

/// What each job's calls count.
#[derive(Debug, Clone, Copy)]
pub(super) struct Rates {
    pub(super) review: Rate,
    pub(super) check: Rate,
    pub(super) summary: Rate,
    pub(super) decision: Rate,
    /// The decision model takes the second look.
    pub(super) decides: bool,
    /// Findings are checked at all.
    pub(super) checks: bool,
    /// Exact fixes are asked for (decision 0042): a longer reply, and more
    /// for the second look to read.
    pub(super) fixes: bool,
}

/// What an exact fix and the words around it add to a second look: they
/// are a few lines, though up to 2,000 characters are allowed.
const FIX_CHARS: usize = 1_200;

impl Rates {
    /// One second look, as the estimate has it, with the hunk it is shown
    /// (`hunk` characters: all of a new file is one hunk) and the context
    /// beyond the diff at its most: room kept for it is better too much than
    /// too little.
    fn one_check(&self, hunk: usize) -> f64 {
        let context = (FINDING_BUDGET_CHARS + hunk + if self.fixes { FIX_CHARS } else { 0 }) as f64 / CHARS_PER_TOKEN;
        match (self.checks, self.decides) {
            (false, _) => 0.0,
            (_, true) => self.decision.call(decision_check_input_tokens() + context, 0.0),
            (_, false) => self.check.call(CHECK_INPUT_TOKENS + context, CHECK_OUTPUT_TOKENS),
        }
    }

    /// One review request of `chars` characters.
    fn one_review(&self, chars: usize) -> f64 {
        self.review.call(chars as f64 / CHARS_PER_TOKEN, review_output_tokens(self.fixes))
    }

    /// The characters of diff the summary may be shown when its request of
    /// `chars` characters, `shown` of them diff, would use more than its
    /// part of the ceiling; `None`: it fits. Never less than a review
    /// batch's size, so that a low ceiling still gets a summary of use.
    pub(super) fn summary_room(&self, limit: Limit, chars: usize, shown: usize) -> Option<usize> {
        let (most, now) = (limit.amount() * SUMMARY_SHARE, self.one_summary(chars));
        if now <= most || self.summary.input <= 0.0 {
            return None;
        }
        let over = ((now - most) / self.summary.input * CHARS_PER_TOKEN).ceil() as usize;
        Some(shown.saturating_sub(over).max(LEAST_SUMMARY_CHARS))
    }

    /// The summary's one request.
    pub(super) fn one_summary(&self, chars: usize) -> f64 {
        self.summary.call(chars as f64 / CHARS_PER_TOKEN, SUMMARY_OUTPUT_TOKENS)
    }
}

/// The characters a check is shown of this hunk.
fn hunk_chars(h: &Hunk) -> usize {
    h.lines.iter().map(|l| l.text.len() + 11).sum()
}

/// The hunk a finding in this batch is expected in: a long one has more
/// lines a finding can be on, so it weighs more.
fn expected_hunk(batch: &[DiffFile]) -> usize {
    let sizes = || batch.iter().flat_map(|f| &f.hunks).map(hunk_chars);
    let all: usize = sizes().sum();
    sizes().map(|s| s * s).sum::<usize>().checked_div(all).unwrap_or(0)
}

/// Which files fit.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Choice {
    /// The indexes of the batches to send, and the files left out.
    pub(super) batches: Vec<usize>,
    pub(super) left_out: HashSet<String>,
    /// What the chosen calls are expected to use.
    pub(super) expected: f64,
}

/// The files that fit under `limit`, from the first (riskiest) on: a file
/// is taken when every request that holds a part of it fits beside those
/// taken before it, each with the second look of what it is expected to
/// find; one that does not is left out whole and the next is tried.
/// `chars` has each request's size, `first` what is spent beside them (the
/// summary).
pub(super) fn choose(limit: Limit, rates: &Rates, batches: &[Vec<DiffFile>], chars: &[usize], first: f64) -> Choice {
    let mut of_file: Vec<(&str, Vec<usize>)> = Vec::new();
    let mut at = std::collections::HashMap::new();
    for (n, batch) in batches.iter().enumerate() {
        for f in batch {
            let i = *at.entry(f.path.as_str()).or_insert_with(|| {
                of_file.push((f.path.as_str(), Vec::new()));
                of_file.len() - 1
            });
            if of_file[i].1.last() != Some(&n) {
                of_file[i].1.push(n);
            }
        }
    }
    let cost = |n: usize| rates.one_review(chars[n]) + FINDINGS_PER_BATCH * rates.one_check(expected_hunk(&batches[n]));
    let mut out = Choice { expected: first, ..Choice::default() };
    let mut open = vec![false; batches.len()];
    for (file, needs) in of_file {
        let more: f64 = needs.iter().filter(|n| !open[**n]).map(|n| cost(*n)).sum();
        if out.expected + more <= limit.amount() {
            out.expected += more;
            needs.iter().for_each(|n| open[*n] = true);
        } else {
            out.left_out.insert(file.to_string());
        }
    }
    out.batches = (0..batches.len()).filter(|n| open[*n]).collect();
    out
}

/// The error of a call that was not made because it did not fit. It is a
/// `GivenUp` underneath, which every caller already takes as "never sent":
/// not asked again, not counted as failed.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct AtCeiling(Limit);

impl std::fmt::Display for AtCeiling {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the review's ceiling of {} was reached", self.0)
    }
}

/// Whether a call ended this way.
pub(super) fn refused(e: &Error) -> bool {
    e.is::<AtCeiling>()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Job {
    Review,
    Check,
    Summary,
    Decision,
}

#[derive(Debug, Default)]
struct State {
    /// What the calls that ended used.
    used: f64,
    /// What the calls under way are expected to use.
    held: f64,
    /// Kept for the second look of what was found so far, and of what the
    /// batches under way are expected to find.
    room: f64,
    /// Ended calls counted by their estimate: what they used is not known.
    estimated: u32,
    /// Calls for the second look refused.
    checks_refused: u32,
}

/// The running total of one review.
pub(super) struct Budget {
    pub(super) limit: Limit,
    pub(super) rates: Rates,
    state: Mutex<State>,
}

impl Budget {
    pub(super) fn new(limit: Limit, rates: Rates) -> Budget {
        Budget { limit, rates, state: Mutex::default() }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn used(&self) -> f64 {
        self.state().used
    }

    pub(super) fn checks_refused(&self) -> u32 {
        self.state().checks_refused
    }

    /// The calls whose part of `used` is an estimate.
    pub(super) fn estimated(&self) -> u32 {
        self.state().estimated
    }

    /// The review's own requests are over: the room kept is for the checks.
    pub(super) fn checking(&self) {
        self.state().room = 0.0;
    }

    /// Holds what a call is expected to use, or refuses it. The checks may
    /// use the room kept for them, no other call may. `kept`: the room the
    /// batch this call is for keeps for its checks (`Batch`), taken in the
    /// same step as the call's own.
    fn ask(&self, job: Job, call: f64, kept: Option<&Mutex<Option<f64>>>) -> Result<Held<'_>> {
        let mut s = self.state();
        let mut kept = kept.map(|k| k.lock().unwrap_or_else(|e| e.into_inner())).filter(|k| k.is_none());
        let more = if kept.is_some() { FINDINGS_PER_BATCH * self.rates.one_check(0) } else { 0.0 };
        let room = if matches!(job, Job::Check | Job::Decision) { 0.0 } else { s.room + more };
        // A hair of tolerance: the plan's own sum must fit what it planned.
        let fits = s.used + s.held + room + call <= self.limit.amount() * (1.0 + 1e-9);
        if !fits || s.used >= self.limit.amount() {
            if matches!(job, Job::Check | Job::Decision) {
                s.checks_refused += 1;
            }
            return Err(Error::from(GivenUp { started: false }).context(AtCeiling(self.limit)));
        }
        s.held += call;
        s.room += more;
        if let Some(k) = &mut kept {
            **k = Some(more);
        }
        Ok(Held { budget: self, held: call })
    }
}

/// What a call under way holds, given back when it ends, however it ends.
struct Held<'b> {
    budget: &'b Budget,
    held: f64,
}

impl Held<'_> {
    /// The call ended: what it used takes the place of what it held.
    /// `None`: not known, so it counts as was expected.
    fn used(mut self, amount: Option<f64>) {
        let held = std::mem::take(&mut self.held);
        let mut s = self.budget.state();
        s.held -= held;
        s.used += amount.unwrap_or(held);
        s.estimated += u32::from(amount.is_none());
    }

    /// It ended with no reply.
    fn failed(self, e: &Error, count: impl FnOnce(TokenUsage) -> f64) {
        match spent(e) {
            Spent::Nothing => {}
            Spent::Tokens(u) => self.used(Some(count(u))),
            Spent::Unknown => self.used(None),
        }
    }
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        self.budget.state().held -= self.held;
    }
}

/// The review requests of one batch (its first, and any asked again). From
/// the first on, room is kept for the second looks it is expected to need,
/// until `found` puts what was found in its place, in one step, or the
/// batch ends without an answer: no other request can take it in between.
pub(super) struct Batch<'a> {
    chat: MeteredChat<'a>,
}

impl<'a> Batch<'a> {
    pub(super) fn model(&self) -> &(dyn ChatModel + 'a) {
        &self.chat
    }

    /// Keeps room for the second look of what this batch's request found.
    pub(super) fn found(self, findings: &[Finding], batch: &[DiffFile]) {
        let hunk = |f: &Finding| batch.iter().filter(|b| b.path == f.file).find_map(|b| b.hunk_at(f.line)).map_or(0, hunk_chars);
        let real: f64 = findings.iter().map(|f| self.chat.budget.rates.one_check(hunk(f))).sum();
        let kept = self.take_kept();
        self.chat.budget.state().room += real - kept;
    }

    fn take_kept(&self) -> f64 {
        self.chat.kept.as_ref().and_then(|k| k.lock().unwrap_or_else(|e| e.into_inner()).take()).unwrap_or(0.0)
    }
}

impl Drop for Batch<'_> {
    fn drop(&mut self) {
        let kept = self.take_kept();
        self.chat.budget.state().room -= kept;
    }
}

/// A chat model whose every call asks the running total first.
struct MeteredChat<'a> {
    model: &'a dyn ChatModel,
    budget: &'a Budget,
    job: Job,
    /// A batch's own: the room it keeps for its checks, once it does.
    kept: Option<Mutex<Option<f64>>>,
}

impl MeteredChat<'_> {
    fn ask(&self, system: &str, user: &str, call: impl FnOnce() -> Result<ChatReply>) -> Result<ChatReply> {
        let r = &self.budget.rates;
        let (rate, output) = match self.job {
            Job::Check => (r.check, CHECK_OUTPUT_TOKENS),
            Job::Summary => (r.summary, SUMMARY_OUTPUT_TOKENS),
            _ => (r.review, review_output_tokens(r.fixes)),
        };
        let input = (system.len() + user.len()) as f64 / CHARS_PER_TOKEN;
        let held = self.budget.ask(self.job, rate.call(input, output), self.kept.as_ref())?;
        let count = |u: TokenUsage| rate.counted(u.prompt_tokens as f64, u.completion_tokens as f64);
        match call() {
            Ok(reply) => {
                held.used(reply.usage.map(count));
                Ok(reply)
            }
            Err(e) => {
                held.failed(&e, count);
                Err(e)
            }
        }
    }
}

impl ChatModel for MeteredChat<'_> {
    fn complete_json(&self, system: &str, user: &str) -> Result<ChatReply> {
        self.ask(system, user, || self.model.complete_json(system, user))
    }

    fn complete_json_unless(&self, system: &str, user: &str, stop: &Stop) -> Result<ChatReply> {
        self.ask(system, user, || self.model.complete_json_unless(system, user, stop))
    }

    fn token_prices(&self) -> Option<(f64, f64)> {
        self.model.token_prices()
    }

    fn output_limit(&self) -> Option<u64> {
        self.model.output_limit()
    }
}

struct MeteredClassifier<'a> {
    model: &'a dyn Classifier,
    budget: &'a Budget,
}

impl Classifier for MeteredClassifier<'_> {
    fn decide(&self, content: &[Part], question: &str, ask: &Ask, thinking: Option<Thinking>) -> Result<Decision> {
        let chars: usize = content.iter().map(|Part::Text(t)| t.len()).sum::<usize>() + question.len();
        let rate = self.budget.rates.decision;
        let expected = rate.call(chars as f64 / CHARS_PER_TOKEN, 0.0);
        let held = self.budget.ask(Job::Decision, expected, None)?;
        match self.model.decide(content, question, ask, thinking) {
            Ok(d) => {
                held.used(d.prompt_tokens.map(|n| rate.counted(n as f64, 0.0)));
                Ok(d)
            }
            Err(e) => {
                held.failed(&e, |u| rate.counted(u.prompt_tokens as f64, 0.0));
                Err(e)
            }
        }
    }
}

/// A run's models, each call through the one running total.
pub(super) struct Metered<'a> {
    pub(super) budget: &'a Budget,
    /// The review's model itself, for `batch`.
    model: &'a dyn ChatModel,
    review: MeteredChat<'a>,
    check: MeteredChat<'a>,
    summary: MeteredChat<'a>,
    classifier: Option<MeteredClassifier<'a>>,
}

impl<'a> Metered<'a> {
    /// The review's chat model, and the check's and the summary's own ones
    /// (`None`: the review's); the decision model, if one is asked.
    pub(super) fn new(budget: &'a Budget, review: &'a dyn ChatModel, check: Option<&'a dyn ChatModel>, summary: Option<&'a dyn ChatModel>, classifier: Option<&'a dyn Classifier>) -> Metered<'a> {
        let chat = |model, job| MeteredChat { model, budget, job, kept: None };
        Metered {
            budget,
            model: review,
            review: chat(review, Job::Review),
            check: chat(check.unwrap_or(review), Job::Check),
            summary: chat(summary.unwrap_or(review), Job::Summary),
            classifier: classifier.map(|model| MeteredClassifier { model, budget }),
        }
    }

    /// The review's model for one batch.
    pub(super) fn batch(&self) -> Batch<'a> {
        Batch { chat: MeteredChat { model: self.model, budget: self.budget, job: Job::Review, kept: Some(Mutex::default()) } }
    }

    pub(super) fn review(&self) -> &dyn ChatModel {
        &self.review
    }

    pub(super) fn check(&self) -> &dyn ChatModel {
        &self.check
    }

    pub(super) fn summary(&self) -> &dyn ChatModel {
        &self.summary
    }

    pub(super) fn classifier(&self) -> Option<&dyn Classifier> {
        self.classifier.as_ref().map(|c| c as &dyn Classifier)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::types::{DiffLine, FileStatus, LineKind, Severity};

    fn file(path: &str) -> DiffFile {
        DiffFile { path: path.into(), old_path: None, status: FileStatus::Modified, binary: false, hunks: vec![] }
    }

    /// Input tokens, no second look: a batch of n characters counts n / 4.
    fn plain() -> Rates {
        let r = Rate::tokens(false);
        Rates { review: r, check: r, summary: r, decision: r, decides: false, checks: false, fixes: false }
    }

    fn tokens(n: u64) -> Limit {
        Limit::InputTokens(n)
    }

    fn chars(of_tokens: &[u64]) -> Vec<usize> {
        of_tokens.iter().map(|t| (*t as f64 * CHARS_PER_TOKEN) as usize).collect()
    }

    #[test]
    fn files_are_taken_from_the_riskiest_on_and_a_file_is_whole_or_left_out() {
        // `big` is in two requests; `c` is too large for what is left, `d` is not.
        let batches = vec![vec![file("a")], vec![file("big")], vec![file("big"), file("b")], vec![file("c")], vec![file("d")]];
        let c = chars(&[100, 300, 300, 400, 100]);
        let left = |limit: u64, first: f64| {
            let got = choose(tokens(limit), &plain(), &batches, &c, first);
            let mut l: Vec<String> = got.left_out.into_iter().collect();
            l.sort();
            (got.batches, l.join(" "), got.expected.round() as u64)
        };
        assert_eq!(left(1200, 0.0), (vec![0, 1, 2, 3, 4], "".into(), 1200));
        assert_eq!(left(800, 0.0), (vec![0, 1, 2, 4], "c".into(), 800));
        // Half of `big` never goes alone; its second request is still sent for `b`.
        assert_eq!(left(400, 0.0), (vec![0, 2], "big c d".into(), 400));
        // The summary's cost comes first; nothing fits: every file is named.
        assert_eq!(left(800, 100.0), (vec![0, 1, 2], "c d".into(), 800));
        assert_eq!(left(99, 0.0), (vec![], "a b big c d".into(), 0));
    }

    #[test]
    fn the_second_look_of_what_is_expected_is_part_of_what_a_request_counts() {
        let rates = Rates { checks: true, ..plain() };
        let one = choose(tokens(1_000_000), &rates, &[vec![file("a")]], &chars(&[1000]), 0.0);
        assert!((one.expected - 1000.0 - FINDINGS_PER_BATCH * rates.one_check(0)).abs() < 1.0 && rates.one_check(0) > CHECK_INPUT_TOKENS);
        // A check is shown the whole hunk its finding is on: most findings are on the long one.
        let line = |text: String| DiffLine { kind: LineKind::Added, old: None, new: Some(1), text };
        let hunk = |chars: usize| Hunk { old_start: 1, new_start: 1, header: String::new(), lines: vec![line("x".repeat(chars - 11))] };
        let long = vec![DiffFile { hunks: vec![hunk(20_000), hunk(100)], ..file("a") }];
        assert!((19_000..=20_000).contains(&expected_hunk(&long)));
        let more = choose(tokens(1_000_000), &rates, &[long], &chars(&[1000]), 0.0).expected - one.expected;
        assert!((more - FINDINGS_PER_BATCH * expected_hunk(&[DiffFile { hunks: vec![hunk(20_000), hunk(100)], ..file("a") }]) as f64 / CHARS_PER_TOKEN).abs() < 1.0);
        // In dollars: input and output each at their price.
        let usd = Rate::usd((1.0, 2.0));
        assert!((usd.call(1_000_000.0, 500_000.0) - 2.0).abs() < 1e-9);
        // A login's own instructions are counted beside what we send.
        assert_eq!(Rate::tokens(true).call(10.0, 99.0), 10.0 + LOGIN_CALL_TOKENS);
    }

    /// Says it used what it is told, whatever was sent.
    struct Says(Option<u64>);
    impl ChatModel for Says {
        fn complete_json(&self, _: &str, _: &str) -> Result<ChatReply> {
            let usage = self.0.map(|prompt_tokens| TokenUsage { prompt_tokens, completion_tokens: 0 });
            Ok(ChatReply { content: Some("{}".into()), usage, cost_usd: None })
        }
    }

    #[test]
    fn once_the_real_total_is_at_the_ceiling_no_new_call_starts() {
        let budget = Budget::new(tokens(1000), plain());
        // Expected 10 tokens, used 600: the next is let through, the one after not.
        let model = Says(Some(600));
        let m = Metered::new(&budget, &model, None, None, None);
        let user = "x".repeat(chars(&[10])[0]);
        assert!(m.review().complete_json("", &user).is_ok() && m.review().complete_json("", &user).is_ok());
        assert_eq!(budget.used(), 1200.0);
        let e = m.review().complete_json("", &user).unwrap_err();
        assert!(refused(&e) && e.downcast_ref::<GivenUp>().is_some_and(|g| !g.started));
        assert_eq!(e.to_string(), "the review's ceiling of 1,000 input tokens was reached");
        assert_eq!(budget.checks_refused(), 0);
        assert!(m.check().complete_json("", &user).is_err() && m.summary().complete_json("", &user).is_err());
        assert_eq!((budget.checks_refused(), budget.used()), (1, 1200.0));
        // A reply that says no usage counts as it was expected.
        let budget = Budget::new(tokens(1000), plain());
        let model = Says(None);
        Metered::new(&budget, &model, None, None, None).review().complete_json("", &user).unwrap();
        assert_eq!(budget.used().round(), 10.0);
    }

    /// What is held for calls under way, and the room kept for checks.
    fn held(budget: &Budget) -> (f64, f64) {
        let state = budget.state();
        (state.held, state.room)
    }

    fn one_finding() -> Finding {
        Finding { id: String::new(), file: "a".into(), line: 1, severity: Severity::Major, title: String::new(), comment: String::new(), suggestion: None, source: String::new(), check: None, owasp: None, cwe: None }
    }

    #[test]
    fn calls_under_way_and_the_checks_of_what_was_found_are_kept_room_for() {
        let rates = Rates { checks: true, ..plain() };
        let check = rates.one_check(0);
        let user = "x".repeat(chars(&[100])[0]);
        let model = Says(Some(100));
        // One request with the checks it may need, and two checks more.
        let budget = Budget::new(tokens((200.0 + (FINDINGS_PER_BATCH + 2.0) * check).ceil() as u64), rates);
        let m = Metered::new(&budget, &model, None, None, None);
        let asks = |b: &Batch| b.model().complete_json("", &user);
        // Two under way at once do not both fit; ended with no answer, its room is free again.
        let first = m.batch();
        assert!(asks(&first).is_ok() && asks(&m.batch()).is_err());
        // Answered, but what it found is not known yet: its room stays kept,
        // so no other request slips in between.
        assert_eq!(held(&budget), (0.0, FINDINGS_PER_BATCH * check));
        first.found(&[one_finding(), one_finding()], &[file("a")]);
        assert_eq!(budget.state().room, 2.0 * check);
        assert_eq!((budget.checks_refused(), budget.used()), (0, 100.0));
        // Room is kept once for a batch, however often it asks.
        let budget = Budget::new(tokens(100_000), rates);
        let m = Metered::new(&budget, &model, None, None, None);
        let batch = m.batch();
        assert!(asks(&batch).is_ok() && asks(&batch).is_ok());
        assert_eq!(budget.state().room, FINDINGS_PER_BATCH * check);
        drop(batch);
        assert_eq!((held(&budget).1, budget.used()), (0.0, 200.0));
    }

    #[test]
    fn requests_at_once_never_take_each_others_room() {
        let rates = Rates { checks: true, ..plain() };
        let check = rates.one_check(0);
        let user = "x".repeat(chars(&[100])[0]);
        // Exactly three requests with their checks.
        let limit = 3.0 * (100.0 + FINDINGS_PER_BATCH * check);
        for _ in 0..50 {
            let budget = Budget::new(tokens(limit.ceil() as u64), rates);
            let model = Says(Some(100));
            let m = Metered::new(&budget, &model, None, None, None);
            let answered: usize = std::thread::scope(|s| {
                let run = || {
                    let b = m.batch();
                    let ok = b.model().complete_json("", &user).is_ok();
                    if ok {
                        b.found(&vec![one_finding(); FINDINGS_PER_BATCH as usize], &[file("a")]);
                    }
                    usize::from(ok)
                };
                let all: Vec<_> = (0..8).map(|_| s.spawn(run)).collect();
                all.into_iter().map(|h| h.join().unwrap()).sum()
            });
            assert_eq!(answered, 3);
            // Every finding's check still fits.
            budget.checking();
            for _ in 0..12 {
                assert!(budget.ask(Job::Check, check, None).map(|h| h.used(Some(check))).is_ok());
            }
            assert_eq!(budget.checks_refused(), 0);
        }
    }

    /// Exact fixes make a request's reply and its second looks larger; the
    /// room kept says so.
    #[test]
    fn exact_fixes_asked_for_are_reckoned_with() {
        let usd = Rate::usd((1.0, 10.0));
        let off = Rates { review: usd, check: usd, summary: usd, decision: usd, checks: true, ..plain() };
        let on = Rates { fixes: true, ..off };
        let output = |r: &Rates| (r.one_review(4_000) * 1e6 - 1_000.0) / 10.0;
        assert_eq!((output(&off).round(), output(&on).round()), (2_600.0, 3_198.0));
        assert_eq!(((on.one_check(0) - off.one_check(0)) * 1e6).round(), 300.0);
        assert!((on.one_summary(4_000) - off.one_summary(4_000)).abs() < 1e-12);
        // A call holds as much as the plan reckoned with.
        let budget = Budget::new(Limit::Usd(1.0), on);
        let held_by_a_call = Mutex::new(0.0);
        struct Looks<'a>(&'a Budget, &'a Mutex<f64>);
        impl ChatModel for Looks<'_> {
            fn complete_json(&self, _: &str, _: &str) -> Result<ChatReply> {
                *self.1.lock().unwrap() = held(self.0).0;
                Err(anyhow::anyhow!("x"))
            }
        }
        let model = Looks(&budget, &held_by_a_call);
        let _ = Metered::new(&budget, &model, None, None, None).review().complete_json("", &"x".repeat(4_000));
        let was = *held_by_a_call.lock().unwrap();
        assert!((was - on.one_review(4_000)).abs() < 1e-9, "{was}");
    }

    /// Fails with what it is given.
    struct Fails(fn() -> Error);
    impl ChatModel for Fails {
        fn complete_json(&self, _: &str, _: &str) -> Result<ChatReply> {
            Err((self.0)())
        }
    }

    #[test]
    fn a_call_that_was_sent_and_failed_counts_and_one_never_sent_does_not() {
        let user = "x".repeat(chars(&[300])[0]);
        let used = |e: fn() -> Error| {
            let budget = Budget::new(tokens(1000), plain());
            let model = Fails(e);
            let m = Metered::new(&budget, &model, None, None, None);
            assert!(m.review().complete_json("", &user).is_err());
            (held(&budget).0, budget.used().round(), budget.estimated())
        };
        // Not known what it used: as was expected of it.
        assert_eq!(used(|| anyhow::anyhow!("the connection broke")), (0.0, 300.0, 1));
        assert_eq!(used(|| GivenUp { started: true }.into()), (0.0, 300.0, 1));
        assert_eq!(used(|| GivenUp { started: false }.into()), (0.0, 0.0, 0));
        // So failures alone reach the ceiling: no fourth call of 300 under 1,000.
        let budget = Budget::new(tokens(1000), plain());
        let model = Fails(|| anyhow::anyhow!("500"));
        let m = Metered::new(&budget, &model, None, None, None);
        let refusals: Vec<bool> = (0..4).map(|_| refused(&m.review().complete_json("", &user).unwrap_err())).collect();
        assert_eq!(refusals, [false, false, false, true]);
    }

    struct Decided(Result<Option<u64>, ()>);
    impl Classifier for Decided {
        fn decide(&self, _: &[Part], _: &str, _: &Ask, _: Option<Thinking>) -> Result<Decision> {
            let prompt_tokens = self.0.map_err(|()| anyhow::anyhow!("broken off"))?;
            Ok(Decision { probabilities: Ok(vec![0.1, 0.9]), prompt_tokens, completion_tokens: None, thought: false, reasoning: None })
        }
    }

    #[test]
    fn what_a_provider_counted_is_not_added_to_again() {
        // A login adds its own instructions to every call: they are expected,
        // and are in the figure it reports.
        let login = Rate::tokens(true);
        let rates = Rates { review: login, check: login, summary: login, decision: login, ..plain() };
        let part = [Part::Text("x".repeat(chars(&[10])[0]))];
        let decided = |d| {
            let budget = Budget::new(tokens(100_000), rates);
            let (chat, model) = (Says(Some(5_000)), Decided(d));
            let m = Metered::new(&budget, &chat, None, None, Some(&model));
            let _ = m.classifier().unwrap().decide(&part, "", &Ask::YesNo, None);
            (budget.used().round(), budget.estimated())
        };
        assert_eq!(decided(Ok(Some(700))), (700.0, 0));
        assert_eq!(decided(Ok(None)), (10.0 + LOGIN_CALL_TOKENS, 1));
        assert_eq!(decided(Err(())), (10.0 + LOGIN_CALL_TOKENS, 1));
        let budget = Budget::new(tokens(100_000), rates);
        let model = Says(Some(5_000));
        Metered::new(&budget, &model, None, None, None).review().complete_json("", "x").unwrap();
        assert_eq!((budget.used(), budget.estimated()), (5_000.0, 0));
    }

    #[test]
    fn the_summary_takes_its_part_of_a_low_ceiling_and_all_it_wants_of_a_high_one() {
        let (rates, request) = (plain(), 104_000);
        assert_eq!(rates.summary_room(tokens(1_000_000), request, 100_000), None);
        // 26,000 tokens of 100,000: down to a fifth, 20,000.
        assert_eq!(rates.summary_room(tokens(100_000), request, 100_000), Some(76_000));
        assert_eq!(rates.summary_room(tokens(1_000), request, 100_000), Some(LEAST_SUMMARY_CHARS));
    }
}
