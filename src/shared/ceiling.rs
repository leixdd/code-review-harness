//! What a review may use (backlog B-06, decision 0041): a ceiling in US
//! dollars for a review whose model has a price per call, in input tokens
//! for one on a login that has none; and what a review says once it was
//! reached. Plain data and its words. Which files fit is the pipeline's.

use serde::{Deserialize, Serialize};

/// The server's ceilings until somebody sets others. Far above what a usual
/// change costs (cents), so only a change that is out of the ordinary, or a
/// model that is, meets them (decision 0041 has the figures).
pub const DEFAULT_MAX_COST: f64 = 1.0;
pub const DEFAULT_MAX_INPUT_TOKENS: u64 = 1_000_000;

/// The largest values taken: past them "off" is what is meant.
pub const HIGHEST_COST: f64 = 10_000.0;
pub const HIGHEST_INPUT_TOKENS: u64 = 1_000_000_000;

/// Files named in one line before the rest is only counted.
const NAMED: usize = 5;

/// The ceilings a layer sets (the server's default, its Settings page, its
/// environment, a repository, the command line). Only one is in force for a
/// review: the dollars where its model has a price per call, else the
/// tokens (`limit`).
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize)]
pub struct Ceiling {
    /// US dollars; 0: no ceiling; `None`: this layer does not say.
    pub max_cost: Option<f64>,
    /// Input tokens, for a login with no price per call; likewise.
    pub max_input_tokens: Option<u64>,
}

impl Ceiling {
    pub const SERVER: Ceiling = Ceiling { max_cost: Some(DEFAULT_MAX_COST), max_input_tokens: Some(DEFAULT_MAX_INPUT_TOKENS) };

    /// This layer over `under`: what it does not say is the lower one's.
    pub fn over(self, under: Ceiling) -> Ceiling {
        Ceiling { max_cost: self.max_cost.or(under.max_cost), max_input_tokens: self.max_input_tokens.or(under.max_input_tokens) }
    }

    /// The one in force for a review whose model has a price per call or not.
    pub fn limit(&self, priced: bool) -> Option<Limit> {
        if priced {
            self.max_cost.filter(|c| *c > 0.0).map(Limit::Usd)
        } else {
            self.max_input_tokens.filter(|t| *t > 0).map(Limit::InputTokens)
        }
    }

    /// Both in words: "$1.00, or 1,000,000 input tokens on a login".
    pub fn words(&self) -> String {
        let said = |l: Option<Limit>| l.map_or("no ceiling".to_string(), |l| l.to_string());
        format!("{}, or {} on a login", said(self.limit(true)), said(self.limit(false)))
    }
}

/// A ceiling in US dollars as a person writes it: `0.50`, `$2`, `off` or
/// 0 (off). Each error is a sentence naming `what`.
pub fn parse_cost(text: &str, what: &str) -> Result<f64, String> {
    let t = text.trim();
    if t.eq_ignore_ascii_case("off") {
        return Ok(0.0);
    }
    check_cost(t.strip_prefix('$').unwrap_or(t).parse().unwrap_or(f64::NAN), what)
}

/// A ceiling in dollars given as a number: 0 (off), or from $0.001.
pub fn check_cost(usd: f64, what: &str) -> Result<f64, String> {
    if usd == 0.0 || (0.001..=HIGHEST_COST).contains(&usd) {
        return Ok(usd.abs());
    }
    Err(format!("{what} is an amount in US dollars from 0.001 to {HIGHEST_COST}, or 0 for no ceiling."))
}

/// A ceiling in input tokens: `1000000`, `1,000,000`, `off` or 0 (off).
pub fn parse_tokens(text: &str, what: &str) -> Result<u64, String> {
    let t = text.trim();
    if t.eq_ignore_ascii_case("off") {
        return Ok(0);
    }
    check_tokens(t.replace([',', '_'], "").parse().unwrap_or(u64::MAX), what)
}

