use crate::shared::ceiling::{Limit, Outcome, RankedFile};
use serde::{Deserialize, Serialize};

// The figures below come from one real run (2026-12-21, a two-file Next.js
// change through Novita's deepseek flash model): a review request of 6,960
// characters was 1,743 input tokens and 2,609 output tokens; nine checks
// averaged 648 input and 349 output tokens. One run is a starting point,
// not a calibration: recalibrate on stored reviews once there are some.

/// Characters of a request per input token.
pub const CHARS_PER_TOKEN: f64 = 4.0;
/// Output tokens per review request, thinking included.
pub const REVIEW_OUTPUT_TOKENS: f64 = 2_600.0;
/// How much longer a reply is when exact fixes are asked for: measured on
/// six runs of the evaluation set (decision 0042). What the request itself
/// grows by is in its characters.
pub const EXACT_FIX_OUTPUT_FACTOR: f64 = 1.23;
/// Findings expected from one batch, each checked once. An assumption: the
/// one run, on a change written to be full of bugs, had nine.
pub const FINDINGS_PER_BATCH: f64 = 4.0;
/// Input and output tokens of one check. The input is the chat check's
/// measured size (the nine checks of that run); a decision check shows the
/// model about the same text (the finding and its hunk, with a shorter
/// question and no reply format), so the same figure is used for it, with
/// no output billed (backlog B-28: calibrate on real decision checks).
pub const CHECK_INPUT_TOKENS: f64 = 650.0;
pub const CHECK_OUTPUT_TOKENS: f64 = 350.0;
/// Output tokens of the summary of the change, thinking included.
/// PROVISIONAL: seven real calls of up to 24,000 characters wrote 190 to
/// 1,351, one of 100,000 characters 2,579 (decision 0038). The most of
/// them: too much for a small change, which costs little either way.
pub const SUMMARY_OUTPUT_TOKENS: f64 = 2_600.0;
/// Every request is asked at most this many times (the summary's once).
pub const MAX_ATTEMPTS: f64 = 3.0;
/// A decision check is asked at most this many times.
pub const MAX_DECISION_ATTEMPTS: f64 = 2.0;
/// The share of decision checks expected to reason (their answer falls in
/// the unsure band). PROVISIONAL: from the marketing harness's runs, where
/// thinking ran on 2-3 of 15-18 checks per run; none of the seven real
/// decision checks of 2026-12-21 here reasoned. Recalibrate on stored
/// reviews.
pub const DECISION_REASONING_SHARE: f64 = 0.15;
/// How many times its input a decision call that reasons is billed for.
/// PROVISIONAL: one measured call (2026-12-21), 3,327 input tokens with
/// thinking against 726 for the same check without; the marketing harness
/// measured about 4x.
pub const DECISION_REASONING_INPUT_FACTOR: f64 = 4.6;

/// Output tokens of one review request; `fixes`: exact fixes are asked for.
pub fn review_output_tokens(fixes: bool) -> f64 {
    REVIEW_OUTPUT_TOKENS * if fixes { EXACT_FIX_OUTPUT_FACTOR } else { 1.0 }
}

/// The input tokens expected for one decision check, reasoning included on
/// average.
pub fn decision_check_input_tokens() -> f64 {
    CHECK_INPUT_TOKENS * (1.0 + DECISION_REASONING_SHARE * (DECISION_REASONING_INPUT_FACTOR - 1.0))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Estimate {
    pub batches: usize,
    pub review_input_tokens: u64,
    pub review_output_tokens: u64,
    pub check_calls: u64,
    pub check_tokens: u64,
    pub review_usd: f64,
    pub checks_usd: f64,
    pub total_usd: f64,
    /// The total if every request is asked all three times.
    pub up_to_usd: f64,
    /// Whether the dollar figures apply: `true` on the API, priced per
    /// call; `false` on a login with no per-call price, where every `*_usd`
    /// figure is 0 and means nothing (the token figures still apply).
    #[serde(default = "priced")]
    pub priced: bool,
    /// When `priced` is false: why, in a sentence.
    #[serde(default)]
    pub no_price: Option<String>,
    /// Which model the checks are priced for: `chat`, or `decision` (input
    /// tokens only, at the decision model's price). Estimates from before
    /// are `chat`.
    #[serde(default = "chat")]
    pub checks_by: String,
    /// When the checks use the decision model: what they are expected to be
    /// billed, in US dollars. It is billed per call on any route, so it is
    /// set even when `priced` is false and the other dollar figures are 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checks_billed_usd: Option<f64>,
    /// The summary of the change, when the run is asked for one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<SummaryEstimate>,
    /// What the review's ceiling would do to it; `None` without a ceiling.
    /// The figures above are the whole change's all the same.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ceiling: Option<CeilingEstimate>,
}

/// The ceiling against the estimate (decision 0041): how a review started
/// now would likely end. Never which files for certain: that depends on
/// what the requests really use.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CeilingEstimate {
    pub limit: Limit,
    pub outcome: Outcome,
    /// What the whole change is expected to use, and at most (each request
    /// at its longest, with all the findings room is kept for), in the
    /// ceiling's own unit.
    pub expected: f64,
    pub most: f64,
    pub files: u32,
    /// The files that come last and so are left out first, in the order of
    /// risk, each with why it comes where it does: about those that would
    /// not fit. Empty when likely all fit.
    pub last: Vec<RankedFile>,
    /// The above in a sentence.
    pub line: String,
}

