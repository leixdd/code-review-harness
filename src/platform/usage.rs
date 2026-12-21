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
    /// The decision model's price per million input tokens (its output is
    /// not billed), when the run used it. Absent in usage from before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub classifier_input_per_m: Option<f64>,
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
    /// What the decision model's calls cost (input tokens at its price).
    /// On the API it is also part of `cost_usd`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub classifier_cost_usd: Option<f64>,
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
            classifier_cost_usd: None,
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

    /// Prices the decision model's calls at `per_m` dollars per million
    /// input tokens, after `price` or `on_login`. On the API the result is
    /// added to `cost_usd`; on a login it is kept apart in
    /// `classifier_cost_usd` (the login itself has no per-call price). A
    /// run that made no decision call is left as it is.
    pub fn price_classifier(&mut self, per_m: f64) {
        if self.classifier_by_tool.is_empty() {
            return;
        }
        let cost = self.classifier_total().prompt_tokens as f64 * per_m / 1_000_000.0;
        if let Some(p) = self.prices.as_mut() {
            p.classifier_input_per_m = Some(per_m);
        }
        self.classifier_cost_usd = Some(cost);
        if let Some(c) = self.cost_usd.as_mut() {
            *c += cost;
        }
    }

    /// Sets the prices and works the cost out from the usage so far.
    pub fn price(&mut self, prices: Prices) {
        let all = self.total();
        self.cost_usd = Some(prices.cost(all.prompt_tokens, all.completion_tokens));
        self.prices = Some(prices);
    }

    /// A run on a subscription's login: no per-call price and no cost; the
    /// figures the tool reported are summed apart.
    pub fn on_login(&mut self) {
        self.prices = Some(Prices { input_per_m: 0.0, output_per_m: 0.0, from: "subscription".into(), classifier_input_per_m: None });
        self.cost_usd = None;
        self.reported_cost_usd = self.total().reported_cost_usd;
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
        usage.price(Prices { input_per_m: 0.3, output_per_m: 1.2, from: "settings".into(), classifier_input_per_m: None });
        assert!((usage.cost_usd.unwrap() - 1.2).abs() < 1e-9);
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
    fn decision_calls_are_counted_per_tool_and_priced_on_input_only() {
        let mut usage = Usage::new("m");
        usage.tool("review-changes").add_reply(Some(TokenUsage { prompt_tokens: 1_000_000, completion_tokens: 0 }));
        let d = usage.classifier_tool("check-finding");
        d.add_reply(Some(600), Some(1));
        d.add_reply(Some(400), Some(300));
        d.add_reply(None, None);
        d.failed_calls += 1;
        let all = usage.classifier_total();
        assert_eq!((all.calls, all.failed_calls, all.calls_without_usage, all.prompt_tokens, all.completion_tokens), (3, 1, 1, 1000, 301));
        // The chat totals are the chat model's only.
        assert_eq!(usage.total().calls, 1);
        usage.price(Prices { input_per_m: 0.3, output_per_m: 1.2, from: "settings".into(), classifier_input_per_m: None });
        usage.price_classifier(0.03);
        let decisions = 1000.0 * 0.03 / 1e6;
        assert!((usage.classifier_cost_usd.unwrap() - decisions).abs() < 1e-15);
        assert!((usage.cost_usd.unwrap() - (0.3 + decisions)).abs() < 1e-12);
        assert_eq!(usage.prices.as_ref().unwrap().classifier_input_per_m, Some(0.03));
        let back: Usage = serde_json::from_str(&serde_json::to_string(&usage).unwrap()).unwrap();
        assert_eq!(back, usage);
        // On a login the decision model is kept apart from the (absent) cost.
        let mut login = Usage::new("");
        login.classifier_tool("check-finding").add_reply(Some(1000), None);
        login.on_login();
        login.price_classifier(0.03);
        assert_eq!(login.cost_usd, None);
        assert!(login.classifier_cost_usd.unwrap() > 0.0);
        // A run that asked the decision model nothing has no trace of it.
        let mut chat_only = Usage::new("m");
        chat_only.price(Prices { input_per_m: 0.3, output_per_m: 1.2, from: "settings".into(), classifier_input_per_m: None });
        chat_only.price_classifier(0.03);
        let v = serde_json::to_value(&chat_only).unwrap();
        assert!(v.get("classifier_by_tool").is_none() && v.get("classifier_cost_usd").is_none() && v["prices"].get("classifier_input_per_m").is_none());
    }

    #[test]
    fn usage_stored_before_the_decision_model_still_loads() {
        let old = r#"{"version":1,"provider":"api","chat_model":"m","by_tool":{},"stages":{},"run_secs":1.0,"prices":{"input_per_m":0.3,"output_per_m":1.2,"from":"settings"},"cost_usd":0.001}"#;
        let u: Usage = serde_json::from_str(old).unwrap();
        assert!(u.classifier_by_tool.is_empty() && u.classifier_model.is_empty() && u.classifier_cost_usd.is_none());
        assert_eq!(u.prices.unwrap().classifier_input_per_m, None);
        // A classifier entry without the later counts loads too.
        let c: ClassifierUsage = serde_json::from_str(r#"{"calls":2,"failed_calls":0,"prompt_tokens":900}"#).unwrap();
        assert_eq!((c.calls, c.completion_tokens, c.calls_without_usage), (2, 0, 0));
    }
}
