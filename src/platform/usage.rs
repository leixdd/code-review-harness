//! Counting what each call used, as the provider reported it, and working
//! out the cost from the prices applied. The raw usage and the prices are
//! both kept, so a cost can be worked out again later. A run on a
//! subscription's login (a command-line agent) has no per-call price: its
//! tokens are counted, no cost is worked out, and the figure the tool
//! itself reported is kept apart, as the tool's, never as a charge.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The tokens a provider reported for one call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenUsage {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
}

/// Every call to the chat model made for one purpose: retries and replies
/// that could not be used included.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ChatUsage {
    pub calls: u64,
    /// No reply came back (network or HTTP error): not priced.
    pub failed_calls: u64,
    /// Replies that did not say what they used.
    pub calls_without_usage: u64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    /// The dollars the provider itself reported for these calls, when it
    /// did (a command-line agent's own figure; not a charge on a
    /// subscription).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported_cost_usd: Option<f64>,
    /// Requests asked again after an attempt brought no usable answer
    /// (`provider::complete_parsed`); none in usage stored before.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub retries: u64,
    /// Replies that used all the output tokens the model may use before
    /// they answered (asked no more: the same request would end the same
    /// way); none in usage stored before.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub out_of_tokens: u64,
    /// Replies that came back but could not be used (no text, or text the
    /// parser could not read), out of tokens apart; none in usage stored
    /// before.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub unusable_replies: u64,
    /// Calls given up before an answer came (the summary's, when the rest
    /// of the review no longer waits): what they used, and what they were
    /// charged, is not known and is in no figure; none in usage stored
    /// before.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub given_up: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

impl ChatUsage {
    /// Adds a figure the provider reported for one call.
    pub fn add_reported_cost(&mut self, cost: Option<f64>) {
        if let Some(c) = cost {
            self.reported_cost_usd = Some(self.reported_cost_usd.unwrap_or(0.0) + c);
        }
    }

    pub fn add_reply(&mut self, usage: Option<TokenUsage>) {
        self.calls += 1;
        match usage {
            Some(u) => {
                self.prompt_tokens += u.prompt_tokens;
                self.completion_tokens += u.completion_tokens;
            }
            None => self.calls_without_usage += 1,
        }
    }

    pub fn add(&mut self, other: &ChatUsage) {
        self.calls += other.calls;
        self.failed_calls += other.failed_calls;
        self.calls_without_usage += other.calls_without_usage;
        self.prompt_tokens += other.prompt_tokens;
        self.completion_tokens += other.completion_tokens;
        self.add_reported_cost(other.reported_cost_usd);
        self.retries += other.retries;
        self.out_of_tokens += other.out_of_tokens;
        self.unusable_replies += other.unusable_replies;
        self.given_up += other.given_up;
    }
}

/// Every call to the decision model made for one purpose (a `Classifier`
/// in `provider.rs`): retries and replies that could not be used included.
/// Only input tokens are billed.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ClassifierUsage {
    /// Calls that got a reply, usable or not.
    pub calls: u64,
    /// Calls that got no reply (network or HTTP error): not priced.
    pub failed_calls: u64,
    /// Replies that did not say what they used.
    #[serde(default)]
    pub calls_without_usage: u64,
    pub prompt_tokens: u64,
    /// Output tokens (the model's thinking, when it thought): not billed.
    #[serde(default)]
    pub completion_tokens: u64,
    /// Requests asked again after an attempt brought no usable answer
    /// (`check_finding`'s decision attempts); none in usage stored before.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub retries: u64,
}

impl ClassifierUsage {
    pub fn add_reply(&mut self, prompt_tokens: Option<u64>, completion_tokens: Option<u64>) {
        self.calls += 1;
        match prompt_tokens {
            Some(t) => self.prompt_tokens += t,
            None => self.calls_without_usage += 1,
        }
        self.completion_tokens += completion_tokens.unwrap_or(0);
    }

    pub fn add(&mut self, other: &ClassifierUsage) {
        self.calls += other.calls;
        self.failed_calls += other.failed_calls;
        self.calls_without_usage += other.calls_without_usage;
        self.prompt_tokens += other.prompt_tokens;
        self.completion_tokens += other.completion_tokens;
        self.retries += other.retries;
    }
}