/// A ceiling in tokens given as a number: 0 (off), or from 1,000.
pub fn check_tokens(tokens: u64, what: &str) -> Result<u64, String> {
    if tokens == 0 || (1_000..=HIGHEST_INPUT_TOKENS).contains(&tokens) {
        return Ok(tokens);
    }
    Err(format!("{what} is a number of input tokens from 1,000 to {}, or 0 for no ceiling.", grouped(HIGHEST_INPUT_TOKENS)))
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{} {}", grouped(n as u64), if n == 1 { one } else { many })
}

/// `1234567` as `1,234,567`.
pub fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Dollars with two decimals, or as many as a small amount needs.
fn dollars(usd: f64) -> String {
    let two = format!("{usd:.2}");
    if two.parse::<f64>().is_ok_and(|v| (v - usd).abs() < 1e-9) {
        return format!("${two}");
    }
    let long = format!("{usd:.4}");
    format!("${}", if long.trim_end_matches('0').ends_with('.') { &long } else { long.trim_end_matches('0') })
}

/// The ceiling in force for one review.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Limit {
    Usd(f64),
    InputTokens(u64),
}

impl Limit {
    pub fn amount(self) -> f64 {
        match self {
            Limit::Usd(v) => v,
            Limit::InputTokens(n) => n as f64,
        }
    }

    /// `used`, an amount of the same kind, in words.
    pub fn said(self, used: f64) -> String {
        match self {
            Limit::Usd(_) => dollars(used),
            Limit::InputTokens(_) => format!("{} input tokens", grouped(used.round() as u64)),
        }
    }
}

impl std::fmt::Display for Limit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.said(self.amount()))
    }
}

/// How a review under a ceiling will likely end, said before it starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    LikelyAll,
    MayBeCut,
    WillBeCut,
}

/// A file with why it comes where it does in the order of risk: a sentence
/// part of ours (`split_diff::rank`), never text from the change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RankedFile {
    pub file: String,
    pub why: String,
}

/// "`a.rs`, `b.rs` and 78 more", as plain text.
pub fn named(files: &[RankedFile]) -> String {
    let shown: Vec<&str> = files.iter().take(NAMED).map(|f| f.file.as_str()).collect();
    match files.len().saturating_sub(NAMED) {
        0 => shown.join(", "),
        n => format!("{} and {n} more", shown.join(", ")),
    }
}

/// A review its ceiling cut: files left out, or findings not checked.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Cut {
    pub limit: Limit,
    /// What its calls used, in the ceiling's own unit.
    pub used: f64,
    /// How many of those calls gave no figure (they failed or were given up
    /// after they were sent) and count as was expected of them.
    #[serde(default)]
    pub estimated: u32,
    /// The files there were to review (those skipped on purpose are not
    /// counted), and how many of them were reviewed whole.
    pub files: u32,
    pub reviewed: u32,
    /// The files reviewed and those left out, each riskiest first with why.
    /// A pull request's list of its reviews does without `taken`.
    #[serde(default)]
    pub taken: Vec<RankedFile>,
    pub left_out: Vec<RankedFile>,
    /// Findings whose second look did not fit any more.
    #[serde(default)]
    pub unchecked: u32,
}

impl Cut {
    /// "Reviewed 40 of 120 files: the ceiling of $0.50 was reached."; when
    /// only checks did not fit, that.
    pub fn line(&self) -> String {
        if self.left_out.is_empty() {
            return format!("{} not checked a second time: the ceiling of {} was reached.", plural(self.unchecked as usize, "finding was", "findings were"), self.limit);
        }
        format!("Reviewed {} of {}: the ceiling of {} was reached.", grouped(self.reviewed.into()), plural(self.files as usize, "file", "files"), self.limit)
    }

