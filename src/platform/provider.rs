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
    /// The most output tokens one reply may use, where the model has such a
    /// limit: a reply with no text that used them all ran out before
    /// answering, and asking the same again would only pay for it twice.
    fn output_limit(&self) -> Option<u64> {
        None
    }
}

/// The default limit on a reply's output tokens, thinking included. A
/// reasoning model thinks before it answers and the thinking counts: at
/// 8,000 (the first value) a review of a 24,000-character batch often used
/// every token thinking and sent no answer at all.
pub const DEFAULT_MAX_OUTPUT_TOKENS: u64 = 32_000;

/// The limit in use: `REVIEWER_MAX_OUTPUT_TOKENS`, else the default.
pub fn max_output_tokens() -> u64 {
    std::env::var("REVIEWER_MAX_OUTPUT_TOKENS").ok().and_then(|v| v.trim().parse().ok()).filter(|n| (256..=400_000).contains(n)).unwrap_or(DEFAULT_MAX_OUTPUT_TOKENS)
}

/// How hard a reasoning model is asked to think before it answers, sent as
/// the chat API's `reasoning_effort`. Measured on one real review batch
/// (2026-12-21, a 12,000-character batch of this repository's API
/// reference): with no setting the model used 20,880 thinking tokens and
/// 136 s for 2 findings; with `low`, 2,663 and 21 s for 1; with `minimal`,
/// 1,911 and 14 s for 2; with thinking switched off it found nothing. Left
/// unset, larger batches used all 32,000 output tokens thinking and never
/// answered.
pub const DEFAULT_REASONING_EFFORT: &str = "low";

/// The effort in use: `REVIEWER_REASONING_EFFORT` (`minimal`, `low`,
/// `medium`, `high`), else the default; `default` sends none, for a model
/// or server that does not take the setting.
pub fn reasoning_effort() -> Option<String> {
    effort_from(std::env::var("REVIEWER_REASONING_EFFORT").ok().as_deref())
}

fn effort_from(setting: Option<&str>) -> Option<String> {
    match setting.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("default") | Some("none") => None,
        Some(v @ ("minimal" | "low" | "medium" | "high")) => Some(v.to_string()),
        other => {
            if let Some(unknown) = other {
                eprintln!("REVIEWER_REASONING_EFFORT=\"{unknown}\" is not minimal, low, medium, high or default: using {DEFAULT_REASONING_EFFORT}.");
            }
            Some(DEFAULT_REASONING_EFFORT.to_string())
        }
    }
}

/// Whether a server's answer says it refused the request because of the
/// reasoning effort: a 400 or 422 whose error names that parameter.
fn refuses_effort(status: u16, body: &str) -> bool {
    (status == 400 || status == 422) && body.contains("reasoning_effort")
}