/// US dollars per million tokens, and where the figures came from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Prices {
    pub input_per_m: f64,
    pub output_per_m: f64,
    /// `provider` (its model list), `settings` (the flags) or
    /// `subscription` (a login with no per-call price: both prices are 0
    /// and no cost is worked out).
    pub from: String,
}

impl Prices {
    pub fn cost(&self, prompt_tokens: u64, completion_tokens: u64) -> f64 {
        (prompt_tokens as f64 * self.input_per_m + completion_tokens as f64 * self.output_per_m) / 1_000_000.0
    }
}

/// What a run used: the chat calls per tool (by the tool's folder name),
/// the wall-clock seconds per stage, and the cost at the prices applied.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    pub version: u32,
    /// Where the calls went: `api`, `claude-cli` or `opencode-cli`. Stored
    /// usage from before there was a choice is `api`.
    #[serde(default = "api")]
    pub provider: String,
    /// The model asked for; empty when a command-line agent used its own
    /// default.
    pub chat_model: String,
    pub by_tool: BTreeMap<String, ChatUsage>,
    pub stages: BTreeMap<String, f64>,
    pub run_secs: f64,
    pub prices: Option<Prices>,
    /// The cost at the prices applied: money billed per call. `None` on a
    /// subscription's login.
    pub cost_usd: Option<f64>,
    /// On a subscription's login: the sum of what the tool itself reported,
    /// which is the tool's figure and not a charge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported_cost_usd: Option<f64>,
    /// The decision model asked, when the run used it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub classifier_model: String,
    /// The decision model's calls per tool (`check-finding`); empty in
    /// usage from before it, and in a run that did not use it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub classifier_by_tool: BTreeMap<String, ClassifierUsage>,
    /// The decision model's price in US dollars per million input tokens
    /// (its output is not billed), when the run used it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub classifier_price_per_m: Option<f64>,
    /// What the decision model's calls cost (input tokens at its price).
    /// On the API it is also part of `cost_usd`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub classifier_cost_usd: Option<f64>,
    /// The lines the decision model's chance was judged by, and where they
    /// came from, when the run used it; none in usage stored before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_lines: Option<LinesUsed>,
    /// What each model job used and where each value came from (`review`,
    /// `check`; decision 0032); empty in usage stored before.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub jobs: BTreeMap<String, JobUsed>,
    /// A tool's chat calls priced apart from `prices`, when its job ran on
    /// another provider than the review (a check on the API under a login,
    /// or on a login under the API); empty when every chat call had the
    /// review's prices.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tool_prices: BTreeMap<String, Prices>,
    /// What the chat calls priced in `tool_prices` cost, billed per call
    /// (none on a login); also part of `cost_usd` when that is worked out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other_billed_usd: Option<f64>,
}

/// One model job as a run used it: the provider (`api`, `claude-cli`,
/// `opencode-cli`, `decision`), the model (empty: the agent's own
/// default), the effort sent (none: none sent), the base URL (only for a
/// provider reached at one; never a key), what was asked for when it is
/// not the provider itself (`auto`, `chat`), and where each of
/// `provider`, `model`, `effort`, `base_url` came from (`env`, `saved`,
/// `default`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct JobUsed {
    pub provider: String,
    #[serde(default)]
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked: Option<String>,
    #[serde(default)]
    pub from: BTreeMap<String, String>,
}

impl JobUsed {
    /// "claude-cli opus (effort medium)", "decision autotrust/jev-27b-vl at
    /// api.novita.ai": one line, the same for the same combination.
    pub fn line(&self) -> String {
        let mut s = self.provider.clone();
        s.push(' ');
        s.push_str(if self.model.is_empty() { "(its default model)" } else { &self.model });
        if let Some(e) = &self.effort {
            s.push_str(&format!(" (effort {e})"));
        }
        if let Some(u) = &self.base_url {
            let host = u.split("://").nth(1).unwrap_or(u).split('/').next().unwrap_or("");
            s.push_str(&format!(" at {host}"));
        }
        s
    }
}

