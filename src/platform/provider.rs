//! The model traits and the cloud model behind them. Every AI call in the
//! crate goes through `ChatModel`; nothing outside this file names a
//! provider or a model, so a local model is a new implementation here and
//! another OpenAI-compatible server is a `--llm-url` and `--model` change.

use super::usage::{ChatUsage, TokenUsage};
use anyhow::{anyhow, bail, Context, Result};
use serde_json::json;
use std::time::Duration;

/// One chat reply, usable or not.
#[derive(Debug, Clone, PartialEq)]
pub struct ChatReply {
    /// The reply's text; `None` when the reply had none.
    pub content: Option<String>,
    /// The tokens the provider reported for the call, when it did.
    pub usage: Option<TokenUsage>,
}

pub trait ChatModel: Sync {
    /// Asks for a reply, which the prompt asks to be a JSON object. An error
    /// means no reply came back; a reply without text is `Ok` with
    /// `content: None`, as it may still have been billed.
    fn complete_json(&self, system: &str, user: &str) -> Result<ChatReply>;
    /// The provider's published price in US dollars per million input and
    /// output tokens, where it can be looked up.
    fn token_prices(&self) -> Option<(f64, f64)> {
        None
    }
}

/// How many times a request is asked before giving up.
pub const ATTEMPTS: u32 = 3;

/// Asks `llm` and parses the reply with `parse`. Models now and then send
/// an empty or malformed reply, so a failed call or parse is asked again,
/// up to three attempts in all. Every call is counted in `usage`, the ones
/// whose reply was not used included.
pub fn complete_parsed<T>(
    llm: &dyn ChatModel,
    system: &str,
    user: &str,
    what: &str,
    parse: impl Fn(&str) -> Result<T>,
    usage: &mut ChatUsage,
) -> Result<T> {
    let mut attempt = 1;
    loop {
        let answer = match llm.complete_json(system, user) {
            Ok(reply) => {
                usage.add_reply(reply.usage);
                match reply.content {
                    Some(text) => parse(&text),
                    None => Err(anyhow!("the model sent a reply with no text")),
                }
            }
            Err(e) => {
                usage.failed_calls += 1;
                Err(e)
            }
        };
        match answer {
            Ok(v) => return Ok(v),
            Err(e) if attempt < ATTEMPTS => {
                eprintln!("  {what} request failed (attempt {attempt}), retrying: {e:#}");
                attempt += 1;
            }
            Err(e) => return Err(e),
        }
    }
}

fn http() -> Result<reqwest::blocking::Client> {
    Ok(reqwest::blocking::Client::builder().timeout(Duration::from_secs(600)).build()?)
}

/// Any server that speaks the OpenAI chat-completions API.
pub struct OpenAiCompatChat {
    pub base_url: String,
    pub api_key: String,
    pub model: String,
}

impl ChatModel for OpenAiCompatChat {
    fn complete_json(&self, system: &str, user: &str) -> Result<ChatReply> {
        let url = format!("{}/chat/completions", self.base_url.trim_end_matches('/'));
        let body = json!({
            "model": self.model,
            "messages": [
                {"role": "system", "content": system},
                {"role": "user", "content": user},
            ],
            "response_format": {"type": "json_object"},
            "temperature": 0.2,
            "max_tokens": 8000,
        });
        let resp = http()?.post(&url).bearer_auth(&self.api_key).json(&body).send().with_context(|| format!("calling {url}"))?;
        let status = resp.status();
        let text = resp.text()?;
        if !status.is_success() {
            bail!("chat request failed ({status}): {text}");
        }
        read_chat_reply(&text)
    }

    /// Some servers' model lists carry prices in 1/10000 of a dollar per
    /// million tokens. Others leave the fields out, and this is `None`.
    fn token_prices(&self) -> Option<(f64, f64)> {
        let url = format!("{}/models", self.base_url.trim_end_matches('/'));
        let list: serde_json::Value = http().ok()?.get(url).bearer_auth(&self.api_key).send().ok()?.json().ok()?;
        let model = list["data"].as_array()?.iter().find(|m| m["id"] == self.model.as_str())?;
        let price = |key: &str| Some(model[key].as_f64()? / 10_000.0);
        Some((price("input_token_price_per_m")?, price("output_token_price_per_m")?))
    }
}

/// The text and the reported usage of an OpenAI-style chat completion.
fn read_chat_reply(text: &str) -> Result<ChatReply> {
    let v: serde_json::Value = serde_json::from_str(text).with_context(|| format!("unreadable chat reply: {text}"))?;
    let u = &v["usage"];
    let usage = u["prompt_tokens"]
        .as_u64()
        .map(|p| TokenUsage { prompt_tokens: p, completion_tokens: u["completion_tokens"].as_u64().unwrap_or(0) });
    let content = v["choices"][0]["message"]["content"].as_str().filter(|s| !s.trim().is_empty()).map(str::to_owned);
    Ok(ChatReply { content, usage })
}

/// The JSON object in a reply: models sometimes wrap it in a code fence or
/// a sentence, so the text from the first `{` to the last `}` is read.
pub fn json_object(text: &str) -> Result<serde_json::Value> {
    let (start, end) = (text.find('{'), text.rfind('}'));
    let (Some(start), Some(end)) = (start, end) else { bail!("the reply holds no JSON object") };
    if end < start {
        bail!("the reply holds no JSON object");
    }
    serde_json::from_str(&text[start..=end]).context("the reply's JSON could not be read")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct Canned(Mutex<Vec<Result<ChatReply>>>);
    impl ChatModel for Canned {
        fn complete_json(&self, _: &str, _: &str) -> Result<ChatReply> {
            self.0.lock().unwrap().remove(0)
        }
    }

    #[test]
    fn every_attempt_is_counted_retries_and_failures_included() {
        let reply = |t: Option<&str>| Ok(ChatReply { content: t.map(str::to_owned), usage: Some(TokenUsage { prompt_tokens: 10, completion_tokens: 2 }) });
        let llm = Canned(Mutex::new(vec![Err(anyhow!("down")), reply(None), reply(Some("{\"a\": 1}"))]));
        let mut usage = ChatUsage::default();
        let v = complete_parsed(&llm, "s", "u", "test", json_object, &mut usage).unwrap();
        assert_eq!(v["a"], 1);
        assert_eq!((usage.calls, usage.failed_calls, usage.prompt_tokens), (2, 1, 20));
    }

    #[test]
    fn a_reply_carries_its_usage_and_a_fenced_object_is_read() {
        let r = read_chat_reply(r#"{"choices":[{"message":{"content":"```json\n{\"x\":2}\n```"}}],"usage":{"prompt_tokens":5,"completion_tokens":7}}"#).unwrap();
        assert_eq!(r.usage, Some(TokenUsage { prompt_tokens: 5, completion_tokens: 7 }));
        assert_eq!(json_object(&r.content.unwrap()).unwrap()["x"], 2);
        assert!(read_chat_reply(r#"{"choices":[{"message":{"content":""}}]}"#).unwrap().content.is_none());
        assert!(json_object("no object here").is_err());
    }
}