impl CeilingEstimate {
    pub fn new(limit: Limit, outcome: Outcome, (expected, most): (f64, f64), files: usize, last: Vec<RankedFile>) -> CeilingEstimate {
        let rest = "The riskiest files come first, and what does not fit is listed as not reviewed.";
        let line = match outcome {
            Outcome::LikelyAll => format!("Likely all of it within the ceiling of {limit} for a review (about {} expected).", limit.said(expected)),
            Outcome::MayBeCut => format!("May be cut by the ceiling of {limit}: about {} expected, {} at most. {rest}", limit.said(expected), limit.said(most)),
            Outcome::WillBeCut => format!("Will be cut by the ceiling of {limit}: the whole change would use about {}, and about {} of {files} files fit. {rest}", limit.said(expected), files.saturating_sub(last.len())),
        };
        CeilingEstimate { limit, outcome, expected, most, files: files as u32, last, line }
    }
}

/// The summary's one request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SummaryEstimate {
    pub input_tokens: u64,
    pub output_tokens: u64,
    /// What it is billed, on whatever route its own job takes; `None` on a
    /// login. Part of `total_usd` only when `priced`.
    pub billed_usd: Option<f64>,
}

impl Estimate {
    /// Adds the summary's request, of `request_chars` characters, at its
    /// job's prices (`None`: on a login). It is asked once at most.
    pub fn add_summary(&mut self, request_chars: usize, prices: Option<(f64, f64)>) {
        let input = request_chars as f64 / CHARS_PER_TOKEN;
        let billed_usd = prices.map(|(i, o)| (input * i + SUMMARY_OUTPUT_TOKENS * o) / 1_000_000.0);
        if let (true, Some(usd)) = (self.priced, billed_usd) {
            self.total_usd += usd;
            self.up_to_usd += usd;
        }
        self.summary = Some(SummaryEstimate { input_tokens: input.round() as u64, output_tokens: SUMMARY_OUTPUT_TOKENS as u64, billed_usd });
    }
}

fn priced() -> bool {
    true
}

fn chat() -> String {
    "chat".to_string()
}

/// `request_chars`: the characters of each batch's whole request (system,
/// task, guidelines and diff). `prices`: US dollars per million input and
/// output tokens.
pub fn estimate(request_chars: &[usize], checks: bool, prices: (f64, f64)) -> Estimate {
    estimate_with(request_chars, checks, prices, None, false)
}