/// The lines a run's decision checks used: confirmed at or above
/// `confirm_at`, rejected at or below `reject_at` (fractions), and where
/// they came from: `flag` (the command line or the environment),
/// `profile` (the decision model's profile on the server) or `file` (the
/// instruction file's).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LinesUsed {
    pub confirm_at: f64,
    pub reject_at: f64,
    pub source: LinesSource,
}

/// Where a run's decision lines came from, in the order they win: a flag,
/// the environment, the decision model's profile, the instruction file.
/// Stored with each review as its lowercase name; a name this build does
/// not know is read as `Unknown`, so a stored review always loads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LinesSource {
    Flag,
    Env,
    Profile,
    File,
    #[serde(other)]
    Unknown,
}

impl LinesSource {
    pub fn name(self) -> &'static str {
        match self {
            LinesSource::Flag => "flag",
            LinesSource::Env => "env",
            LinesSource::Profile => "profile",
            LinesSource::File => "file",
            LinesSource::Unknown => "unknown",
        }
    }
}

impl std::fmt::Display for LinesSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

fn api() -> String {
    "api".to_string()
}

/// Empty, on the API: the provider is `api`, as serde reads usage stored
/// without one.
impl Default for Usage {
    fn default() -> Usage {
        Usage {
            version: 0,
            provider: api(),
            chat_model: String::new(),
            by_tool: BTreeMap::new(),
            stages: BTreeMap::new(),
            run_secs: 0.0,
            prices: None,
            cost_usd: None,
            reported_cost_usd: None,
            classifier_model: String::new(),
            classifier_by_tool: BTreeMap::new(),
            classifier_price_per_m: None,
            classifier_cost_usd: None,
            decision_lines: None,
            jobs: BTreeMap::new(),
            tool_prices: BTreeMap::new(),
            other_billed_usd: None,
        }
    }
}

impl Usage {
    pub fn new(chat_model: &str) -> Usage {
        Usage { version: 1, chat_model: chat_model.to_string(), ..Usage::default() }
    }

    pub fn tool(&mut self, tool: &str) -> &mut ChatUsage {
        self.by_tool.entry(tool.to_string()).or_default()
    }

    pub fn total(&self) -> ChatUsage {
        let mut all = ChatUsage::default();
        for u in self.by_tool.values() {
            all.add(u);
        }
        all
    }

    /// The decision model's calls for `tool`.
    pub fn classifier_tool(&mut self, tool: &str) -> &mut ClassifierUsage {
        self.classifier_by_tool.entry(tool.to_string()).or_default()
    }

    /// Every decision-model call of the run.
    pub fn classifier_total(&self) -> ClassifierUsage {
        let mut all = ClassifierUsage::default();
        for u in self.classifier_by_tool.values() {
            all.add(u);
        }
        all
    }

    /// Sets the decision model's price, in US dollars per million input
    /// tokens, and works the costs out again. Calling it again with the same
    /// price changes nothing.
    pub fn price_classifier(&mut self, per_m: f64) {
        self.classifier_price_per_m = Some(per_m);
        self.work_out_costs();
    }

    /// Sets the chat model's prices and works the costs out again: the
    /// decision model's cost, if priced, stays in.
    pub fn price(&mut self, prices: Prices) {
        self.prices = Some(prices);
        self.work_out_costs();
    }

    /// Prices one tool's chat calls apart from the review's (its job ran on
    /// another provider); a subscription's prices make them unbilled.
    pub fn price_tool(&mut self, tool: &str, prices: Prices) {
        self.tool_prices.insert(tool.to_string(), prices);
        self.work_out_costs();
    }

    /// What one tool's chat calls were billed, part of the costs above: at
    /// its own prices or the review's; 0 with no call or on a login, `None`
    /// when no price is known, or when a call billed per call was given up.
    pub fn billed_for(&self, tool: &str) -> Option<f64> {
        let Some(u) = self.by_tool.get(tool).filter(|u| u.calls + u.given_up > 0) else { return Some(0.0) };
        let prices = self.tool_prices.get(tool).or(self.prices.as_ref())?;
        (u.given_up == 0 || prices.from == "subscription").then(|| prices.cost(u.prompt_tokens, u.completion_tokens))
    }