/// Whether a reply with no text ran out of output tokens: it used at least
/// the model's limit (a little under counts, as providers stop a few short).
fn ran_out(limit: Option<u64>, usage: Option<TokenUsage>) -> Option<u64> {
    let (limit, used) = (limit?, usage?.completion_tokens);
    (used + 16 >= limit).then_some(limit)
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
                // Out of output tokens (nothing said, or an answer cut off
                // part-way): the same request would end the same way, so it
                // is not asked again.
                let out = ran_out(llm.output_limit(), reply.usage);
                let parsed = match reply.content {
                    Some(text) => parse(&text),
                    None => Err(anyhow!("the model sent a reply with no text")),
                };
                match (parsed, out) {
                    (Ok(v), _) => Ok(v),
                    (Err(_), Some(limit)) => bail!(
                        "the model used all {limit} output tokens before finishing its answer (raise REVIEWER_MAX_OUTPUT_TOKENS or lower REVIEWER_BATCH_CHARS)"
                    ),
                    (Err(e), None) => Err(e),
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
        let mut body = json!({
            "model": self.model,
            "messages": [
                {"role": "system", "content": system},
                {"role": "user", "content": user},
            ],
            "response_format": {"type": "json_object"},
            "temperature": 0.2,
            "max_tokens": max_output_tokens(),
        });
        let effort = reasoning_effort();
        if let Some(effort) = &effort {
            body["reasoning_effort"] = json!(effort);
        }
        let send = |body: &serde_json::Value| -> Result<(reqwest::StatusCode, String)> {
            let resp = http()?.post(&url).bearer_auth(&self.api_key).json(body).send().with_context(|| format!("calling {url}"))?;
            Ok((resp.status(), resp.text()?))
        };
        let (mut status, mut text) = send(&body)?;
        // A model or server that does not take a reasoning effort refuses
        // the request outright (nothing ran, nothing was billed): it is
        // sent once more without the setting, so such a model works with
        // no configuration.
        if effort.is_some() && refuses_effort(status.as_u16(), &text) {
            eprintln!("  the model does not take a reasoning effort: asking without it (set REVIEWER_REASONING_EFFORT=default to skip this)");
            body.as_object_mut().expect("the body is an object").remove("reasoning_effort");
            (status, text) = send(&body)?;
        }
        if !status.is_success() {
            // Some models allow fewer output tokens than the limit asked for.
            if status.as_u16() == 400 && text.contains("max_tokens") {
                bail!("chat request failed ({status}): this model does not allow {} output tokens; set REVIEWER_MAX_OUTPUT_TOKENS to what it allows. It said: {text}", max_output_tokens());
            }
            bail!("chat request failed ({status}): {text}");
        }
        read_chat_reply(&text)
    }

    /// Some servers' model lists carry prices in 1/10000 of a dollar per
    /// million tokens. Others leave the fields out, and this is `None`.
    fn output_limit(&self) -> Option<u64> {
        Some(max_output_tokens())
    }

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

    /// A model that stops at its output limit with nothing said.
    struct Exhausted(Mutex<u32>);
    impl ChatModel for Exhausted {
        fn complete_json(&self, _: &str, _: &str) -> Result<ChatReply> {
            *self.0.lock().unwrap() += 1;
            Ok(ChatReply { content: None, usage: Some(TokenUsage { prompt_tokens: 100, completion_tokens: 4_000 }) })
        }
        fn output_limit(&self) -> Option<u64> {
            Some(4_000)
        }
    }

    #[test]
    fn a_reply_that_ran_out_of_output_tokens_is_not_asked_again() {
        let llm = Exhausted(Mutex::new(0));
        let mut usage = ChatUsage::default();
        let e = complete_parsed(&llm, "s", "u", "test", json_object, &mut usage).unwrap_err();
        assert!(e.to_string().contains("used all 4000 output tokens"), "{e}");
        // One call, counted, no retry.
        assert_eq!((*llm.0.lock().unwrap(), usage.calls, usage.completion_tokens), (1, 1, 4_000));
        // An answer cut off part-way by the limit is not asked again either.
        struct CutOff(Mutex<u32>);
        impl ChatModel for CutOff {
            fn complete_json(&self, _: &str, _: &str) -> Result<ChatReply> {
                *self.0.lock().unwrap() += 1;
                Ok(ChatReply { content: Some("{\"findings\": [{\"file\": \"a".into()), usage: Some(TokenUsage { prompt_tokens: 100, completion_tokens: 4_000 }) })
            }
            fn output_limit(&self) -> Option<u64> {
                Some(4_000)
            }
        }
        let cut = CutOff(Mutex::new(0));
        assert!(complete_parsed(&cut, "s", "u", "test", json_object, &mut ChatUsage::default()).unwrap_err().to_string().contains("before finishing"));
        assert_eq!(*cut.0.lock().unwrap(), 1);
        assert_eq!(ran_out(Some(8_000), Some(TokenUsage { prompt_tokens: 1, completion_tokens: 7_990 })), Some(8_000));
        assert_eq!(ran_out(Some(8_000), Some(TokenUsage { prompt_tokens: 1, completion_tokens: 900 })), None);
        assert_eq!(ran_out(None, Some(TokenUsage { prompt_tokens: 1, completion_tokens: 9_000 })), None);
    }

    #[test]
    fn the_reasoning_effort_is_low_unless_set_and_can_be_left_out() {
        assert_eq!(effort_from(None).as_deref(), Some("low"));
        assert_eq!(effort_from(Some(" Medium ")).as_deref(), Some("medium"));
        assert_eq!(effort_from(Some("minimal")).as_deref(), Some("minimal"));
        assert_eq!(effort_from(Some("default")), None);
        assert_eq!(effort_from(Some("none")), None);
        // Anything else is not passed on to the provider.
        assert_eq!(effort_from(Some("extreme")).as_deref(), Some("low"));
        // Only a refusal that names the setting is retried without it.
        assert!(refuses_effort(400, r#"{"error": "unknown parameter: reasoning_effort"}"#));
        assert!(refuses_effort(422, "reasoning_effort is not supported"));
        assert!(!refuses_effort(400, "max_tokens is too large"));
        assert!(!refuses_effort(500, "reasoning_effort"));
        assert!(!refuses_effort(200, "reasoning_effort"));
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
