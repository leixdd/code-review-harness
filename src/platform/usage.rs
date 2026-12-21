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

    /// Sets the prices and works the cost out from the usage so far.
    pub fn price(&mut self, prices: Prices) {
        let all = self.total();
        self.cost_usd = Some(prices.cost(all.prompt_tokens, all.completion_tokens));
        self.prices = Some(prices);
    }

    /// A run on a subscription's login: no per-call price and no cost; the
    /// figures the tool reported are summed apart.
    pub fn on_login(&mut self) {
        self.prices = Some(Prices { input_per_m: 0.0, output_per_m: 0.0, from: "subscription".into() });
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
        usage.price(Prices { input_per_m: 0.3, output_per_m: 1.2, from: "settings".into() });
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
}
