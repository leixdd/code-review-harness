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
/// Findings expected from one batch, each checked once. An assumption: the
/// one run, on a change written to be full of bugs, had nine.
pub const FINDINGS_PER_BATCH: f64 = 4.0;
/// Input and output tokens of one check.
pub const CHECK_INPUT_TOKENS: f64 = 650.0;
pub const CHECK_OUTPUT_TOKENS: f64 = 350.0;
/// Every request is asked at most this many times.
pub const MAX_ATTEMPTS: f64 = 3.0;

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
}

fn priced() -> bool {
    true
}

/// `request_chars`: the characters of each batch's whole request (system,
/// task, guidelines and diff). `prices`: US dollars per million input and
/// output tokens.
pub fn estimate(request_chars: &[usize], checks: bool, prices: (f64, f64)) -> Estimate {
    let batches = request_chars.len();
    let input: f64 = request_chars.iter().map(|c| *c as f64 / CHARS_PER_TOKEN).sum();
    let output = batches as f64 * REVIEW_OUTPUT_TOKENS;
    let check_calls = if checks { batches as f64 * FINDINGS_PER_BATCH } else { 0.0 };
    let usd = |i: f64, o: f64| (i * prices.0 + o * prices.1) / 1_000_000.0;
    let review_usd = usd(input, output);
    let checks_usd = usd(check_calls * CHECK_INPUT_TOKENS, check_calls * CHECK_OUTPUT_TOKENS);
    Estimate {
        batches,
        review_input_tokens: input.round() as u64,
        review_output_tokens: output.round() as u64,
        check_calls: check_calls.round() as u64,
        check_tokens: (check_calls * (CHECK_INPUT_TOKENS + CHECK_OUTPUT_TOKENS)).round() as u64,
        review_usd,
        checks_usd,
        total_usd: review_usd + checks_usd,
        up_to_usd: (review_usd + checks_usd) * MAX_ATTEMPTS,
        priced: true,
        no_price: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