/// `estimate`, with the checks on the decision model when `decision_price`
/// (US dollars per million input tokens) is given; `fixes`: exact fixes
/// are asked for.
pub fn estimate_with(request_chars: &[usize], checks: bool, prices: (f64, f64), decision_price: Option<f64>, fixes: bool) -> Estimate {
    let batches = request_chars.len();
    let input: f64 = request_chars.iter().map(|c| *c as f64 / CHARS_PER_TOKEN).sum();
    let output = batches as f64 * review_output_tokens(fixes);
    let check_calls = if checks { batches as f64 * FINDINGS_PER_BATCH } else { 0.0 };
    let usd = |i: f64, o: f64| (i * prices.0 + o * prices.1) / 1_000_000.0;
    let review_usd = usd(input, output);
    let (checks_usd, check_tokens, check_attempts) = match decision_price {
        Some(price) => (check_calls * decision_check_input_tokens() * price / 1_000_000.0, check_calls * decision_check_input_tokens(), MAX_DECISION_ATTEMPTS),
        None => (usd(check_calls * CHECK_INPUT_TOKENS, check_calls * CHECK_OUTPUT_TOKENS), check_calls * (CHECK_INPUT_TOKENS + CHECK_OUTPUT_TOKENS), MAX_ATTEMPTS),
    };
    Estimate {
        batches,
        review_input_tokens: input.round() as u64,
        review_output_tokens: output.round() as u64,
        check_calls: check_calls.round() as u64,
        check_tokens: check_tokens.round() as u64,
        review_usd,
        checks_usd,
        total_usd: review_usd + checks_usd,
        up_to_usd: review_usd * MAX_ATTEMPTS + checks_usd * check_attempts,
        priced: true,
        no_price: None,
        checks_by: if decision_price.is_some() { "decision" } else { "chat" }.to_string(),
        checks_billed_usd: decision_price.map(|_| checks_usd),
        summary: None,
        ceiling: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asking_for_exact_fixes_makes_the_reply_longer_and_nothing_else() {
        let (off, on) = (estimate_with(&[4_000; 2], true, (1.0, 10.0), None, false), estimate_with(&[4_000; 2], true, (1.0, 10.0), None, true));
        assert_eq!((off.review_output_tokens, on.review_output_tokens), (5_200, 6_396));
        assert_eq!((off.review_input_tokens, off.checks_usd), (on.review_input_tokens, on.checks_usd));
        assert!(on.total_usd > off.total_usd);
    }

    #[test]
    fn the_estimate_follows_the_batches_and_the_prices() {
        let e = estimate(&[40_000, 40_000], true, (0.3, 1.2));
        assert_eq!((e.batches, e.review_input_tokens, e.review_output_tokens, e.check_calls), (2, 20_000, 5_200, 8));
        assert!((e.review_usd - (20_000.0 * 0.3 + 5_200.0 * 1.2) / 1e6).abs() < 1e-9);
        assert!((e.total_usd - e.review_usd - 8.0 * (650.0 * 0.3 + 350.0 * 1.2) / 1e6).abs() < 1e-9);
        assert!((e.up_to_usd - 3.0 * e.total_usd).abs() < 1e-12);
        let none = estimate(&[], true, (0.3, 1.2));
        assert_eq!((none.batches, none.total_usd), (0, 0.0));
        assert_eq!(estimate(&[33_000], false, (0.3, 1.2)).check_calls, 0);
    }

    #[test]
    fn the_summary_is_one_request_at_its_own_prices() {
        let mut e = estimate(&[40_000], true, (0.3, 1.2));
        let before = e.clone();
        e.add_summary(8_000, Some((1.0, 2.0)));
        let usd = (2_000.0 + 2.0 * SUMMARY_OUTPUT_TOKENS) / 1e6;
        assert!((e.total_usd - before.total_usd - usd).abs() < 1e-12 && (e.up_to_usd - before.up_to_usd - usd).abs() < 1e-12);
        assert_eq!((e.batches, e.summary.as_ref().unwrap().input_tokens), (1, 2_000));
        // Its job on a login: nothing billed; the review's on one: said apart.
        let mut login = before.clone();
        login.add_summary(8_000, None);
        assert_eq!((login.total_usd, login.summary.unwrap().billed_usd), (before.total_usd, None));
        let mut unpriced = Estimate { priced: false, total_usd: 0.0, up_to_usd: 0.0, ..before };
        unpriced.add_summary(8_000, Some((1.0, 2.0)));
        assert_eq!(unpriced.total_usd, 0.0);
        assert!((unpriced.summary.unwrap().billed_usd.unwrap() - usd).abs() < 1e-12);
    }

    #[test]
    fn decision_checks_are_priced_on_input_only_at_the_decision_price() {
        let chat = estimate(&[40_000], true, (0.3, 1.2));
        let d = estimate_with(&[40_000], true, (0.3, 1.2), Some(0.03), false);
        assert_eq!((chat.checks_by.as_str(), d.checks_by.as_str()), ("chat", "decision"));
        // 650 tokens a check, and 15% of checks reasoning at 4.6 times that.
        assert!((decision_check_input_tokens() - 650.0 * 1.54).abs() < 1e-9);
        assert_eq!((d.check_calls, d.check_tokens), (4, 4_004));
        assert!((d.checks_usd - 4.0 * 1001.0 * 0.03 / 1e6).abs() < 1e-15);
        assert_eq!(d.checks_billed_usd, Some(d.checks_usd));
        assert_eq!(chat.checks_billed_usd, None);
        assert_eq!(d.review_usd, chat.review_usd);
        assert!((d.up_to_usd - (3.0 * d.review_usd + 2.0 * d.checks_usd)).abs() < 1e-15);
        // About twenty times cheaper per check than the chat model at these prices, reasoning included.
        assert!(chat.checks_usd / d.checks_usd > 15.0, "{} vs {}", chat.checks_usd, d.checks_usd);
        // An estimate stored before is the chat model's.
        let mut old = serde_json::to_value(&chat).unwrap();
        old.as_object_mut().unwrap().remove("checks_by");
        assert_eq!(serde_json::from_value::<Estimate>(old).unwrap().checks_by, "chat");
    }
}
