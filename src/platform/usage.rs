//! Counting what each paid call used, as the provider reported it, and
//! working out the cost from the prices applied. The raw usage and the
//! prices are both kept, so a cost can be worked out again later.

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
}

impl ChatUsage {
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
    }
}

/// US dollars per million tokens, and where the figures came from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Prices {
    pub input_per_m: f64,
    pub output_per_m: f64,
    /// `provider` (its model list) or `settings` (the flags).
    pub from: String,
}

impl Prices {
    pub fn cost(&self, prompt_tokens: u64, completion_tokens: u64) -> f64 {
        (prompt_tokens as f64 * self.input_per_m + completion_tokens as f64 * self.output_per_m) / 1_000_000.0
    }
}

/// What a run used: the chat calls per tool (by the tool's folder name),
/// the wall-clock seconds per stage, and the cost at the prices applied.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    pub version: u32,
    pub chat_model: String,
    pub by_tool: BTreeMap<String, ChatUsage>,
    pub stages: BTreeMap<String, f64>,
    pub run_secs: f64,
    pub prices: Option<Prices>,
    pub cost_usd: Option<f64>,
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
}