    /// Calls given up that may have been billed, for an amount not known:
    /// the costs above are then the least it was.
    pub fn given_up_billed(&self) -> u64 {
        let billed = |tool: &str| self.tool_prices.get(tool).or(self.prices.as_ref()).is_none_or(|p| p.from != "subscription");
        self.by_tool.iter().filter(|(tool, _)| billed(tool)).map(|(_, u)| u.given_up).sum()
    }

    /// That calls were given up, in a sentence; `None` when none were.
    pub fn given_up_note(&self) -> Option<String> {
        let n = self.total().given_up;
        let calls = if n == 1 { "1 call was".to_string() } else { format!("{n} calls were") };
        let they = if n == 1 { "it" } else { "they" };
        let billed = match self.given_up_billed() {
            0 => "",
            1 if n == 1 => " It may have been billed: a cost shown is the least it was.",
            all if all == n => " They may have been billed: a cost shown is the least it was.",
            _ => " Some may have been billed: a cost shown is the least it was.",
        };
        (n > 0).then(|| format!("{calls} given up before an answer: what {they} used is not known.{billed}"))
    }

    /// The chat calls of the tools priced with the review's prices.
    fn review_priced(&self) -> ChatUsage {
        let mut all = ChatUsage::default();
        for (tool, u) in &self.by_tool {
            if !self.tool_prices.contains_key(tool) {
                all.add(u);
            }
        }
        all
    }

    /// A run on a subscription's login: no per-call price and no cost for
    /// the chat calls; the figures the tool reported are summed apart. The
    /// decision model's calls, billed per call even then, keep their cost
    /// in `classifier_cost_usd`.
    pub fn on_login(&mut self) {
        self.prices = Some(Prices { input_per_m: 0.0, output_per_m: 0.0, from: "subscription".into() });
        self.work_out_costs();
    }