    /// What was used, and that the riskiest files came first.
    pub fn detail(&self) -> String {
        let checks = if self.unchecked > 0 && !self.left_out.is_empty() { format!(" {} not checked a second time for the same reason.", plural(self.unchecked as usize, "finding was", "findings were")) } else { String::new() };
        let why = if self.used > self.limit.amount() { "more than was estimated: requests under way when the ceiling was reached were finished, and no new one started" } else { "the next request did not fit in what was left" };
        let (about, guessed) = match self.estimated {
            0 => ("", String::new()),
            n => ("about ", format!(" ({} by estimate: what {} used was not reported)", plural(n as usize, "call", "calls"), if n == 1 { "it" } else { "they" })),
        };
        format!("It used {about}{}{guessed}; {why}. The riskiest files came first; which of those at the edge still fit depends on what the requests before them really used.{checks}", self.limit.said(self.used))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_layer_leaves_a_ceiling_sets_its_own_or_takes_it_off() {
        let server = Ceiling::SERVER;
        let own = |max_cost, max_input_tokens| Ceiling { max_cost, max_input_tokens }.over(server);
        assert_eq!(own(None, None), server);
        assert_eq!(own(Some(0.25), None).limit(true), Some(Limit::Usd(0.25)));
        assert_eq!(own(Some(0.0), None).limit(true), None);
        // Each kind of review has its own: one is never the other's.
        assert_eq!(own(Some(0.0), None).limit(false), Some(Limit::InputTokens(1_000_000)));
        assert_eq!(own(None, Some(0)).limit(false), None);
        assert_eq!(Ceiling::default().limit(true), None);
        assert_eq!(server.words(), "$1.00, or 1,000,000 input tokens on a login");
    }

    #[test]
    fn amounts_are_read_as_people_write_them_and_refused_with_a_sentence() {
        for (text, want) in [("0.50", 0.5), ("$2", 2.0), ("off", 0.0), (" OFF ", 0.0), ("0", 0.0)] {
            assert_eq!(parse_cost(text, "--max-cost"), Ok(want), "{text}");
        }
        for bad in ["", "-1", "0.0001", "NaN", "inf", "ten", "10001"] {
            assert!(parse_cost(bad, "--max-cost").unwrap_err().starts_with("--max-cost is an amount in US dollars"), "{bad}");
        }
        for (text, want) in [("1,000,000", 1_000_000), ("50_000", 50_000), ("off", 0), ("0", 0)] {
            assert_eq!(parse_tokens(text, "x"), Ok(want), "{text}");
        }
        for bad in ["", "-5", "999", "1.5", "99999999999999999999"] {
            assert!(parse_tokens(bad, "x").is_err(), "{bad}");
        }
    }

    #[test]
    fn a_cut_review_says_how_much_was_reviewed_and_why() {
        let f = |i: usize| RankedFile { file: format!("f{i}.rs"), why: "code".into() };
        let mut cut = Cut { limit: Limit::Usd(0.5), used: 0.4312, estimated: 0, files: 120, reviewed: 40, taken: vec![], left_out: (0..80).map(f).collect(), unchecked: 2 };
        assert_eq!(cut.line(), "Reviewed 40 of 120 files: the ceiling of $0.50 was reached.");
        assert_eq!(named(&cut.left_out), "f0.rs, f1.rs, f2.rs, f3.rs, f4.rs and 75 more");
        assert!(cut.detail().starts_with("It used $0.4312;") && cut.detail().contains("2 findings were not checked a second time"), "{}", cut.detail());
        cut.estimated = 2;
        assert!(cut.detail().starts_with("It used about $0.4312 (2 calls by estimate: what they used was not reported);"), "{}", cut.detail());
        cut.left_out.clear();
        assert_eq!(cut.line(), "2 findings were not checked a second time: the ceiling of $0.50 was reached.");
        assert_eq!(Limit::InputTokens(1_234_567).to_string(), "1,234,567 input tokens");
        assert_eq!((Limit::Usd(0.002).to_string(), Limit::Usd(3.0).to_string()), ("$0.002".into(), "$3.00".into()));
        assert_eq!(serde_json::to_string(&Limit::Usd(0.5)).unwrap(), r#"{"usd":0.5}"#);
    }
}