    /// The one place the costs are worked out, from the usage and the
    /// prices set so far, whatever order they were set in and however many
    /// times: the decision model's calls at its price (when it has calls and
    /// a price), and `cost_usd`, the chat calls at their prices plus the
    /// decision model's cost (none on a login, or before any chat price).
    fn work_out_costs(&mut self) {
        self.classifier_cost_usd = match self.classifier_price_per_m {
            Some(per_m) if !self.classifier_by_tool.is_empty() => Some(self.classifier_total().prompt_tokens as f64 * per_m / 1_000_000.0),
            _ => None,
        };
        // Tools whose job ran on another provider, at their own prices
        // (a login's are not billed).
        let mut other: Option<f64> = None;
        for (tool, p) in &self.tool_prices {
            if let (Some(u), true) = (self.by_tool.get(tool), p.from != "subscription") {
                *other.get_or_insert(0.0) += p.cost(u.prompt_tokens, u.completion_tokens);
            }
        }
        self.other_billed_usd = other;
        // On a login, the tool's own figure for the calls it made (a tool
        // priced apart is not one of them), whatever order prices were set in.
        if self.prices.as_ref().is_some_and(|p| p.from == "subscription") {
            self.reported_cost_usd = self.review_priced().reported_cost_usd;
        }
        let all = self.review_priced();
        let chat = self.prices.as_ref().filter(|p| p.from != "subscription").map(|p| p.cost(all.prompt_tokens, all.completion_tokens));
        self.cost_usd = chat.map(|c| c + self.classifier_cost_usd.unwrap_or(0.0) + other.unwrap_or(0.0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_reply_is_counted_and_the_cost_follows_the_prices() {
        let mut usage = Usage::new("m");
        usage.tool("review-changes").add_reply(Some(TokenUsage { prompt_tokens: 1_000_000, completion_tokens: 500_000 }));
        usage.tool("review-changes").add_reply(None);
        usage.tool("check-finding").add_reply(Some(TokenUsage { prompt_tokens: 1_000_000, completion_tokens: 0 }));
        usage.tool("check-finding").failed_calls += 1;
        let all = usage.total();
        assert_eq!((all.calls, all.failed_calls, all.calls_without_usage), (3, 1, 1));
        usage.price(Prices { input_per_m: 0.3, output_per_m: 1.2, from: "settings".into() });
        assert!((usage.cost_usd.unwrap() - 1.2).abs() < 1e-9);
    }

    #[test]
    fn a_call_given_up_is_never_counted_as_known() {
        let mut u = Usage::new("m");
        u.tool("review-changes").add_reply(Some(TokenUsage { prompt_tokens: 1_000_000, completion_tokens: 0 }));
        u.tool("summarize-changes").given_up += 1;
        u.price(Prices { input_per_m: 0.3, output_per_m: 1.2, from: "settings".into() });
        assert_eq!((u.billed_for("summarize-changes"), u.given_up_billed(), u.cost_usd), (None, 1, Some(0.3)));
        assert_eq!(u.given_up_note().unwrap(), "1 call was given up before an answer: what it used is not known. It may have been billed: a cost shown is the least it was.");
        // On a login nothing is billed: that much is known.
        u.price_tool("summarize-changes", Prices { input_per_m: 0.0, output_per_m: 0.0, from: "subscription".into() });
        assert_eq!((u.billed_for("summarize-changes"), u.given_up_billed()), (Some(0.0), 0));
        assert_eq!(u.given_up_note().unwrap(), "1 call was given up before an answer: what it used is not known.");
        assert_eq!(Usage::new("m").given_up_note(), None);
        // More than one, of any tool.
        u.tool("review-changes").given_up += 2;
        assert_eq!(u.given_up_note().unwrap(), "3 calls were given up before an answer: what they used is not known. Some may have been billed: a cost shown is the least it was.");
        let mut u = Usage::new("m");
        u.tool("review-changes").given_up += 2;
        assert_eq!(u.given_up_note().unwrap(), "2 calls were given up before an answer: what they used is not known. They may have been billed: a cost shown is the least it was.");
    }

    #[test]
    fn a_tool_priced_apart_is_billed_at_its_own_prices_whatever_the_order() {
        let build = |order: u8| {
            let mut u = Usage { provider: "claude-cli".into(), ..Usage::new("opus") };
            u.tool("review-changes").add_reply(Some(TokenUsage { prompt_tokens: 1000, completion_tokens: 100 }));
            u.tool("review-changes").add_reported_cost(Some(0.5));
            u.tool("check-finding").add_reply(Some(TokenUsage { prompt_tokens: 2_000_000, completion_tokens: 0 }));
            u.tool("check-finding").add_reported_cost(Some(9.0));
            let api = Prices { input_per_m: 0.5, output_per_m: 1.0, from: "provider".into() };
            if order == 0 {
                u.price_tool("check-finding", api);
                u.on_login();
            } else {
                u.on_login();
                u.price_tool("check-finding", api);
            }
            u
        };
        for u in [build(0), build(1)] {
            // The login is not billed; the check on the API is; the tool's own
            // figure is only for the calls it made.
            assert_eq!((u.cost_usd, u.other_billed_usd, u.reported_cost_usd), (None, Some(1.0), Some(0.5)));
        }
        // On the API, both are billed, each at its own prices.
        let mut u = Usage::new("m");
        u.tool("review-changes").add_reply(Some(TokenUsage { prompt_tokens: 1_000_000, completion_tokens: 0 }));
        u.tool("check-finding").add_reply(Some(TokenUsage { prompt_tokens: 1_000_000, completion_tokens: 0 }));
        u.price_tool("check-finding", Prices { input_per_m: 2.0, output_per_m: 0.0, from: "provider".into() });
        u.price(Prices { input_per_m: 0.3, output_per_m: 1.2, from: "settings".into() });
        assert!((u.cost_usd.unwrap() - 2.3).abs() < 1e-12 && (u.other_billed_usd.unwrap() - 2.0).abs() < 1e-12);
        // A check on a login under an API review: not billed.
        u.price_tool("check-finding", Prices { input_per_m: 0.0, output_per_m: 0.0, from: "subscription".into() });
        assert!((u.cost_usd.unwrap() - 0.3).abs() < 1e-12 && u.other_billed_usd.is_none());
    }

    #[test]
    fn a_login_has_no_cost_and_the_tools_own_figure_is_kept_apart() {
        let mut usage = Usage::new("");
        usage.provider = "claude-cli".into();
        let calls = usage.tool("review-changes");
        calls.add_reply(Some(TokenUsage { prompt_tokens: 100, completion_tokens: 10 }));
        calls.add_reported_cost(Some(0.25));
        calls.add_reply(None);
        calls.add_reported_cost(None);
        usage.tool("check-finding").add_reported_cost(Some(0.5));
        usage.on_login();
        assert_eq!(usage.cost_usd, None);
        assert_eq!(usage.reported_cost_usd, Some(0.75));
        assert_eq!(usage.prices.as_ref().unwrap().from, "subscription");
        assert_eq!(usage.total().prompt_tokens, 100);
        let back: Usage = serde_json::from_str(&serde_json::to_string(&usage).unwrap()).unwrap();
        assert_eq!(back, usage);
    }

    #[test]
    fn usage_stored_before_providers_still_loads_as_the_api() {
        let old = r#"{"version":1,"chat_model":"m","by_tool":{"review-changes":{"calls":1,"failed_calls":0,"calls_without_usage":0,"prompt_tokens":5,"completion_tokens":7}},"stages":{},"run_secs":1.0,"prices":{"input_per_m":0.3,"output_per_m":1.2,"from":"settings"},"cost_usd":0.001}"#;
        let u: Usage = serde_json::from_str(old).unwrap();
        assert_eq!((u.provider.as_str(), u.reported_cost_usd, u.cost_usd), ("api", None, Some(0.001)));
        assert_eq!(u.by_tool["review-changes"].reported_cost_usd, None);
        // The default agrees with what serde reads for a missing provider.
        assert_eq!(Usage::default().provider, "api");
        // The API's usage now always carries `provider`; the login-only
        // key `reported_cost_usd` is left out of it, here and per tool.
        let mut api = Usage::new("m");
        api.tool("review-changes").add_reply(None);
        let api = serde_json::to_value(api).unwrap();
        assert_eq!(api["provider"], "api");
        assert!(api.get("reported_cost_usd").is_none());
        assert!(api["by_tool"]["review-changes"].get("reported_cost_usd").is_none());
    }

    #[test]
    fn retries_and_unanswered_replies_are_counted_and_old_usage_still_loads() {
        // Stored before the counts existed: they read as 0.
        let old = r#"{"calls":2,"failed_calls":1,"calls_without_usage":0,"prompt_tokens":5,"completion_tokens":7}"#;
        let c: ChatUsage = serde_json::from_str(old).unwrap();
        assert_eq!((c.retries, c.out_of_tokens, c.unusable_replies), (0, 0, 0));
        let d: ClassifierUsage = serde_json::from_str(r#"{"calls":1,"failed_calls":0,"prompt_tokens":5}"#).unwrap();
        assert_eq!(d.retries, 0);
        // At 0 they are left out, so usage written today reads as before.
        let v = serde_json::to_value(&c).unwrap();
        assert!(v.get("retries").is_none() && v.get("out_of_tokens").is_none() && v.get("unusable_replies").is_none(), "{v}");
        let mut a = ChatUsage { retries: 2, out_of_tokens: 1, unusable_replies: 1, ..ChatUsage::default() };
        a.add(&ChatUsage { retries: 1, out_of_tokens: 0, unusable_replies: 2, ..ChatUsage::default() });
        assert_eq!((a.retries, a.out_of_tokens, a.unusable_replies), (3, 1, 3));
        let back: ChatUsage = serde_json::from_str(&serde_json::to_string(&a).unwrap()).unwrap();
        assert_eq!(back, a);
        let mut b = ClassifierUsage { retries: 1, ..ClassifierUsage::default() };
        b.add(&ClassifierUsage { retries: 2, ..ClassifierUsage::default() });
        assert_eq!(b.retries, 3);
    }

    fn with_decisions() -> Usage {
        let mut usage = Usage::new("m");
        usage.tool("review-changes").add_reply(Some(TokenUsage { prompt_tokens: 1_000_000, completion_tokens: 0 }));
        let d = usage.classifier_tool("check-finding");
        d.add_reply(Some(600), Some(1));
        d.add_reply(Some(400), Some(300));
        d.add_reply(None, None);
        d.failed_calls += 1;
        usage
    }

    fn settings_prices() -> Prices {
        Prices { input_per_m: 0.3, output_per_m: 1.2, from: "settings".into() }
    }

    #[test]
    fn decision_calls_are_counted_per_tool_and_priced_on_input_only() {
        let mut usage = with_decisions();
        let all = usage.classifier_total();
        assert_eq!((all.calls, all.failed_calls, all.calls_without_usage, all.prompt_tokens, all.completion_tokens), (3, 1, 1, 1000, 301));
        // The chat totals are the chat model's only.
        assert_eq!(usage.total().calls, 1);
        usage.price(settings_prices());
        usage.price_classifier(0.03);
        let decisions = 1000.0 * 0.03 / 1e6;
        assert!((usage.classifier_cost_usd.unwrap() - decisions).abs() < 1e-15);
        assert!((usage.cost_usd.unwrap() - (0.3 + decisions)).abs() < 1e-12);
        assert_eq!(usage.classifier_price_per_m, Some(0.03));
        let back: Usage = serde_json::from_str(&serde_json::to_string(&usage).unwrap()).unwrap();
        assert_eq!(back, usage);
        // A run that asked the decision model nothing has no trace of it.
        let mut chat_only = Usage::new("m");
        chat_only.price(settings_prices());
        chat_only.price_classifier(0.03);
        assert_eq!(chat_only.classifier_cost_usd, None);
        let v = serde_json::to_value(&chat_only).unwrap();
        assert!(v.get("classifier_by_tool").is_none() && v.get("classifier_cost_usd").is_none());
    }

    #[test]
    fn pricing_gives_the_same_costs_in_any_order_and_when_repeated() {
        let decisions = 1000.0 * 0.03 / 1e6;
        let costs = |u: &Usage| (u.cost_usd, u.classifier_cost_usd);
        let mut a = with_decisions();
        a.price(settings_prices());
        a.price_classifier(0.03);
        let mut b = with_decisions();
        b.price_classifier(0.03);
        b.price(settings_prices());
        assert_eq!(costs(&a), costs(&b));
        assert!((a.cost_usd.unwrap() - (0.3 + decisions)).abs() < 1e-12);
        // A later chat price keeps the decision cost; a repeat adds nothing.
        a.price(settings_prices());
        a.price_classifier(0.03);
        a.price_classifier(0.03);
        assert_eq!(costs(&a), costs(&b));
        // On a login, in either order and repeated: no cost for the chat
        // calls, the decision calls' cost kept.
        let mut c = with_decisions();
        c.on_login();
        c.price_classifier(0.03);
        let mut d = with_decisions();
        d.price_classifier(0.03);
        d.on_login();
        d.on_login();
        d.price_classifier(0.03);
        for u in [&c, &d] {
            assert_eq!(u.cost_usd, None);
            assert!((u.classifier_cost_usd.unwrap() - decisions).abs() < 1e-15);
        }
    }

    #[test]
    fn usage_stored_before_the_decision_model_still_loads() {
        let old = r#"{"version":1,"provider":"api","chat_model":"m","by_tool":{},"stages":{},"run_secs":1.0,"prices":{"input_per_m":0.3,"output_per_m":1.2,"from":"settings"},"cost_usd":0.001}"#;
        let u: Usage = serde_json::from_str(old).unwrap();
        assert!(u.classifier_by_tool.is_empty() && u.classifier_model.is_empty() && u.classifier_cost_usd.is_none() && u.classifier_price_per_m.is_none());
        // A classifier entry without the later counts loads too.
        let c: ClassifierUsage = serde_json::from_str(r#"{"calls":2,"failed_calls":0,"prompt_tokens":900}"#).unwrap();
        assert_eq!((c.calls, c.completion_tokens, c.calls_without_usage), (2, 0, 0));
    }

    #[test]
    fn the_lines_source_is_stored_by_name_and_an_unknown_one_still_loads() {
        for s in [LinesSource::Flag, LinesSource::Env, LinesSource::Profile, LinesSource::File] {
            assert_eq!(serde_json::to_string(&s).unwrap(), format!("\"{}\"", s.name()));
        }
        let l: LinesUsed = serde_json::from_str(r#"{"confirm_at":0.9,"reject_at":0.2,"source":"profile"}"#).unwrap();
        assert_eq!(l.source, LinesSource::Profile);
        let l: LinesUsed = serde_json::from_str(r#"{"confirm_at":0.9,"reject_at":0.2,"source":"from-a-later-build"}"#).unwrap();
        assert_eq!(l.source, LinesSource::Unknown);
    }
}
