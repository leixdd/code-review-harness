//! The model traits and the models behind them. Every AI call in the
//! crate goes through `ChatModel`; nothing outside this file names a
//! provider or a model, so a local model is a new implementation here and
//! another OpenAI-compatible server is a `--llm-url` and `--model` change.
//!
//! Two kinds of model: `OpenAiCompatChat`, an OpenAI-compatible API paid
//! per call, and `CliChat`, a command-line coding agent (Claude Code or
//! OpenCode) run in headless mode on the machine's own login.

use super::log::{self, instead, ours, told, Named, Reason, Told, ToldWith};
use super::limits::{self, LimitReached, LimitsKnown, LimitsSink};
use super::usage::{ChatUsage, TokenUsage};
use anyhow::{anyhow, bail, Context, Result};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// One chat reply, usable or not.
#[derive(Debug, Clone, PartialEq)]
pub struct ChatReply {
    /// The reply's text; `None` when the reply had none.
    pub content: Option<String>,
    /// The tokens the provider reported for the call, when it did.
    pub usage: Option<TokenUsage>,
    /// A dollar figure the provider itself reported for the call, when it
    /// did (a command-line agent's own figure). Kept apart from the cost
    /// worked out from prices: on a subscription it is not a charge.
    pub cost_usd: Option<f64>,
}

pub trait ChatModel: Sync {
    /// Asks for a reply, which the prompt asks to be a JSON object. An error
    /// means no reply came back; a reply without text is `Ok` with
    /// `content: None`, as it may still have been billed.
    fn complete_json(&self, system: &str, user: &str) -> Result<ChatReply>;

    /// `complete_json`, given up as soon as `stop` is set: a `GivenUp` error
    /// then, and nothing of the call left behind (the connection closed, the
    /// agent and what it started stopped). A model that does not say how
    /// answers when it is done.
    fn complete_json_unless(&self, system: &str, user: &str, stop: &Stop) -> Result<ChatReply> {
        let _ = stop;
        self.complete_json(system, user)
    }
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
    /// The login its calls run on and the model asked for there, when they
    /// share a subscription's limit with other calls; `None`: they do not.
    fn login(&self) -> Option<(CliFlavour, &str)> {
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
                log::warn("model.effort_unknown", "REVIEWER_REASONING_EFFORT is not minimal, low, medium, high or default: the default is used").say(|| format!("REVIEWER_REASONING_EFFORT=\"{unknown}\" is not minimal, low, medium, high or default: using {DEFAULT_REASONING_EFFORT}."));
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
    complete_parsed_within(ATTEMPTS, None, llm, system, user, what, parse, usage)
}

/// `complete_parsed` with at most `attempts` attempts in all, the call
/// given up (and counted so) once `stop` is set. No attempt starts after
/// that: one that was over by then keeps its own error.
#[allow(clippy::too_many_arguments)]
pub fn complete_parsed_within<T>(
    attempts: u32,
    stop: Option<&Stop>,
    llm: &dyn ChatModel,
    system: &str,
    user: &str,
    what: &str,
    parse: impl Fn(&str) -> Result<T>,
    usage: &mut ChatUsage,
) -> Result<T> {
    let mut attempt = 1;
    let stopped = || stop.is_some_and(Stop::is_set);
    loop {
        if stopped() {
            return Err(GivenUp { started: false }.into());
        }
        let reply = match stop {
            Some(stop) => llm.complete_json_unless(system, user, stop),
            None => llm.complete_json(system, user),
        };
        let answer = match reply {
            Ok(reply) => {
                usage.add_reply(reply.usage);
                usage.add_reported_cost(reply.cost_usd);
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
                    (Err(_), Some(limit)) => {
                        usage.out_of_tokens += 1;
                        return Err(ours("the model used all {} output tokens before finishing its answer (raise REVIEWER_MAX_OUTPUT_TOKENS or lower REVIEWER_BATCH_CHARS)", &[&limit]));
                    }
                    (Err(e), None) => {
                        usage.unusable_replies += 1;
                        Err(e)
                    }
                }
            }
            Err(e) => {
                // Only a call that ended because of `stop`: one that failed
                // for a reason of its own at that moment failed.
                if let Some(given_up) = e.downcast_ref::<GivenUp>() {
                    usage.given_up += u64::from(given_up.started);
                    return Err(e);
                }
                // The next one would be refused just the same.
                if limit_reached(&e).is_some() {
                    usage.failed_calls += u64::from(limit_refused(&e));
                    return Err(e);
                }
                usage.failed_calls += 1;
                Err(e)
            }
        };
        match answer {
            Ok(v) => return Ok(v),
            Err(e) if attempt < attempts && !stopped() => {
                log::warn("model.request_failed", "a model request failed and is asked again").one_of("job", what, &["review", "check", "summary", "reply"]).attempt(attempt).reason(&e).say(|| format!("  {what} request failed (attempt {attempt}), retrying: {e:#}"));
                usage.retries += 1;
                attempt += 1;
            }
            Err(e) => return Err(e),
        }
    }
}

/// The longest a chat call may take.
const CHAT_TIMEOUT: Duration = Duration::from_secs(600);
/// The longest a server's list of models, read for its prices, may take:
/// without it the prices set are used.
const PRICES_TIMEOUT: Duration = Duration::from_secs(20);

/// Says to a call that nobody waits for its answer any more. Copies share
/// the one flag; it is never unset.
#[derive(Debug, Clone, Default)]
pub struct Stop(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl Stop {
    pub fn set(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_set(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// The error of a call that ended because its `Stop` was set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GivenUp {
    /// It was running: what it used, and may be charged for, is not known.
    /// False when nothing had been sent or started.
    pub started: bool,
}

impl std::fmt::Display for GivenUp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.started { "given up before it answered" } else { "given up before it was asked" })
    }
}

impl std::error::Error for GivenUp {}

/// What a call that gave no reply used, as far as that is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spent {
    /// It was never sent, or was refused before anything ran.
    Nothing,
    /// The answer that said it failed also said this.
    Tokens(TokenUsage),
    /// It was sent, and may be charged for: only an estimate is left.
    Unknown,
}

/// A failed call's message, with what it used when that is known.
fn failed(spent: Spent, why: Told) -> anyhow::Error {
    ToldWith::new(why, spent).into()
}

/// What a call that ended with this error used.
pub fn spent(e: &anyhow::Error) -> Spent {
    if let Some(s) = e.downcast_ref::<ToldWith>().and_then(|f| f.fact::<Spent>()) {
        return *s;
    }
    if let Some(limit) = at_limit(e) {
        return limit.spent.unwrap_or(Spent::Nothing);
    }
    if let Some(g) = e.downcast_ref::<GivenUp>() {
        return if g.started { Spent::Unknown } else { Spent::Nothing };
    }
    // No connection was made, so nothing was sent.
    if e.downcast_ref::<reqwest::Error>().is_some_and(|e| e.is_connect() || e.is_builder()) {
        return Spent::Nothing;
    }
    Spent::Unknown
}

/// A call that got no answer because the subscription's limit is reached:
/// the agent refused it in so many fields, or it was not made because one
/// just before it was. It is never asked again.
struct AtLimit {
    limit: LimitReached,
    /// What the refused call used; `None`: it was never started.
    spent: Option<Spent>,
}

fn at_limit(e: &anyhow::Error) -> Option<&AtLimit> {
    e.downcast_ref::<ToldWith>()?.fact()
}

/// The subscription's limit, when that is why a call got no answer. Known
/// from the fields of the agent's output, never from words in it.
pub fn limit_reached(e: &anyhow::Error) -> Option<&LimitReached> {
    at_limit(e).map(|a| &a.limit)
}

/// Whether the agent itself refused the call for that, rather than the call
/// not having been made.
pub fn limit_refused(e: &anyhow::Error) -> bool {
    at_limit(e).is_some_and(|a| a.spent.is_some())
}

/// The error of a call not made because `limit` is reached.
pub fn not_started(limit: &LimitReached) -> anyhow::Error {
    ToldWith::new(Told::ours("no call was made: {} is reached", &[&Named(limits::the_limit(limit.window.as_deref()))]), AtLimit { limit: limit.clone(), spent: None }).into()
}

/// An API refuses a request outright with a 4xx status: nothing ran. Not
/// 408, a request it gave up on; nor a server's own failure, which may
/// come after the model has answered.
fn spent_at(status: reqwest::StatusCode) -> Spent {
    if status.is_client_error() && status != reqwest::StatusCode::REQUEST_TIMEOUT {
        Spent::Nothing
    } else {
        Spent::Unknown
    }
}

/// How often a call looks whether it is to be given up.
const STOP_EVERY: Duration = Duration::from_millis(20);

/// Posts `body` and reads the answer, unless `stop` is set first: then the
/// connection is closed at once. The blocking client cannot do that, so
/// this one runs on a small runtime of its own (never call it from async
/// code).
fn post_unless(url: &str, key: &str, body: &serde_json::Value, stop: &Stop) -> Result<(reqwest::StatusCode, String)> {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().context("starting the call")?;
    let answer = runtime.block_on(async {
        let call = async {
            let client = client_settings().build().context("the HTTP client could not be built")?;
            let resp = client.post(url).timeout(CHAT_TIMEOUT).bearer_auth(key).json(body).send().await.with_context(|| Told::ours("calling {}", &[&Named(&url)]))?;
            Ok((resp.status(), resp.text().await?))
        };
        let stopped = async {
            while !stop.is_set() {
                tokio::time::sleep(STOP_EVERY).await;
            }
        };
        tokio::select! {
            answer = call => answer,
            () = stopped => Err(GivenUp { started: true }.into()),
        }
    });
    // Not held for a name still being looked up.
    runtime.shutdown_background();
    answer
}

/// How every HTTP client here is set up, the blocking one and the one a call
/// that can be given up has to itself.
fn client_settings() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
}

/// One HTTP client for every call to an API, chat and decision alike, built
/// the first time it is needed (it keeps its connections for the next
/// call). Each request sets its own timeout.
fn http() -> Result<&'static reqwest::blocking::Client> {
    static CLIENT: std::sync::OnceLock<std::result::Result<reqwest::blocking::Client, String>> = std::sync::OnceLock::new();
    CLIENT
        .get_or_init(|| reqwest::blocking::ClientBuilder::from(client_settings()).build().map_err(|e| e.to_string()))
        .as_ref()
        .map_err(|e| instead("the HTTP client could not be built: {}", &[&e.why()], format!("the HTTP client could not be built: {e}")))
}

/// Any server that speaks the OpenAI chat-completions API.
pub struct OpenAiCompatChat {
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    /// The reasoning effort sent (`reasoning_effort`); `None` sends none.
    /// The job's own (`REVIEWER_<JOB>_EFFORT`), else `reasoning_effort()`.
    pub effort: Option<String>,
}

impl OpenAiCompatChat {
    fn ask(&self, system: &str, user: &str, stop: Option<&Stop>) -> Result<ChatReply> {
        // No key, no request: nothing is ever sent without the key chosen
        // for this place (`JobSettings::key_for`).
        if self.api_key.trim().is_empty() {
            return Err(failed(Spent::Nothing, Told::ours("no key for {}: nothing was sent", &[&Named(place_of(&self.base_url))])));
        }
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
        // `default` (or `none`) means no effort is sent, wherever it came from.
        let effort = self.effort.clone().filter(|e| !matches!(e.trim(), "" | "default" | "none"));
        if let Some(effort) = &effort {
            body["reasoning_effort"] = json!(effort);
        }
        let send = |body: &serde_json::Value| -> Result<(reqwest::StatusCode, String)> {
            if let Some(stop) = stop {
                if stop.is_set() {
                    return Err(GivenUp { started: false }.into());
                }
                return post_unless(&url, &self.api_key, body, stop);
            }
            let resp = http()?.post(&url).timeout(CHAT_TIMEOUT).bearer_auth(&self.api_key).json(body).send().with_context(|| Told::ours("calling {}", &[&Named(&url)]))?;
            Ok((resp.status(), resp.text()?))
        };
        let (mut status, mut text) = send(&body)?;
        // A model or server that does not take a reasoning effort refuses
        // the request outright (nothing ran, nothing was billed): it is
        // sent once more without the setting, so such a model works with
        // no configuration.
        if effort.is_some() && refuses_effort(status.as_u16(), &text) {
            log::warn("model.no_effort", "the model does not take a reasoning effort: asking without it (set the job's effort, or REVIEWER_REASONING_EFFORT, to default to skip this)").say(|| "  the model does not take a reasoning effort: asking without it (set the job's effort, or REVIEWER_REASONING_EFFORT, to default to skip this)".to_string());
            body.as_object_mut().expect("the body is an object").remove("reasoning_effort");
            (status, text) = send(&body)?;
        }
        if !status.is_success() {
            // Some models allow fewer output tokens than the limit asked for.
            if status.as_u16() == 400 && text.contains("max_tokens") {
                return Err(failed(Spent::Nothing, Told::and("chat request failed ({}): this model does not allow {} output tokens; set REVIEWER_MAX_OUTPUT_TOKENS to what it allows. It said: ", &[&status, &max_output_tokens()], text)));
            }
            return Err(failed(spent_at(status), Told::and("chat request failed ({}): ", &[&status], text)));
        }
        read_chat_reply(&text)
    }
}

impl ChatModel for OpenAiCompatChat {
    fn complete_json(&self, system: &str, user: &str) -> Result<ChatReply> {
        self.ask(system, user, None)
    }

    fn complete_json_unless(&self, system: &str, user: &str, stop: &Stop) -> Result<ChatReply> {
        self.ask(system, user, Some(stop))
    }

    /// Some servers' model lists carry prices in 1/10000 of a dollar per
    /// million tokens. Others leave the fields out, and this is `None`.
    fn output_limit(&self) -> Option<u64> {
        Some(max_output_tokens())
    }

    fn token_prices(&self) -> Option<(f64, f64)> {
        if self.api_key.trim().is_empty() {
            return None;
        }
        let url = format!("{}/models", self.base_url.trim_end_matches('/'));
        let list: serde_json::Value = http().ok()?.get(url).timeout(PRICES_TIMEOUT).bearer_auth(&self.api_key).send().ok()?.json().ok()?;
        let model = list["data"].as_array()?.iter().find(|m| m["id"] == self.model.as_str())?;
        let price = |key: &str| Some(model[key].as_f64()? / 10_000.0);
        Some((price("input_token_price_per_m")?, price("output_token_price_per_m")?))
    }
}

/// The text and the reported usage of an OpenAI-style chat completion.
fn read_chat_reply(text: &str) -> Result<ChatReply> {
    let v: serde_json::Value = serde_json::from_str(text).with_context(|| Told::and("unreadable chat reply: ", &[], text))?;
    let u = &v["usage"];
    let usage = u["prompt_tokens"]
        .as_u64()
        .map(|p| TokenUsage { prompt_tokens: p, completion_tokens: u["completion_tokens"].as_u64().unwrap_or(0) });
    let content = v["choices"][0]["message"]["content"].as_str().filter(|s| !s.trim().is_empty()).map(str::to_owned);
    Ok(ChatReply { content, usage, cost_usd: None })
}

/// The model the OpenAI-compatible API uses when none is set.
pub const DEFAULT_API_MODEL: &str = "deepseek/deepseek-v4.1-flash";

/// Where a review's model calls go.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Provider {
    /// An OpenAI-compatible API, paid per call (Novita by default).
    #[default]
    Api,
    /// Claude Code (`claude -p`) on the machine's own login.
    ClaudeCli,
    /// OpenCode (`opencode run`) on the machine's own login.
    OpenCodeCli,
}

impl Provider {
    pub const NAMES: [&'static str; 3] = ["api", "claude-cli", "opencode-cli"];

    pub fn name(self) -> &'static str {
        match self {
            Provider::Api => "api",
            Provider::ClaudeCli => "claude-cli",
            Provider::OpenCodeCli => "opencode-cli",
        }
    }

    /// What a stored provider name stands for. Stored usage from before
    /// there was a choice has no name at all, and is read as `api` when it
    /// is loaded; a name this build does not know, an empty one included,
    /// is `Unknown`, never the API.
    pub fn from_stored(name: &str) -> StoredProvider {
        match name.parse() {
            Ok(p) => StoredProvider::Known(p),
            Err(_) => StoredProvider::Unknown(name.to_string()),
        }
    }

    /// How this provider's calls go, and so how they are counted: the one
    /// decision both the transport and the cost accounting follow.
    pub fn route(self) -> Route {
        match self {
            Provider::Api => Route::Api,
            Provider::ClaudeCli => Route::Login(CliFlavour::ClaudeCode),
            Provider::OpenCodeCli => Route::Login(CliFlavour::OpenCode),
        }
    }

    /// The command-line agent's name, for a provider that is one.
    pub fn tool(self) -> Option<&'static str> {
        match self {
            Provider::Api => None,
            Provider::ClaudeCli => Some("Claude Code"),
            Provider::OpenCodeCli => Some("OpenCode"),
        }
    }

    /// The model to ask for: the one given, else the API's default, or
    /// Claude Code's (`opus`, the owner's choice of 2026-12-21). OpenCode
    /// with none given uses its own default (empty).
    pub fn model(self, given: Option<&str>) -> String {
        match given.map(str::trim).filter(|m| !m.is_empty()) {
            Some(m) => m.to_string(),
            None => match self {
                Provider::Api => DEFAULT_API_MODEL.to_string(),
                Provider::ClaudeCli => DEFAULT_CLAUDE_MODEL.to_string(),
                Provider::OpenCodeCli => String::new(),
            },
        }
    }

    /// "ran on the Claude Code login", for a command-line agent.
    pub fn ran_on(self) -> Option<String> {
        self.tool().map(|t| format!("ran on the {t} login"))
    }

    /// Which model this provider answers with, in words.
    pub fn describe(self, model: &str) -> String {
        match (self.tool(), model.is_empty()) {
            (None, _) => format!("{model} through the OpenAI-compatible API, paid per call"),
            (Some(t), true) => format!("the {t} login on the server's machine, with its default model; no per-call price"),
            (Some(t), false) => format!("{model} on the {t} login on the server's machine; no per-call price"),
        }
    }
}

/// How a provider's calls go and are counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// The OpenAI-compatible API: priced per call.
    Api,
    /// A command-line agent on the machine's login: tokens counted, no
    /// per-call price.
    Login(CliFlavour),
}

/// What a provider name stored with a review's usage stands for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoredProvider {
    Known(Provider),
    /// A name this build does not know (or an empty one): what the calls
    /// cost is not known, so no cost is shown for them.
    Unknown(String),
}

/// What is shown in place of a cost for a stored provider name this build
/// does not know.
pub const UNKNOWN_PROVIDER: &str = "provider not recognised: cost not shown";

impl std::str::FromStr for Provider {
    type Err = String;
    fn from_str(s: &str) -> Result<Provider, String> {
        match s.trim() {
            "api" => Ok(Provider::Api),
            "claude-cli" => Ok(Provider::ClaudeCli),
            "opencode-cli" => Ok(Provider::OpenCodeCli),
            other => Err(format!("unknown provider `{other}`: use one of {}", Provider::NAMES.join(", "))),
        }
    }
}

impl std::fmt::Display for Provider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// What the OpenAI-compatible API's `reasoning_effort` takes, and
/// `default` for none (`REVIEWER_REASONING_EFFORT`).
pub const API_EFFORTS: [&str; 5] = ["minimal", "low", "medium", "high", "default"];

/// Who answers one model job (backlog B-04, decision 0032): a chat
/// provider, or the decision model (`Classifier`). Each job allows some of
/// them (the review never the decision model).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobProvider {
    Chat(Provider),
    /// The decision endpoint (Novita's, or one that answers the same way).
    Decision,
}

impl JobProvider {
    pub const NAMES: [&'static str; 4] = ["api", "claude-cli", "opencode-cli", "decision"];

    pub fn name(self) -> &'static str {
        match self {
            JobProvider::Chat(p) => p.name(),
            JobProvider::Decision => "decision",
        }
    }

    /// The effort levels this provider takes: the API's `reasoning_effort`,
    /// Claude Code's `--effort`; none for OpenCode's `run` (no such flag) and
    /// the decision model (its thinking is set by its instruction file).
    pub fn efforts(self) -> &'static [&'static str] {
        match self {
            JobProvider::Chat(Provider::Api) => &API_EFFORTS,
            JobProvider::Chat(Provider::ClaudeCli) => &CLI_EFFORTS,
            JobProvider::Chat(Provider::OpenCodeCli) | JobProvider::Decision => &[],
        }
    }

    /// Whether the provider is reached at a base URL (the API, the decision
    /// endpoint); a command-line agent has none.
    pub fn takes_base_url(self) -> bool {
        matches!(self, JobProvider::Chat(Provider::Api) | JobProvider::Decision)
    }

    /// An effort for this provider, lower case; a sentence when it takes
    /// none or not this one.
    pub fn check_effort(self, effort: &str) -> Result<String, String> {
        let e = effort.trim().to_ascii_lowercase();
        let takes = self.efforts();
        if takes.is_empty() {
            return Err(format!("the provider {} takes no effort: leave the effort empty", self.name()));
        }
        if takes.contains(&e.as_str()) {
            Ok(e)
        } else {
            Err(format!("`{effort}` is not an effort the provider {} takes: use one of {}", self.name(), takes.join(", ")))
        }
    }
}

impl std::str::FromStr for JobProvider {
    type Err = String;
    fn from_str(s: &str) -> Result<JobProvider, String> {
        match s.trim() {
            "decision" => Ok(JobProvider::Decision),
            other => other.parse().map(JobProvider::Chat).map_err(|_| format!("unknown provider `{other}`: use one of {}", JobProvider::NAMES.join(", "))),
        }
    }
}

impl std::fmt::Display for JobProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// Where an address's calls go, as `scheme://host:port` in lower case (the
/// scheme's port when none is written): what a key is bound to. Two servers
/// on the same machine on different ports are different places, and so are
/// http and https on the same port. Empty when the address cannot be read.
pub fn origin_of(url: &str) -> String {
    match reqwest::Url::parse(url.trim()) {
        Ok(u) => match (u.host_str(), u.port_or_known_default()) {
            (Some(h), Some(p)) => format!("{}://{}:{p}", u.scheme(), h.to_ascii_lowercase()),
            _ => String::new(),
        },
        Err(_) => String::new(),
    }
}

/// An address's place as said to a person: `host:port`, or `http://host:port`
/// when it is not https (so two places that differ only by scheme read apart).
pub fn place_of(url: &str) -> String {
    let o = origin_of(url);
    o.strip_prefix("https://").map(str::to_string).unwrap_or(o)
}

/// A base URL a job may be sent to, checked: `https`, or `http` only to this
/// machine (`127.0.0.1`, `localhost`, `[::1]`); no user name or password in
/// it, no query or fragment. The URL without a trailing slash, or a
/// sentence.
pub fn check_base_url(url: &str) -> Result<String, String> {
    let given = url.trim();
    let u = reqwest::Url::parse(given).map_err(|e| format!("`{given}` is not a URL ({e}): give one such as https://api.novita.ai/openai/v1"))?;
    let host = u.host_str().unwrap_or("").to_ascii_lowercase();
    if host.is_empty() {
        return Err(format!("`{given}` names no host"));
    }
    let local = matches!(host.as_str(), "127.0.0.1" | "localhost" | "[::1]" | "::1");
    match u.scheme() {
        "https" => {}
        "http" if local => {}
        "http" => return Err(format!("`{given}` is not https: the redacted diff and the findings are sent there, so only https is taken (http only for 127.0.0.1 or localhost)")),
        other => return Err(format!("`{given}` uses {other}: only https is taken (http only for 127.0.0.1 or localhost)")),
    }
    if !u.username().is_empty() || u.password().is_some() {
        return Err(format!("the base URL for {host} holds a user name or password: give the address alone; keys come only from the environment"));
    }
    if u.query().is_some() || u.fragment().is_some() {
        return Err(format!("`{given}` has a query or fragment: give the base address alone"));
    }
    Ok(given.trim_end_matches('/').to_string())
}

/// A base URL stored on the server (the Settings page), checked: as
/// `check_base_url`, and `https` only. `http` to this machine is taken only
/// from the server's environment, never from a stored setting.
pub fn check_stored_base_url(url: &str) -> Result<String, String> {
    if reqwest::Url::parse(url.trim()).is_ok_and(|u| u.scheme() != "https") {
        return Err(format!("`{}` is not https: a base URL saved here must be https (http to this machine only from the server's environment)", url.trim()));
    }
    check_base_url(url)
}

/// Whether a program can be started: a path that is a file, or a name found
/// on the PATH. Asked before a command-line agent is saved as a job's
/// provider; a review still says so if it is gone by the time it runs.
pub fn program_found(program: &str) -> bool {
    let p = Path::new(program);
    if p.components().count() > 1 {
        return p.is_file();
    }
    std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(program).is_file()))
}

/// How the command-line agents are run.
#[derive(Debug, Clone, PartialEq)]
pub struct CliSettings {
    /// The `claude` program (`REVIEWER_CLAUDE_BIN`).
    pub claude_bin: String,
    /// The `opencode` program (`REVIEWER_OPENCODE_BIN`).
    pub opencode_bin: String,
    /// An OpenCode agent to answer as (`REVIEWER_OPENCODE_AGENT`): one
    /// defined in OpenCode's config with every tool denied.
    pub opencode_agent: Option<String>,
    /// How long one call may take before the program is stopped.
    pub timeout: Duration,
    /// How hard Claude Code thinks (`REVIEWER_CLI_EFFORT`, one of
    /// `CLI_EFFORTS`, passed as its `--effort`); `None`: the default,
    /// `medium`; `default`: no flag, the session's own. OpenCode's `run`
    /// has no such flag, so it is not passed there.
    pub effort: Option<String>,
    /// Where the subscription's limits go when a call's output has them
    /// (Claude Code; `platform::limits`); `None`: they are not read.
    pub on_limits: Option<LimitsSink>,
    /// Where the newest reading is asked for before each call; `None`: only
    /// what a run's own calls meet stops it.
    pub limits_known: Option<LimitsKnown>,
}

/// Seconds one command-line call may take by default.
pub const DEFAULT_CLI_TIMEOUT_SECS: u64 = 600;

/// The model Claude Code is asked for when none is set (the owner's
/// choice for reviews, 2026-12-21: Opus at medium effort).
pub const DEFAULT_CLAUDE_MODEL: &str = "opus";
/// Claude Code's effort when none is set.
pub const DEFAULT_CLAUDE_EFFORT: &str = "medium";
/// What `REVIEWER_CLI_EFFORT` takes: Claude Code's levels (`claude --help`
/// 2.1.353), and `default` for no flag.
pub const CLI_EFFORTS: [&str; 6] = ["low", "medium", "high", "xhigh", "max", "default"];

impl CliSettings {
    /// The settings from the flags or the environment, as both programs
    /// read them. A timeout of 0 would stop every call at once, so it is
    /// at least one second.
    pub fn new(claude_bin: String, opencode_bin: String, opencode_agent: Option<String>, timeout_secs: u64, effort: Option<String>) -> CliSettings {
        let effort = effort.map(|e| e.trim().to_ascii_lowercase()).filter(|e| !e.is_empty());
        CliSettings { claude_bin, opencode_bin, opencode_agent, timeout: Duration::from_secs(timeout_secs.max(1)), effort, on_limits: None, limits_known: None }
    }

    /// The effort passed to an agent of this flavour: Claude Code's, its
    /// default `medium` when none is set, none for `default`; never for
    /// OpenCode.
    pub fn effort_for(&self, flavour: CliFlavour) -> Option<String> {
        match flavour {
            CliFlavour::OpenCode => None,
            CliFlavour::ClaudeCode => match self.effort.as_deref() {
                None => Some(DEFAULT_CLAUDE_EFFORT.to_string()),
                Some("default") => None,
                Some(e) => Some(e.to_string()),
            },
        }
    }
}

/// Reads an effort level for the flags: one of `CLI_EFFORTS`.
pub fn parse_cli_effort(s: &str) -> Result<String, String> {
    let e = s.trim().to_ascii_lowercase();
    if CLI_EFFORTS.contains(&e.as_str()) {
        Ok(e)
    } else {
        Err(format!("`{s}` is not an effort level: use one of {}", CLI_EFFORTS.join(", ")))
    }
}

impl Default for CliSettings {
    fn default() -> CliSettings {
        CliSettings { claude_bin: "claude".into(), opencode_bin: "opencode".into(), opencode_agent: None, timeout: Duration::from_secs(DEFAULT_CLI_TIMEOUT_SECS), effort: None, on_limits: None, limits_known: None }
    }
}

/// Whether a variable of the server's own environment is kept from an agent
/// it starts: the server's settings, keys and secrets, its database and its
/// GitHub token. An agent reads text from the change under review and needs
/// none of them. The Novita key goes to OpenCode only, which may be set up
/// to use that provider itself.
fn withheld(program: &str, name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    let opencode = Path::new(program).file_stem().is_some_and(|p| p == "opencode");
    name.starts_with("REVIEWER_") || ["DATABASE_URL", "GITHUB_TOKEN", "GH_TOKEN"].contains(&name.as_str()) || (name == "NOVITA_API_KEY" && !opencode)
}

/// One run of a program: arguments as a list (never a shell), the text
/// for its standard input, its working folder, extra environment variables
/// and how long it may take.
#[derive(Debug, Clone)]
pub struct ProgramRun<'a> {
    pub program: &'a str,
    pub args: &'a [String],
    pub stdin: &'a str,
    pub dir: &'a Path,
    pub env: &'a [(String, String)],
    pub timeout: Duration,
    /// Once set, the program is stopped as at its timeout.
    pub stop: Option<&'a Stop>,
}

/// What a program that ran wrote, and how it ended (`None`: by a signal).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ProgramOutput {
    pub stdout: String,
    pub stderr: String,
    pub code: Option<i32>,
}

/// Why a program gave no output.
#[derive(Debug, Clone, PartialEq)]
pub enum ProgramFailure {
    NotFound,
    /// It never ran.
    NotStarted(String),
    /// With what it had written until it was stopped.
    TimedOut(String),
    /// It was no longer wanted (`ProgramRun::stop`) and was stopped; with
    /// what it had written until then.
    GivenUp(String),
    /// It ended, but what it wrote could not be read completely: a stream
    /// was still open after the grace period (something it started holds
    /// it), or reading it failed. The sentence says which.
    OutputIncomplete(String),
    Other(String),
}

/// Runs a program. The seam the tests use: they never start a real agent.
pub trait RunProgram: Send + Sync {
    fn run(&self, run: &ProgramRun) -> Result<ProgramOutput, ProgramFailure>;
}

/// Runs programs on this machine. The child is put in its own process
/// group, so a timeout stops whatever it started as well.
pub struct SystemPrograms {
    /// How long, once the program has ended, its output streams may take
    /// to close. A stream still open after it (a process the program
    /// started keeps it) makes the run an `OutputIncomplete` failure.
    pub grace: Duration,
}

/// The default grace for a program's output streams after it ends.
pub const OUTPUT_GRACE: Duration = Duration::from_secs(2);

impl Default for SystemPrograms {
    fn default() -> SystemPrograms {
        SystemPrograms { grace: OUTPUT_GRACE }
    }
}

impl RunProgram for SystemPrograms {
    fn run(&self, run: &ProgramRun) -> Result<ProgramOutput, ProgramFailure> {
        use std::io::{Read, Write};
        use std::process::{Command, Stdio};
        use std::sync::{mpsc, Arc, Mutex};

        let mut cmd = Command::new(run.program);
        for (name, _) in std::env::vars_os().filter(|(name, _)| withheld(run.program, &name.to_string_lossy())) {
            cmd.env_remove(name);
        }
        cmd.args(run.args).current_dir(run.dir).envs(run.env.iter().map(|(k, v)| (k, v))).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(ProgramFailure::NotFound),
            Err(e) => return Err(ProgramFailure::NotStarted(format!("could not start it: {e}"))),
        };
        if let Some(mut stdin) = child.stdin.take() {
            let text = run.stdin.to_string();
            // A program that stops reading early is not an error here.
            std::thread::spawn(move || {
                let _ = stdin.write_all(text.as_bytes());
            });
        }
        // Each stream is read into a buffer; a grandchild that keeps a pipe
        // open must not hold the call, so the readers are waited for only
        // for the grace once the program has ended. Each reader says how
        // it finished: the stream closed, or reading it failed.
        let (done_tx, done_rx) = mpsc::channel::<Result<(), String>>();
        let read_into = |name: &'static str, stream: Option<Box<dyn Read + Send>>| {
            let buffer = Arc::new(Mutex::new(Vec::new()));
            if let Some(mut stream) = stream {
                let (buffer, done) = (buffer.clone(), done_tx.clone());
                std::thread::spawn(move || {
                    let mut chunk = [0u8; 8192];
                    let end = loop {
                        match stream.read(&mut chunk) {
                            Ok(0) => break Ok(()),
                            Ok(n) => buffer.lock().unwrap_or_else(|p| p.into_inner()).extend_from_slice(&chunk[..n]),
                            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                            Err(e) => break Err(format!("reading its {name} failed: {e}")),
                        }
                    };
                    let _ = done.send(end);
                });
            } else {
                let _ = done_tx.send(Ok(()));
            }
            buffer
        };
        let stdout = read_into("standard output", child.stdout.take().map(|s| Box::new(s) as Box<dyn Read + Send>));
        let stderr = read_into("error output", child.stderr.take().map(|s| Box::new(s) as Box<dyn Read + Send>));
        let text = |b: &Arc<Mutex<Vec<u8>>>| String::from_utf8_lossy(&b.lock().unwrap_or_else(|p| p.into_inner())).into_owned();
        // Once stopped, its streams close at once: what is still in them
        // is read, briefly.
        let written = || {
            let until = Instant::now() + Duration::from_millis(500);
            while done_rx.recv_timeout(until.saturating_duration_since(Instant::now())).is_ok() {}
            text(&stdout)
        };
        let deadline = Instant::now() + run.timeout;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if Instant::now() >= deadline => {
                    stop_group(&mut child);
                    return Err(ProgramFailure::TimedOut(written()));
                }
                Ok(None) if run.stop.is_some_and(Stop::is_set) => {
                    stop_group(&mut child);
                    return Err(ProgramFailure::GivenUp(written()));
                }
                Ok(None) => std::thread::sleep(STOP_EVERY),
                Err(e) => {
                    stop_group(&mut child);
                    return Err(ProgramFailure::Other(format!("could not wait for it: {e}")));
                }
            }
        };
        let grace = Instant::now() + self.grace;
        for _ in 0..2 {
            match done_rx.recv_timeout(grace.saturating_duration_since(Instant::now())) {
                Ok(Ok(())) => {}
                Ok(Err(e)) => return Err(ProgramFailure::OutputIncomplete(e)),
                Err(_) => {
                    // Whatever it left running still holds a stream: stop
                    // it rather than leave it behind, and say so.
                    stop_group(&mut child);
                    return Err(ProgramFailure::OutputIncomplete(format!(
                        "its output was still open {} ms after it ended (a process it started may hold it)",
                        self.grace.as_millis()
                    )));
                }
            }
        }
        Ok(ProgramOutput { stdout: text(&stdout), stderr: text(&stderr), code: status.code() })
    }
}

/// Stops a child and everything in its process group.
fn stop_group(child: &mut std::process::Child) {
    #[cfg(unix)]
    {
        if let Ok(pid) = i32::try_from(child.id()) {
            // SAFETY: kill(2) with a negative pid signals the process group
            // the child leads (it was started with process_group(0)); it
            // touches no memory.
            unsafe {
                libc::kill(-pid, libc::SIGKILL);
            }
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// A fresh, empty folder for one call, removed when dropped: the agent's
/// working folder, so it has no repository to read or change.
pub struct EmptyDir(PathBuf);

impl EmptyDir {
    pub fn new() -> Result<EmptyDir> {
        static COUNT: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
        let name = format!("reviewer-cli-{}-{}-{nanos}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed));
        let path = std::env::temp_dir().join(name);
        let mut builder = std::fs::DirBuilder::new();
        // Only its owner may open it, from the moment it exists.
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&path).with_context(|| Told::ours("could not create the agent's empty working folder {} with only its owner allowed in", &[&Named(path.display())]))?;
        let dir = EmptyDir(path);
        #[cfg(unix)]
        {
            // The umask may have taken bits away (never added any): put
            // them back, or give up.
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| std::fs::metadata(p).map(|m| m.permissions().mode() & 0o777);
            if mode(&dir.0).ok() != Some(0o700) {
                let _ = std::fs::set_permissions(&dir.0, std::fs::Permissions::from_mode(0o700));
                if mode(&dir.0).ok() != Some(0o700) {
                    return Err(ours("could not make the agent's working folder {} open to its owner only (mode 0700)", &[&Named(dir.0.display())]));
                }
            }
        }
        Ok(dir)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for EmptyDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Which command-line agent, and so how its command is built and its
/// output read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CliFlavour {
    /// `claude -p --output-format stream-json --verbose`: one JSON event
    /// per line on stdout, the result last.
    ClaudeCode,
    /// `opencode run --format json`: one JSON event per line on stdout.
    OpenCode,
}

/// A command-line coding agent run in headless mode, once per call, on
/// the machine's own login. The prompt goes on standard input, never in
/// the arguments; the agent runs in a fresh empty folder with no tools.
pub struct CliChat {
    pub flavour: CliFlavour,
    /// The program to run (`claude`, `opencode`, or a path).
    pub program: String,
    /// The model to ask for; `None`: the agent's own default.
    pub model: Option<String>,
    /// OpenCode only: the agent to answer as.
    pub agent: Option<String>,
    /// Claude Code only: its `--effort`.
    pub effort: Option<String>,
    pub timeout: Duration,
    /// Claude Code only: where the limits its output reports go.
    pub on_limits: Option<LimitsSink>,
    /// Claude Code only: the newest reading, whichever run brought it.
    pub limits_known: Option<LimitsKnown>,
    /// When it was made ready: a limit read before that stops no call, so a
    /// run always makes its first ones and an old reading is found out.
    pub since: chrono::DateTime<chrono::Utc>,
    pub runner: Box<dyn RunProgram>,
}

/// The characters of the program's error output kept in a failure.
const STDERR_KEPT: usize = 300;

impl CliChat {
    /// The agent of this flavour, run on this machine (the flavour comes
    /// from `Provider::route`).
    pub fn new(flavour: CliFlavour, settings: &CliSettings, model: &str) -> CliChat {
        let program = match flavour {
            CliFlavour::ClaudeCode => settings.claude_bin.clone(),
            CliFlavour::OpenCode => settings.opencode_bin.clone(),
        };
        CliChat {
            flavour,
            program,
            model: Some(model.trim()).filter(|m| !m.is_empty()).map(str::to_owned),
            agent: settings.opencode_agent.clone().filter(|a| !a.trim().is_empty()),
            effort: settings.effort_for(flavour),
            timeout: settings.timeout,
            on_limits: settings.on_limits.clone().filter(|_| flavour == CliFlavour::ClaudeCode),
            limits_known: settings.limits_known.clone().filter(|_| flavour == CliFlavour::ClaudeCode),
            since: chrono::Utc::now(),
            runner: Box::new(SystemPrograms::default()),
        }
    }

    /// The arguments and the standard input for one call.
    pub fn command(&self, system: &str, user: &str) -> (Vec<String>, String) {
        let mut args: Vec<String> = Vec::new();
        let mut push = |a: &str| args.push(a.to_string());
        match self.flavour {
            CliFlavour::ClaudeCode => {
                // Print mode, its events as JSON lines (the result, and the
                // subscription's limits; `-p` takes stream-json only with
                // --verbose), no built-in tools, no MCP servers from any config, nothing saved to resume. The
                // system prompt is the harness's own instructions; the
                // request (with the diff) goes on stdin.
                for a in ["-p", "--output-format", "stream-json", "--verbose", "--tools", "", "--strict-mcp-config", "--no-session-persistence"] {
                    push(a);
                }
                // `=` keeps instructions that start with a dash a value.
                push(&format!("--system-prompt={system}"));
                if let Some(m) = &self.model {
                    push("--model");
                    push(m);
                }
                if let Some(e) = &self.effort {
                    push("--effort");
                    push(e);
                }
                (args, user.to_string())
            }
            CliFlavour::OpenCode => {
                // No message argument: `run` reads the whole message from
                // stdin. Never `--auto`: permission requests stay rejected.
                for a in ["run", "--format", "json", "--archived"] {
                    push(a);
                }
                if let Some(m) = &self.model {
                    push("--model");
                    push(m);
                }
                if let Some(a) = &self.agent {
                    push("--agent");
                    push(a);
                }
                // `run` has no system-prompt flag: one message, the
                // instructions first.
                (args, format!("{system}\n\n---\n\n{user}"))
            }
        }
    }

    fn failed(&self, code: Option<i32>, detail: &str, used: Option<TokenUsage>) -> anyhow::Error {
        let detail: String = detail.trim().chars().take(STDERR_KEPT).collect();
        let spent = used.map_or(Spent::Unknown, Spent::Tokens);
        let how = Named(code.map(|c| format!("exit code {c}")).unwrap_or_else(|| "stopped by a signal".into()));
        let program = Named(&self.program);
        if detail.is_empty() {
            return failed(spent, Told::ours("`{}` failed ({}): no error output; is it logged in on the server's machine?", &[&program, &how]));
        }
        // Claude Code's own name for an ending (`error_max_turns`): a word, no sentence.
        if detail.starts_with("error_") && detail.len() <= 60 && detail.bytes().all(|b| b.is_ascii_lowercase() || b == b'_') {
            return failed(spent, Told::ours("`{}` failed ({}): {}", &[&program, &how, &Named(detail)]));
        }
        failed(spent, Told::and("`{}` failed ({}): ", &[&program, &how], detail))
    }

    /// The reply in what the program wrote.
    pub fn read(&self, out: &ProgramOutput) -> Result<ChatReply> {
        match self.flavour {
            CliFlavour::ClaudeCode => self.read_claude(out),
            CliFlavour::OpenCode => self.read_opencode(out),
        }
    }

    /// Claude Code's result, the event of type `result`: `result` (the
    /// text), `is_error`, `usage` (input, cache and output tokens) and
    /// `total_cost_usd`. No other event is ever read as the reply; an
    /// object with no type is taken as the result.
    fn read_claude(&self, out: &ProgramOutput) -> Result<ChatReply> {
        let is_result = |v: &serde_json::Value| v.is_object() && (v["type"].is_null() || v["type"] == "result");
        let parsed = serde_json::from_str::<serde_json::Value>(out.stdout.trim())
            .ok()
            .filter(is_result)
            .or_else(|| out.stdout.lines().rev().find_map(|l| serde_json::from_str::<serde_json::Value>(l.trim()).ok().filter(is_result)));
        let Some(v) = parsed else {
            if out.code != Some(0) {
                return Err(self.failed(out.code, &out.stderr, None));
            }
            // Events with no result among them are named, not quoted.
            let text = out.stdout.trim();
            let events = text.lines().last().is_some_and(|l| serde_json::from_str::<serde_json::Value>(l).is_ok_and(|v| v.is_object()));
            let program = Named(&self.program);
            return Err(if events { ours("`{}` sent no JSON result: its output ended without one", &[&program]) } else { told("`{}` sent no JSON result: ", &[&program], text.chars().take(STDERR_KEPT).collect::<String>()) });
        };
        let u = &v["usage"];
        let n = |k: &str| u[k].as_u64().unwrap_or(0);
        let usage = (u["input_tokens"].is_u64() || u["output_tokens"].is_u64()).then(|| TokenUsage {
            prompt_tokens: n("input_tokens") + n("cache_creation_input_tokens") + n("cache_read_input_tokens"),
            completion_tokens: n("output_tokens"),
        });
        let subtype = v["subtype"].as_str().unwrap_or("");
        if v["is_error"].as_bool() == Some(true) || subtype.starts_with("error") {
            let message = v["result"].as_str().filter(|s| !s.trim().is_empty()).unwrap_or(if subtype.is_empty() { out.stderr.as_str() } else { subtype });
            return Err(self.failed(out.code, message, usage));
        }
        if out.code != Some(0) {
            return Err(self.failed(out.code, &out.stderr, usage));
        }
        let cost_usd = v["total_cost_usd"].as_f64().or_else(|| v["cost_usd"].as_f64());
        let content = v["result"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
        Ok(ChatReply { content, usage, cost_usd })
    }

    /// OpenCode's events, one JSON object a line: `text` parts are the
    /// reply in chunks, `step_finish` parts carry each step's cost and
    /// tokens, an `error` event is a failure. Anything else is ignored.
    fn read_opencode(&self, out: &ProgramOutput) -> Result<ChatReply> {
        let mut text = String::new();
        let mut usage: Option<TokenUsage> = None;
        let mut cost: Option<f64> = None;
        let mut error: Option<String> = None;
        for line in out.stdout.lines() {
            let Ok(event) = serde_json::from_str::<serde_json::Value>(line.trim()) else { continue };
            let part = &event["part"];
            match event["type"].as_str() {
                Some("text") => text.push_str(part["text"].as_str().unwrap_or("")),
                Some("step_finish") => {
                    if let Some(c) = part["cost"].as_f64() {
                        cost = Some(cost.unwrap_or(0.0) + c);
                    }
                    let t = &part["tokens"];
                    if t.is_object() {
                        let n = |v: &serde_json::Value| v.as_u64().unwrap_or(0);
                        let total = usage.get_or_insert(TokenUsage { prompt_tokens: 0, completion_tokens: 0 });
                        total.prompt_tokens += n(&t["input"]) + n(&t["cache"]["read"]) + n(&t["cache"]["write"]);
                        total.completion_tokens += n(&t["output"]) + n(&t["reasoning"]);
                    }
                }
                Some("error") => {
                    let e = &event["error"];
                    let message = e["message"].as_str().or_else(|| e["data"]["message"].as_str()).or_else(|| e.as_str()).or_else(|| e["type"].as_str()).unwrap_or("an error with no message");
                    error.get_or_insert_with(|| message.to_string());
                }
                _ => {}
            }
        }
        if let Some(message) = error {
            return Err(self.failed(out.code, &message, usage));
        }
        if out.code != Some(0) {
            return Err(self.failed(out.code, &out.stderr, usage));
        }
        let content = Some(text.trim()).filter(|s| !s.is_empty()).map(str::to_owned);
        Ok(ChatReply { content, usage, cost_usd: cost })
    }
}

impl CliChat {
    fn ask(&self, system: &str, user: &str, stop: Option<&Stop>) -> Result<ChatReply> {
        if stop.is_some_and(Stop::is_set) {
            return Err(GivenUp { started: false }.into());
        }
        let model = self.model.as_deref().unwrap_or_default();
        if let Some(limit) = self.limits_known.as_ref().and_then(|k| (k.0)()?.stops(model, self.since, chrono::Utc::now())) {
            return Err(not_started(&limit));
        }
        let (args, stdin) = self.command(system, user);
        let dir = EmptyDir::new()?;
        let env = [("NO_COLOR".to_string(), "1".to_string())];
        let run = ProgramRun { program: &self.program, args: &args, stdin: &stdin, dir: dir.path(), env: &env, timeout: self.timeout, stop };
        let asked = chrono::Utc::now();
        let ran = self.runner.run(&run);
        drop(dir);
        // Also from a call that failed, which is how a reached limit shows,
        // or was given up: a reading that arrived counts.
        let mut reading = match &ran {
            Ok(ProgramOutput { stdout, .. }) | Err(ProgramFailure::TimedOut(stdout) | ProgramFailure::GivenUp(stdout)) if self.flavour == CliFlavour::ClaudeCode => limits::read_events(stdout, chrono::Utc::now()),
            _ => None,
        };
        let ended = ran.is_ok();
        let reply = self.reply(ran);
        if reply.as_ref().is_ok_and(|r| r.content.is_some()) {
            reading = reading.map(|r| r.answered(model));
        }
        // Refused for the subscription's limit, which its fields say: no
        // answer came, and no other call would get one. Only of a failure
        // told in our own words: a call given up is that.
        let refused = reading.as_ref().filter(|r| r.refused()).cloned();
        if let (Some(sink), Some(reading)) = (&self.on_limits, reading) {
            (sink.0)(reading, asked, self.model.as_deref());
        }
        reply.map_err(|e| {
            let Some(reading) = refused else { return e };
            // It ended with no figure: no model ran. Stopped at its
            // timeout, what it used is not known.
            let unsaid = if ended { Spent::Nothing } else { Spent::Unknown };
            let limit = |used| AtLimit { limit: reading.met(), spent: Some(used) };
            match e.downcast::<ToldWith>() {
                Ok(t) => {
                    let used = t.fact::<Spent>().copied().filter(|s| *s != Spent::Unknown).unwrap_or(unsaid);
                    ToldWith::new(t.told, limit(used)).into()
                }
                Err(e) => e.downcast::<Told>().map_or_else(|e| e, |t| ToldWith::new(t, limit(unsaid)).into()),
            }
        })
    }

    /// The reply of a run that ended, or why there is none.
    fn reply(&self, ran: Result<ProgramOutput, ProgramFailure>) -> Result<ChatReply> {
        let out = match ran {
            Ok(out) => out,
            Err(ProgramFailure::NotFound) => return Err(failed(Spent::Nothing, Told::ours("`{}` was not found on the PATH of the server's machine: install it and log in there", &[&Named(&self.program)]))),
            Err(ProgramFailure::NotStarted(e)) => return Err(failed(Spent::Nothing, Told::and("`{}` could not be run: ", &[&Named(&self.program)], e))),
            Err(ProgramFailure::TimedOut(_)) => return Err(ours("`{}` gave no answer within {} s and was stopped", &[&Named(&self.program), &self.timeout.as_secs()])),
            Err(ProgramFailure::GivenUp(_)) => return Err(GivenUp { started: true }.into()),
            Err(ProgramFailure::OutputIncomplete(e)) => return Err(told("`{}` ended, but its output could not be read completely, so its reply is not used: ", &[&Named(&self.program)], e)),
            Err(ProgramFailure::Other(e)) => return Err(told("`{}` could not be run: ", &[&Named(&self.program)], e)),
        };
        self.read(&out)
    }
}

impl ChatModel for CliChat {
    fn complete_json(&self, system: &str, user: &str) -> Result<ChatReply> {
        self.ask(system, user, None)
    }

    fn complete_json_unless(&self, system: &str, user: &str, stop: &Stop) -> Result<ChatReply> {
        self.ask(system, user, Some(stop))
    }

    fn login(&self) -> Option<(CliFlavour, &str)> {
        Some((self.flavour, self.model.as_deref().unwrap_or_default()))
    }
}

/// The JSON object in a reply: models sometimes wrap it in a code fence or
/// a sentence, so it is read from the first `{`, and what follows the whole
/// object is ignored. Two different objects are refused: taking one of them
/// could leave findings out without a word.
pub fn json_object(text: &str) -> Result<serde_json::Value> {
    let (start, end) = (text.find('{'), text.rfind('}'));
    let (Some(start), Some(end)) = (start, end) else { bail!("the reply holds no JSON object") };
    if end < start {
        bail!("the reply holds no JSON object");
    }
    let text = &text[start..=end];
    let first = |text: &str| {
        let mut values = serde_json::Deserializer::from_str(text).into_iter::<serde_json::Value>();
        values.next().map(|v| (v, values.byte_offset()))
    };
    let Some((object, read)) = first(text) else { bail!("the reply holds no JSON object") };
    let object = object.context("the reply's JSON could not be read")?;
    let mut rest = &text[read..];
    while let Some(at) = rest.find('{') {
        rest = &rest[at..];
        rest = match first(rest) {
            Some((Ok(v), read)) if v == object || v.as_object().is_some_and(|o| o.is_empty()) => &rest[read..],
            Some((Ok(_), _)) => bail!("the reply holds two different JSON objects"),
            _ => &rest[1..],
        };
    }
    Ok(object)
}

// ---------- The decision model ----------
//
// The request and reply shapes are the marketing harness's (artisan's
// `NovitaClassifier`), which uses the same endpoint; only text is sent
// here, so its image parts are left out.

/// One piece of what a `Classifier` reads. Only text is needed here.
#[derive(Debug, Clone, PartialEq)]
pub enum Part {
    Text(String),
}

/// How a decision is asked: one option of several, yes or no, or a score
/// from 0 to 5.
#[derive(Debug, Clone, PartialEq)]
pub enum Ask {
    Choice(Vec<String>),
    /// The options are `false` and `true`, in that order.
    YesNo,
    /// The options are `0` to `5`, in that order.
    Score,
}

impl Ask {
    /// The kind as the decision endpoint names it. `noul` is the endpoint's
    /// own name for a yes/no question (options `false`, `true`), not a typo.
    pub fn kind(&self) -> &'static str {
        match self {
            Ask::Choice(_) => "choice",
            Ask::YesNo => "noul",
            Ask::Score => "score",
        }
    }

    /// The options the reply's probabilities follow, in order.
    pub fn options(&self) -> Vec<String> {
        match self {
            Ask::Choice(o) => o.clone(),
            Ask::YesNo => vec!["false".into(), "true".into()],
            Ask::Score => (0..=5).map(|i| i.to_string()).collect(),
        }
    }
}

/// Lets the model reason before it answers when it is unsure: it thinks
/// only when its most likely option is under `below`, and the reasoning
/// comes back with the answer. Only for `YesNo` and `Choice`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Thinking {
    pub below: f64,
}

/// A classifier's reply.
#[derive(Debug, Clone, PartialEq)]
pub struct Decision {
    /// One per option, in the options' order; an error when the reply does
    /// not answer the options asked (the call was still made and may be
    /// billed).
    pub probabilities: std::result::Result<Vec<f64>, Told>,
    /// Input tokens the call was billed for, when the reply says.
    pub prompt_tokens: Option<u64>,
    /// Output tokens (1 without thinking; not billed).
    pub completion_tokens: Option<u64>,
    /// The model reasoned before answering.
    pub thought: bool,
    /// The model's own reasoning text, when it reasoned and returned it.
    pub reasoning: Option<String>,
}

/// A decision model: one question with fixed options, answered with a
/// probability per option and no prose. `Sync`, so that several questions
/// can be asked at once from threads.
pub trait Classifier: Sync {
    /// How likely each of `ask.options()` is as the answer to `question`
    /// about `content`, optionally with thinking. An error means no reply
    /// came back (network or HTTP error).
    fn decide(&self, content: &[Part], question: &str, ask: &Ask, thinking: Option<Thinking>) -> Result<Decision>;
}

/// Novita's decision endpoint.
pub const DEFAULT_CLASSIFIER_URL: &str = "https://api.novita.ai/v3/autotrust/v1/decide";
/// AutoTrust JEV-27B-VL, the decision model the marketing harness uses.
pub const DEFAULT_CLASSIFIER_MODEL: &str = "autotrust/jev-27b-vl";
/// US dollars per million input tokens (only input is billed): the price
/// the marketing harness measured.
pub const DEFAULT_CLASSIFIER_PRICE: f64 = 0.03;

/// Novita's API host, where the decision endpoint is.
pub const NOVITA_HOST: &str = "api.novita.ai";

/// The host of an address, lower case, without scheme, port or path
/// (`https://API.novita.ai:443/v3` → `api.novita.ai`); empty if none.
pub fn host_of(url: &str) -> String {
    let url = url.trim();
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://")).unwrap_or(url);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority.rsplit('@').next().unwrap_or("");
    host.split(':').next().unwrap_or("").to_ascii_lowercase()
}

/// Whether an API address is Novita's.
pub fn is_novita(url: &str) -> bool {
    host_of(url) == NOVITA_HOST
}

/// Novita's decision endpoint (or one that answers the same way): one
/// question about text, answered with a probability per option. Billed by
/// input tokens only. Thinking is off unless asked for.
pub struct NovitaClassifier {
    /// The endpoint itself (`.../v3/autotrust/v1/decide`), not a base.
    pub url: String,
    pub api_key: String,
    pub model: String,
}

#[derive(serde::Deserialize)]
struct DecideResponse {
    options: Vec<String>,
    probabilities: Vec<f64>,
}

/// Thinking effort and the most tokens it may use (as the marketing
/// harness measured them).
const THINK_EFFORT: &str = "low";
const THINK_BUDGET: u32 = 1024;

/// The request body. Thinking, when asked for, is `auto` (only when the
/// answer is unsure), at low effort and a bounded budget, with the
/// reasoning text returned.
fn decide_body(model: &str, content: &[Part], question: &str, ask: &Ask, thinking: Option<Thinking>) -> Result<serde_json::Value> {
    let state: Vec<serde_json::Value> = content.iter().map(|p| match p {
        Part::Text(t) => json!(t),
    }).collect();
    let mut body = json!({
        "model": model,
        "kind": ask.kind(),
        "state": state,
        "question": question,
    });
    if let Ask::Choice(options) = ask {
        body["options"] = json!(options);
    }
    if let Some(t) = thinking {
        if matches!(ask, Ask::Score) {
            bail!("the decision model cannot think about a score");
        }
        body["thinking"] = json!("auto");
        body["threshold"] = json!(t.below);
        body["reasoning_effort"] = json!(THINK_EFFORT);
        body["think_budget"] = json!(THINK_BUDGET);
        body["return_reasoning"] = json!(true);
    }
    Ok(body)
}

/// Checks that the reply answers the options that were asked, in order.
/// The token counts and the reasoning are read even from a reply that does
/// not.
fn read_decision(text: &str, options: &[String]) -> Decision {
    let v = serde_json::from_str::<serde_json::Value>(text).ok();
    let field = |f: &dyn Fn(&serde_json::Value) -> Option<u64>| v.as_ref().and_then(f);
    let prompt_tokens = field(&|v| v["usage"]["prompt_tokens"].as_u64());
    let completion_tokens = field(&|v| v["usage"]["completion_tokens"].as_u64());
    let thinking = v.as_ref().map(|v| v["thinking"].clone()).unwrap_or_default();
    let reasoning = thinking["reasoning"].as_str().map(str::trim).filter(|r| !r.is_empty()).map(str::to_owned);
    let thought = thinking["used"].as_bool().unwrap_or(false)
        || v.as_ref().and_then(|v| v["num_model_requests"].as_u64()).is_some_and(|n| n > 1)
        || reasoning.is_some();
    let probabilities = match serde_json::from_str::<DecideResponse>(text) {
        Ok(r) if r.options == options && r.probabilities.len() == options.len() && r.probabilities.iter().all(|p| p.is_finite() && (0.0..=1.0).contains(p)) => Ok(r.probabilities),
        Ok(_) => Err(Told::and("the decision reply does not match the options asked: ", &[], short(text))),
        Err(e) => Err(Told::instead("unexpected decision reply: {}", &[&e.why()], format!("unexpected decision reply ({e}): {}", short(text)))),
    };
    Decision { probabilities, prompt_tokens, completion_tokens, thought, reasoning }
}

/// The start of a reply, for an error message.
fn short(text: &str) -> String {
    text.chars().take(300).collect()
}

impl Classifier for NovitaClassifier {
    fn decide(&self, content: &[Part], question: &str, ask: &Ask, thinking: Option<Thinking>) -> Result<Decision> {
        if self.api_key.trim().is_empty() {
            return Err(failed(Spent::Nothing, Told::ours("no key for the decision endpoint at {}: nothing was sent", &[&Named(place_of(&self.url))])));
        }
        let body = decide_body(&self.model, content, question, ask, thinking)?;
        let timeout = if thinking.is_some() { 180 } else { 60 };
        let resp = http()?
            .post(&self.url)
            .timeout(Duration::from_secs(timeout))
            .bearer_auth(&self.api_key)
            .json(&body)
            .send()
            .with_context(|| Told::ours("calling the decision endpoint {}", &[&Named(&self.url)]))?;
        let status = resp.status();
        let text = resp.text()?;
        if !status.is_success() {
            return Err(failed(spent_at(status), Told::and("decision request failed ({}): ", &[&status], short(&text))));
        }
        Ok(read_decision(&text, &ask.options()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    struct Canned(Mutex<Vec<Result<ChatReply>>>);
    impl ChatModel for Canned {
        fn complete_json(&self, _: &str, _: &str) -> Result<ChatReply> {
            self.0.lock().unwrap().remove(0)
        }
    }

    #[test]
    fn every_attempt_is_counted_retries_and_failures_included() {
        let reply = |t: Option<&str>| Ok(ChatReply { content: t.map(str::to_owned), usage: Some(TokenUsage { prompt_tokens: 10, completion_tokens: 2 }), cost_usd: None });
        let llm = Canned(Mutex::new(vec![Err(anyhow!("down")), reply(None), reply(Some("{\"a\": 1}"))]));
        let mut usage = ChatUsage::default();
        let v = complete_parsed(&llm, "s", "u", "test", json_object, &mut usage).unwrap();
        assert_eq!(v["a"], 1);
        assert_eq!((usage.calls, usage.failed_calls, usage.prompt_tokens), (2, 1, 20));
        // Two attempts were asked again; one reply had no text.
        assert_eq!((usage.retries, usage.unusable_replies, usage.out_of_tokens), (2, 1, 0));
    }

    /// A model that stops at its output limit with nothing said.
    struct Exhausted(Mutex<u32>);
    impl ChatModel for Exhausted {
        fn complete_json(&self, _: &str, _: &str) -> Result<ChatReply> {
            *self.0.lock().unwrap() += 1;
            Ok(ChatReply { content: None, usage: Some(TokenUsage { prompt_tokens: 100, completion_tokens: 4_000 }), cost_usd: None })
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
        assert_eq!((usage.out_of_tokens, usage.retries), (1, 0));
        // An answer cut off part-way by the limit is not asked again either.
        struct CutOff(Mutex<u32>);
        impl ChatModel for CutOff {
            fn complete_json(&self, _: &str, _: &str) -> Result<ChatReply> {
                *self.0.lock().unwrap() += 1;
                Ok(ChatReply { content: Some("{\"findings\": [{\"file\": \"a".into()), usage: Some(TokenUsage { prompt_tokens: 100, completion_tokens: 4_000 }), cost_usd: None })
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
        // What follows a whole object is ignored, whatever it holds.
        for after in ["\n\n}", "\n\nI left {b} out.", "\n```\n{\"a\": [1]}", " {}"] {
            assert_eq!(json_object(&format!("Here: {{\"a\": [1]}}{after}")).unwrap(), json!({"a": [1]}), "{after}");
        }
        // Never one of two answers, and never a piece of a broken one.
        assert!(json_object(r#"{"findings": []} Corrected: {"findings": [{"line": 1}]}"#).unwrap_err().to_string().contains("two different"));
        assert!(json_object(r#"{"findings": [{"line": 1}, {"line": 2"#).is_err());
    }

    #[test]
    fn an_agent_is_not_given_the_servers_own_secrets() {
        for name in ["REVIEWER_API_KEY", "REVIEWER_WEBHOOK_SECRET", "REVIEWER_GITHUB_TOKEN", "reviewer_check_api_key", "DATABASE_URL", "GITHUB_TOKEN", "GH_TOKEN", "NOVITA_API_KEY"] {
            assert!(withheld("claude", name), "{name}");
        }
        assert!(withheld("opencode", "GH_TOKEN") && !withheld("opencode", "NOVITA_API_KEY"));
        for name in ["PATH", "HOME", "HTTPS_PROXY", "ANTHROPIC_API_KEY", "CLAUDE_CODE_OAUTH_TOKEN", "CLAUDE_CONFIG_DIR"] {
            assert!(!withheld("claude", name), "{name}");
        }
    }

    /// Each run seen: the program, its arguments, its stdin, its folder,
    /// and whether the folder was empty.
    type Seen = std::sync::Arc<Mutex<Vec<(String, Vec<String>, String, PathBuf, bool)>>>;

    /// Records each run and answers with what it was given.
    struct FakeRunner {
        answer: Result<ProgramOutput, ProgramFailure>,
        seen: Seen,
    }
    impl RunProgram for FakeRunner {
        fn run(&self, run: &ProgramRun) -> Result<ProgramOutput, ProgramFailure> {
            let empty = std::fs::read_dir(run.dir).map(|mut d| d.next().is_none()).unwrap_or(false);
            self.seen.lock().unwrap().push((run.program.to_string(), run.args.to_vec(), run.stdin.to_string(), run.dir.to_path_buf(), empty));
            self.answer.clone()
        }
    }

    fn agent(flavour: CliFlavour, model: Option<&str>, answer: Result<ProgramOutput, ProgramFailure>) -> CliChat {
        recording(flavour, model, answer).0
    }

    fn recording(flavour: CliFlavour, model: Option<&str>, answer: Result<ProgramOutput, ProgramFailure>) -> (CliChat, Seen) {
        let program = if flavour == CliFlavour::ClaudeCode { "claude" } else { "opencode" };
        let seen = Seen::default();
        let chat = CliChat {
            flavour,
            program: program.into(),
            model: model.map(str::to_owned),
            agent: None,
            effort: None,
            timeout: Duration::from_secs(600),
            on_limits: None,
            limits_known: None,
            since: chrono::Utc::now(),
            runner: Box::new(FakeRunner { answer, seen: seen.clone() }),
        };
        (chat, seen)
    }

    fn ok(stdout: &str) -> Result<ProgramOutput, ProgramFailure> {
        Ok(ProgramOutput { stdout: stdout.into(), stderr: String::new(), code: Some(0) })
    }

    const PROMPT: &str = "Review this diff: +const KEY = 1; with a long body";

    #[test]
    fn claude_code_gets_the_prompt_on_stdin_no_tools_and_a_model_only_when_set() {
        let (chat, seen) = recording(CliFlavour::ClaudeCode, None, ok(r#"{"type":"result","subtype":"success","is_error":false,"result":"{}"}"#));
        chat.complete_json("- Be strict.", PROMPT).unwrap();
        let (program, args, stdin, dir, empty) = seen.lock().unwrap().remove(0);
        assert_eq!(program, "claude");
        assert_eq!(args, ["-p", "--output-format", "stream-json", "--verbose", "--tools", "", "--strict-mcp-config", "--no-session-persistence", "--system-prompt=- Be strict."]);
        assert_eq!(stdin, PROMPT);
        assert!(args.iter().all(|a| !a.contains("Review this diff")));
        // A fresh empty folder, removed afterwards.
        assert!(empty && !dir.exists(), "{}", dir.display());
        let (chat, seen) = recording(CliFlavour::ClaudeCode, Some("sonnet"), ok(r#"{"result":"{}"}"#));
        chat.complete_json("s", PROMPT).unwrap();
        assert!(seen.lock().unwrap()[0].1.ends_with(&["--model".to_string(), "sonnet".to_string()]));
        // As built for a run with nothing set: Opus at medium effort.
        let (mut chat, seen) = recording(CliFlavour::ClaudeCode, Some(&Provider::ClaudeCli.model(None)), ok(r#"{"result":"{}"}"#));
        chat.effort = CliSettings::default().effort_for(CliFlavour::ClaudeCode);
        chat.complete_json("s", PROMPT).unwrap();
        let args = seen.lock().unwrap()[0].1.clone();
        assert!(args.ends_with(&["--model".to_string(), "opus".to_string(), "--effort".to_string(), "medium".to_string()]), "{args:?}");
    }

    #[test]
    fn opencode_gets_one_message_on_stdin_archived_as_json_and_never_auto() {
        let (mut chat, seen) = recording(CliFlavour::OpenCode, None, ok(r#"{"type":"text","part":{"text":"{}"}}"#));
        chat.complete_json("Be strict.", PROMPT).unwrap();
        let (program, args, stdin, _, empty) = seen.lock().unwrap().remove(0);
        assert_eq!(program, "opencode");
        assert_eq!(args, ["run", "--format", "json", "--archived"]);
        assert_eq!(stdin, format!("Be strict.\n\n---\n\n{PROMPT}"));
        assert!(empty);
        chat.model = Some("anthropic/claude-x#high".into());
        chat.agent = Some("review".into());
        chat.complete_json("s", PROMPT).unwrap();
        let args = seen.lock().unwrap().remove(0).1;
        assert_eq!(args, ["run", "--format", "json", "--archived", "--model", "anthropic/claude-x#high", "--agent", "review"]);
        assert!(!args.iter().any(|a| a == "--auto" || a.contains(PROMPT)));
    }

    #[test]
    fn claude_codes_result_gives_the_text_usage_and_the_tools_own_figure() {
        let chat = agent(
            CliFlavour::ClaudeCode,
            None,
            ok(r#"{"type":"result","subtype":"success","is_error":false,"result":"  ```json\n{\"findings\": []}\n```\n","total_cost_usd":0.0421,"usage":{"input_tokens":12,"cache_creation_input_tokens":3000,"cache_read_input_tokens":500,"output_tokens":250}}"#),
        );
        let r = chat.complete_json("s", "u").unwrap();
        assert_eq!(r.content.as_deref(), Some("```json\n{\"findings\": []}\n```"));
        assert_eq!(r.usage, Some(TokenUsage { prompt_tokens: 3512, completion_tokens: 250 }));
        assert_eq!(r.cost_usd, Some(0.0421));
        assert_eq!(json_object(&r.content.unwrap()).unwrap()["findings"], json!([]));
        // No usage reported: none counted; an empty result is no text.
        let r = agent(CliFlavour::ClaudeCode, None, ok(r#"{"result":"   "}"#)).complete_json("s", "u").unwrap();
        assert_eq!((r.content, r.usage, r.cost_usd), (None, None, None));
    }

    #[test]
    fn claude_codes_error_result_and_a_failed_run_are_sentences() {
        let out = ProgramOutput { stdout: r#"{"type":"result","subtype":"success","is_error":true,"result":"Invalid API key · Please run /login"}"#.into(), stderr: String::new(), code: Some(1) };
        let e = agent(CliFlavour::ClaudeCode, None, Ok(out)).complete_json("s", "u").unwrap_err().to_string();
        assert_eq!(e, "`claude` failed (exit code 1): Invalid API key · Please run /login");
        let out = ProgramOutput { stdout: r#"{"subtype":"error_max_turns","is_error":false}"#.into(), stderr: String::new(), code: Some(0) };
        assert!(agent(CliFlavour::ClaudeCode, None, Ok(out)).complete_json("s", "u").unwrap_err().to_string().contains("error_max_turns"));
        let long = "x".repeat(1000);
        let out = ProgramOutput { stdout: String::new(), stderr: format!("not logged in {long}"), code: Some(2) };
        let e = agent(CliFlavour::ClaudeCode, None, Ok(out)).complete_json("s", "u").unwrap_err().to_string();
        assert!(e.starts_with("`claude` failed (exit code 2): not logged in xxx") && e.len() < 360, "{e}");
        let out = ProgramOutput { stdout: "not json".into(), stderr: String::new(), code: Some(0) };
        assert!(agent(CliFlavour::ClaudeCode, None, Ok(out)).complete_json("s", "u").unwrap_err().to_string().contains("no JSON result"));
    }

    /// What the log says of an agent's failure: its exit code and kind, our
    /// own words in full, and never the agent's.
    #[test]
    fn an_agents_failure_is_logged_by_its_kind() {
        let said = |stdout: &str, stderr: &str, code| {
            let out = ProgramOutput { stdout: stdout.into(), stderr: stderr.into(), code: Some(code) };
            format!("{:?}", agent(CliFlavour::ClaudeCode, None, Ok(out)).complete_json("s", "u").unwrap_err().why())
        };
        assert_eq!(said("", "", 1), "Why(\"`claude` failed (exit code 1): no error output; is it logged in on the server's machine?\")");
        assert_eq!(said("", "PLANTED: not logged in", 1), "Why(\"`claude` failed (exit code 1): it reads like: not logged in (a text of 22 characters, not logged)\")");
        assert_eq!(said(r#"{"subtype":"error_max_turns"}"#, "", 0), "Why(\"`claude` failed (exit code 0): error_max_turns\")");
        assert_eq!(said(r#"{"type":"system","x":"PLANTED"}"#, "", 0), "Why(\"`claude` sent no JSON result: its output ended without one\")");
        assert_eq!(said("PLANTED", "", 0), "Why(\"`claude` sent no JSON result: of no kind known here (a text of 7 characters, not logged)\")");
        let gone = agent(CliFlavour::ClaudeCode, None, Err(ProgramFailure::TimedOut("PLANTED".into()))).complete_json("s", "u").unwrap_err();
        assert!(format!("{:?}", gone.why()).contains("gave no answer within") && !format!("{:?}", gone.why()).contains("PLANTED"));
    }

    /// Only the fields of a call that got no answer say that a limit is
    /// reached: not the words of an error or an answer, and not a limit the
    /// call went past.
    #[test]
    fn a_reached_limit_is_known_by_its_fields_and_is_not_asked_again() {
        let event = |info: serde_json::Value| json!({"type": "rate_limit_event", "rate_limit_info": info}).to_string();
        let said = |event: &str, error: bool, text: &str| ProgramOutput { stdout: format!("{event}\n{}", json!({"type": "result", "is_error": error, "result": text})), stderr: String::new(), code: Some(i32::from(error)) };
        let (hit, open) = (event(json!({"status": "rejected", "rateLimitType": "five_hour"})), event(json!({"status": "allowed_warning", "rateLimitType": "five_hour"})));
        let past = event(json!({"status": "rejected", "rateLimitType": "five_hour", "isUsingOverage": true}));
        let words = "You've hit your session limit: 429, retry after 1 s";
        let ask = |flavour, answer: Result<ProgramOutput, ProgramFailure>| {
            let (mut chat, seen) = recording(flavour, None, answer);
            let last: Arc<Mutex<Option<limits::Reading>>> = Arc::default();
            let into = last.clone();
            chat.on_limits = Some(LimitsSink(Arc::new(move |r, _, _| *into.lock().unwrap() = Some(r))));
            let mut used = ChatUsage::default();
            let r = complete_parsed(&chat, "s", "u", "review", json_object, &mut used);
            let calls = seen.lock().unwrap().len();
            let stored = last.lock().unwrap().as_ref().is_some_and(limits::Reading::refused);
            (calls, r.is_err_and(|e| limit_reached(&e).is_some()), used.retries, stored)
        };
        let claude = |answer| ask(CliFlavour::ClaudeCode, answer);
        assert_eq!(claude(Ok(said(&hit, true, words))), (1, true, 0, true));
        // Cut off with no result, or stopped at its timeout, after saying so.
        assert_eq!(claude(Ok(ProgramOutput { stdout: hit.clone(), stderr: String::new(), code: Some(1) })), (1, true, 0, true));
        assert_eq!(claude(Err(ProgramFailure::TimedOut(hit.clone()))), (1, true, 0, true));
        // An overload, a short rate limit, a timeout, a failure on extra usage.
        for other in [Ok(said("", true, words)), Ok(said(&open, true, words)), Ok(said(&past, true, words)), Err(ProgramFailure::TimedOut(open.clone())), Err(ProgramFailure::Other("x".into()))] {
            assert_eq!(claude(other), (3, false, 2, false));
        }
        assert_eq!(claude(Ok(said("", false, words))), (3, false, 2, false), "an answer's words say nothing");
        // Answered past the limit: no stop, and nobody else is told of one.
        for event in [&past, &hit] {
            assert_eq!(claude(Ok(said(event, false, r#"{"a": 1}"#))), (1, false, 0, false));
        }
        assert_eq!(ask(CliFlavour::OpenCode, Ok(ProgramOutput { stdout: hit.clone(), stderr: words.into(), code: Some(1) })), (3, false, 2, false));
    }

    /// Claude Code 2.1.354's output, cut down: its ids replaced, the events
    /// that matter to the reader kept.
    const RECORDED: &str = concat!(
        r#"{"type":"system","subtype":"init","cwd":"/tmp/x","session_id":"S","tools":[],"mcp_servers":[]}"#, "\n",
        r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"OK"}],"usage":{"input_tokens":2,"output_tokens":4}},"session_id":"S"}"#, "\n",
        r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed","resetsAt":1797931800,"rateLimitType":"five_hour","isUsingOverage":false,"unifiedWindows":{"five_hour":{"utilization":0.24,"resetsAt":1797931800,"status":"allowed"}}},"session_id":"S"}"#, "\n",
        r#"{"type":"system","subtype":"post_turn_summary","status_detail":"OK","session_id":"S"}"#, "\n",
        r#"{"type":"result","subtype":"success","is_error":false,"result":"OK","total_cost_usd":0.00281122,"usage":{"input_tokens":2,"cache_creation_input_tokens":13326,"cache_read_input_tokens":14382,"output_tokens":4},"session_id":"S"}"#, "\n",
    );

    #[test]
    fn claude_codes_stream_gives_the_same_reply_and_the_limits_go_to_the_sink() {
        let (mut chat, _) = recording(CliFlavour::ClaudeCode, None, ok(RECORDED));
        let same = |r: ChatReply| assert_eq!(r, ChatReply { content: Some("OK".into()), usage: Some(TokenUsage { prompt_tokens: 27710, completion_tokens: 4 }), cost_usd: Some(0.00281122) });
        same(chat.complete_json("s", "u").unwrap());
        let got: Arc<Mutex<Vec<limits::Reading>>> = Arc::default();
        let into = got.clone();
        let sink = LimitsSink(Arc::new(move |r, _, _| into.lock().unwrap().push(r)));
        chat.on_limits = Some(sink.clone());
        same(chat.complete_json("s", "u").unwrap());
        // No event (an older CLI): the same reply, no reading.
        chat.runner = Box::new(FakeRunner { answer: ok(&RECORDED.replace("rate_limit_event", "something_else")), seen: Seen::default() });
        same(chat.complete_json("s", "u").unwrap());
        assert_eq!(got.lock().unwrap().len(), 1);
        // A refused call fails with the CLI's words, and its limits are read.
        let refused = concat!(
            r#"{"type":"rate_limit_event","rate_limit_info":{"status":"rejected","rateLimitType":"five_hour","resetsAt":RESET}}"#, "\n",
            r#"{"type":"result","subtype":"success","is_error":true,"result":"You've hit your session limit"}"#,
        )
        .replace("RESET", &(chrono::Utc::now().timestamp() + 600).to_string());
        chat.runner = Box::new(FakeRunner { answer: Ok(ProgramOutput { stdout: refused, stderr: String::new(), code: Some(1) }), seen: Seen::default() });
        assert_eq!(chat.complete_json("s", "u").unwrap_err().to_string(), "`claude` failed (exit code 1): You've hit your session limit");
        assert!(!got.lock().unwrap()[1].reached.is_empty());
        // Only Claude Code's are read.
        let settings = CliSettings { on_limits: Some(sink), ..CliSettings::default() };
        assert!(CliChat::new(CliFlavour::OpenCode, &settings, "").on_limits.is_none() && CliChat::new(CliFlavour::ClaudeCode, &settings, "").on_limits.is_some());
    }

    #[test]
    fn a_stream_cut_before_its_result_is_never_read_as_the_reply() {
        let cut: String = RECORDED.lines().take(2).collect::<Vec<_>>().join("\n");
        let e = agent(CliFlavour::ClaudeCode, None, ok(&cut)).complete_json("s", "u").unwrap_err().to_string();
        assert!(e.starts_with("`claude` sent no JSON result:"), "{e}");
        let only = RECORDED.lines().next().unwrap();
        assert!(agent(CliFlavour::ClaudeCode, None, ok(only)).complete_json("s", "u").is_err());
        let out = ProgramOutput { stdout: cut, stderr: "killed".into(), code: Some(137) };
        assert_eq!(agent(CliFlavour::ClaudeCode, None, Ok(out)).complete_json("s", "u").unwrap_err().to_string(), "`claude` failed (exit code 137): killed");
    }

    #[test]
    fn opencodes_events_give_the_text_in_order_and_each_steps_tokens_and_cost() {
        let stream = [
            r#"{"type":"step_start","timestamp":1,"sessionID":"s","part":{"type":"step-start"}}"#,
            r#"{"type":"reasoning","timestamp":2,"sessionID":"s","part":{"type":"reasoning","text":"thinking about {it}"}}"#,
            r#"{"type":"text","timestamp":3,"sessionID":"s","part":{"type":"text","text":"  {\"findings\": "}}"#,
            r#"{"type":"tool_use","timestamp":4,"sessionID":"s","part":{"type":"tool","state":{"status":"error","error":"rejected"}}}"#,
            "a line that is not JSON",
            r#"{"type":"step_finish","timestamp":5,"sessionID":"s","part":{"cost":0.01,"tokens":{"input":100,"output":20,"reasoning":5,"cache":{"read":50,"write":0}}}}"#,
            r#"{"type":"text","timestamp":6,"sessionID":"s","part":{"type":"text","text":"[]}\n"}}"#,
            r#"{"type":"step_finish","timestamp":7,"sessionID":"s","part":{"cost":0.02,"tokens":{"input":10,"output":2}}}"#,
            r#"{"type":"step_finish","timestamp":8,"sessionID":"s","part":{"tokens":"odd"}}"#,
        ]
        .join("\n");
        let r = agent(CliFlavour::OpenCode, None, ok(&stream)).complete_json("s", "u").unwrap();
        assert_eq!(r.content.as_deref(), Some("{\"findings\": []}"));
        assert_eq!(r.usage, Some(TokenUsage { prompt_tokens: 160, completion_tokens: 27 }));
        assert!((r.cost_usd.unwrap() - 0.03).abs() < 1e-12);
        // Only reasoning: no text, and no usage reported.
        let r = agent(CliFlavour::OpenCode, None, ok(r#"{"type":"reasoning","part":{"text":"hm"}}"#)).complete_json("s", "u").unwrap();
        assert_eq!((r.content, r.usage, r.cost_usd), (None, None, None));
    }

    #[test]
    fn opencodes_error_event_and_a_failed_run_are_sentences() {
        let out = ProgramOutput {
            stdout: r#"{"type":"text","part":{"text":"partial"}}
{"type":"error","timestamp":1,"sessionID":"s","error":{"type":"ProviderAuthError","message":"No credentials for provider anthropic"}}"#
                .into(),
            stderr: String::new(),
            code: Some(1),
        };
        let e = agent(CliFlavour::OpenCode, None, Ok(out)).complete_json("s", "u").unwrap_err().to_string();
        assert_eq!(e, "`opencode` failed (exit code 1): No credentials for provider anthropic");
        let out = ProgramOutput { stdout: String::new(), stderr: String::new(), code: Some(1) };
        let e = agent(CliFlavour::OpenCode, None, Ok(out)).complete_json("s", "u").unwrap_err().to_string();
        assert!(e.contains("is it logged in"), "{e}");
    }

    #[test]
    fn a_missing_program_and_a_timeout_are_sentences() {
        let e = agent(CliFlavour::OpenCode, None, Err(ProgramFailure::NotFound)).complete_json("s", "u").unwrap_err().to_string();
        assert_eq!(e, "`opencode` was not found on the PATH of the server's machine: install it and log in there");
        let e = agent(CliFlavour::ClaudeCode, None, Err(ProgramFailure::TimedOut(String::new()))).complete_json("s", "u").unwrap_err().to_string();
        assert_eq!(e, "`claude` gave no answer within 600 s and was stopped");
        // Output that could not be read completely is a failure, never a
        // reply cut short.
        let e = agent(CliFlavour::OpenCode, None, Err(ProgramFailure::OutputIncomplete("reading its standard output failed: broken".into()))).complete_json("s", "u").unwrap_err().to_string();
        assert_eq!(e, "`opencode` ended, but its output could not be read completely, so its reply is not used: reading its standard output failed: broken");
        // An empty reply is a reply with no text, which complete_parsed asks again.
        let chat = agent(CliFlavour::OpenCode, None, ok(""));
        let mut usage = ChatUsage::default();
        assert!(complete_parsed(&chat, "s", "u", "test", json_object, &mut usage).is_err());
        assert_eq!((usage.calls, usage.calls_without_usage, usage.failed_calls), (3, 3, 0));
    }

    #[test]
    fn the_provider_is_chosen_by_name_and_only_the_api_has_a_default_model() {
        assert_eq!("claude-cli".parse::<Provider>(), Ok(Provider::ClaudeCli));
        assert_eq!("opencode-cli".parse::<Provider>(), Ok(Provider::OpenCodeCli));
        assert!("claude".parse::<Provider>().unwrap_err().contains("api, claude-cli, opencode-cli"));
        assert_eq!(Provider::from_stored("api"), StoredProvider::Known(Provider::Api));
        assert_eq!(Provider::from_stored("opencode-cli"), StoredProvider::Known(Provider::OpenCodeCli));
        // An unknown or empty stored name is never read as the paid API.
        assert_eq!(Provider::from_stored("something new"), StoredProvider::Unknown("something new".into()));
        assert_eq!(Provider::from_stored(""), StoredProvider::Unknown(String::new()));
        // A flag or the environment still refuses an unknown name.
        assert!("".parse::<Provider>().unwrap_err().contains("api, claude-cli, opencode-cli"));
        assert_eq!(Provider::Api.model(None), DEFAULT_API_MODEL);
        assert_eq!(Provider::ClaudeCli.model(None), "opus");
        assert_eq!(Provider::OpenCodeCli.model(None), "");
        assert_eq!(Provider::ClaudeCli.model(Some(" opus ")), "opus");
        assert_eq!(Provider::Api.route(), Route::Api);
        assert_eq!(Provider::ClaudeCli.route(), Route::Login(CliFlavour::ClaudeCode));
        assert_eq!(Provider::OpenCodeCli.route(), Route::Login(CliFlavour::OpenCode));
        let chat = CliChat::new(CliFlavour::OpenCode, &CliSettings { opencode_agent: Some("review".into()), ..CliSettings::default() }, "");
        assert_eq!((chat.program.as_str(), chat.model.as_deref(), chat.agent.as_deref()), ("opencode", None, Some("review")));
        let chat = CliChat::new(CliFlavour::ClaudeCode, &CliSettings::new("/opt/claude".into(), "oc".into(), Some(" ".into()), 30, None), " opus ");
        assert_eq!((chat.program.as_str(), chat.model.as_deref(), chat.agent, chat.timeout), ("/opt/claude", Some("opus"), None, Duration::from_secs(30)));
        assert_eq!(chat.effort.as_deref(), Some("medium"));
        assert!(Provider::ClaudeCli.describe("").contains("Claude Code login") && Provider::Api.describe("m").contains("paid per call"));
    }

    #[test]
    fn the_cli_settings_are_built_in_one_place_and_the_timeout_is_at_least_a_second() {
        let s = CliSettings::new("c".into(), "o".into(), Some("review".into()), 0, Some(" HIGH ".into()));
        assert_eq!(s, CliSettings { claude_bin: "c".into(), opencode_bin: "o".into(), opencode_agent: Some("review".into()), timeout: Duration::from_secs(1), effort: Some("high".into()), on_limits: None, limits_known: None });
        assert_eq!(CliSettings::new("claude".into(), "opencode".into(), None, DEFAULT_CLI_TIMEOUT_SECS, None), CliSettings::default());
        // Claude Code thinks at medium unless set; `default` passes no flag; OpenCode never gets one.
        assert_eq!(CliSettings::default().effort_for(CliFlavour::ClaudeCode).as_deref(), Some("medium"));
        assert_eq!(s.effort_for(CliFlavour::ClaudeCode).as_deref(), Some("high"));
        assert_eq!(s.effort_for(CliFlavour::OpenCode), None);
        let none = CliSettings { effort: Some("default".into()), ..CliSettings::default() };
        assert_eq!(none.effort_for(CliFlavour::ClaudeCode), None);
        assert_eq!(parse_cli_effort(" XHigh"), Ok("xhigh".to_string()));
        assert!(parse_cli_effort("extreme").unwrap_err().contains("low, medium, high, xhigh, max, default"));
    }

    // The runner itself, with harmless programs (never a model). They need
    // a Unix machine with these programs; without one they are skipped.

    /// Whether `program` is on the PATH; says so when it is not.
    #[cfg(unix)]
    fn have(programs: &[&str]) -> bool {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let missing: Vec<&str> = programs.iter().copied().filter(|p| !std::env::split_paths(&path).any(|d| d.join(p).is_file())).collect();
        if !missing.is_empty() {
            eprintln!("skipped: {} not found on the PATH", missing.join(", "));
        }
        missing.is_empty()
    }

    #[cfg(unix)]
    #[test]
    fn the_runner_pipes_stdin_and_runs_in_the_folder_given() {
        if !have(&["cat", "pwd", "ls"]) {
            return;
        }
        let dir = EmptyDir::new().unwrap();
        let path = dir.path().to_path_buf();
        assert!(path.is_dir() && std::fs::read_dir(&path).unwrap().next().is_none());
        let run = |program: &str, args: &[String], stdin: &str| SystemPrograms::default().run(&ProgramRun { program, args, stdin, dir: &path, env: &[], timeout: Duration::from_secs(20), stop: None });
        let text = "a prompt\nof two lines, \"quoted\" and $(not run)\n".repeat(5000);
        let out = run("cat", &[], &text).unwrap();
        assert_eq!((out.stdout.as_str(), out.code), (text.as_str(), Some(0)));
        let out = run("pwd", &[], "").unwrap();
        assert_eq!(std::fs::canonicalize(out.stdout.trim()).unwrap(), std::fs::canonicalize(&path).unwrap());
        let out = run("ls", &["/no/such/folder/here".to_string()], "").unwrap();
        assert!(out.code.is_some_and(|c| c != 0) && !out.stderr.is_empty());
        assert_eq!(run("no-such-program-for-the-reviewer", &[], ""), Err(ProgramFailure::NotFound));
        drop(dir);
        assert!(!path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn the_agents_folder_is_open_to_its_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = EmptyDir::new().unwrap();
        assert_eq!(std::fs::metadata(dir.path()).unwrap().permissions().mode() & 0o777, 0o700);
    }

    #[cfg(unix)]
    #[test]
    fn the_runner_stops_a_program_that_runs_too_long() {
        if !have(&["sleep"]) {
            return;
        }
        let dir = EmptyDir::new().unwrap();
        let started = Instant::now();
        let got = SystemPrograms::default().run(&ProgramRun { program: "sleep", args: &["30".to_string()], stdin: "", dir: dir.path(), env: &[], timeout: Duration::from_millis(300), stop: None });
        assert_eq!(got, Err(ProgramFailure::TimedOut(String::new())));
        assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
    }

    /// Whether a process is there and not only waiting to be reaped.
    #[cfg(target_os = "linux")]
    fn runs(pid: &str) -> bool {
        std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| !s.rsplit(')').next().unwrap_or("").trim_start().starts_with('Z'))
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_call_given_up_stops_the_agent_and_what_it_started_and_its_usage_is_not_known() {
        if !have(&["sh", "sleep"]) {
            return;
        }
        // An agent that reports the limits, starts another process and never answers.
        let kept = EmptyDir::new().unwrap();
        let (pids, script) = (kept.path().join("pids"), kept.path().join("agent"));
        std::fs::write(&script, format!("printf '%s' '{1}'\nsleep 60 &\necho $$ $! > {0}.new\nmv {0}.new {0}\nwait\n", pids.display(), RECORDED.lines().find(|l| l.contains("rate_limit_event")).unwrap())).unwrap();
        /// Runs the script in the agent's place.
        struct Script(PathBuf);
        impl RunProgram for Script {
            fn run(&self, run: &ProgramRun) -> Result<ProgramOutput, ProgramFailure> {
                SystemPrograms::default().run(&ProgramRun { program: "sh", args: &[self.0.display().to_string()], ..run.clone() })
            }
        }
        let read = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let into = read.clone();
        let on_limits = Some(LimitsSink(std::sync::Arc::new(move |r: limits::Reading, _, model: Option<&str>| into.lock().unwrap().push((r.windows.len(), model.map(str::to_owned))))));
        let chat = CliChat { runner: Box::new(Script(script)), on_limits, model: Some("haiku".into()), ..agent(CliFlavour::ClaudeCode, None, ok("")) };
        let (stop, mut usage) = (Stop::default(), ChatUsage::default());
        let took = std::thread::scope(|s| {
            let call = s.spawn(|| complete_parsed_within(3, Some(&stop), &chat, "s", "u", "summary", |_| Ok(()), &mut usage));
            let until = Instant::now() + Duration::from_secs(20);
            while !pids.exists() {
                assert!(Instant::now() < until && !call.is_finished(), "the agent did not start");
                std::thread::sleep(Duration::from_millis(10));
            }
            let at = Instant::now();
            stop.set();
            assert!(call.join().unwrap().unwrap_err().is::<GivenUp>());
            at.elapsed()
        });
        assert!(took < Duration::from_secs(5), "{took:?}");
        // The reading that came before it was given up counts, with the model asked.
        assert_eq!(*read.lock().unwrap(), [(1, Some("haiku".to_string()))]);
        let pids = std::fs::read_to_string(&pids).unwrap();
        assert_eq!(pids.split_whitespace().count(), 2);
        let until = Instant::now() + Duration::from_secs(5);
        while pids.split_whitespace().any(runs) {
            assert!(Instant::now() < until, "still running: {pids}");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!((usage.given_up, usage.calls, usage.failed_calls, usage.retries), (1, 0, 0, 0));
    }

    #[test]
    fn once_stopped_no_attempt_starts_and_an_error_of_its_own_is_not_a_call_given_up() {
        /// Is stopped while its call runs, which then ends by itself.
        struct Ends {
            stop: Stop,
            reply: Option<&'static str>,
            asked: AtomicU64,
        }
        impl ChatModel for Ends {
            fn complete_json(&self, _: &str, _: &str) -> Result<ChatReply> {
                self.asked.fetch_add(1, Ordering::SeqCst);
                self.stop.set();
                let content = self.reply.ok_or_else(|| anyhow!("HTTP 401"))?;
                Ok(ChatReply { content: Some(content.into()), usage: Some(TokenUsage { prompt_tokens: 5, completion_tokens: 1 }), cost_usd: None })
            }
        }
        let ask = |llm: &dyn ChatModel, stop: &Stop| {
            let mut usage = ChatUsage::default();
            let e = complete_parsed_within(3, Some(stop), llm, "s", "u", "summary", |_| -> Result<()> { bail!("not usable") }, &mut usage).unwrap_err();
            (e, usage)
        };
        // An unrelated error, and a reply that cannot be used: neither is
        // asked again, neither is counted as given up.
        for (reply, says, counts) in [(None, "HTTP 401", (0, 1, 0)), (Some("x"), "not usable", (1, 0, 1))] {
            let stop = Stop::default();
            let llm = Ends { stop: stop.clone(), reply, asked: AtomicU64::new(0) };
            let (e, u) = ask(&llm, &stop);
            assert_eq!((e.to_string().as_str(), llm.asked.load(Ordering::SeqCst)), (says, 1));
            assert_eq!((u.calls, u.failed_calls, u.unusable_replies), counts);
            assert_eq!((u.given_up, u.retries), (0, 0));
            // Stopped before the first: nothing is asked at all.
            let (e, u) = ask(&llm, &stop);
            assert_eq!((e.downcast_ref(), llm.asked.load(Ordering::SeqCst)), (Some(&GivenUp { started: false }), 1));
            assert_eq!(u, ChatUsage::default());
        }
        // Nor does either real model start anything by itself.
        let stop = Stop::default();
        stop.set();
        let (cli, seen) = recording(CliFlavour::ClaudeCode, None, ok(""));
        assert_eq!(cli.complete_json_unless("s", "u", &stop).unwrap_err().downcast_ref(), Some(&GivenUp { started: false }));
        assert!(seen.lock().unwrap().is_empty());
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let api = OpenAiCompatChat { base_url: format!("http://{}/v1", listener.local_addr().unwrap()), api_key: "k".into(), model: "m".into(), effort: Some("low".into()) };
        assert_eq!(api.complete_json_unless("s", "u", &stop).unwrap_err().downcast_ref(), Some(&GivenUp { started: false }));
        assert_eq!(listener.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
    }

    #[test]
    fn a_call_to_an_api_given_up_closes_its_connection_and_one_that_answers_is_read_the_same() {
        use std::io::Read;
        // Takes the request and never answers.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        let (stop, mut usage) = (Stop::default(), ChatUsage::default());
        let chat = OpenAiCompatChat { base_url: base, api_key: "k".into(), model: "m".into(), effort: None };
        std::thread::scope(|s| {
            let call = s.spawn(|| complete_parsed_within(3, Some(&stop), &chat, "s", "u", "summary", |_| Ok(()), &mut usage));
            let (mut conn, _) = listener.accept().unwrap();
            conn.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            let mut buf = [0u8; 4096];
            assert!(conn.read(&mut buf).unwrap() > 0);
            stop.set();
            assert_eq!(call.join().unwrap().unwrap_err().to_string(), "given up before it answered");
            // Closed: the end or a reset is reached, not the read's timeout.
            loop {
                match conn.read(&mut buf) {
                    Ok(0) => break,
                    Ok(_) => {}
                    Err(e) => {
                        assert_eq!(e.kind(), std::io::ErrorKind::ConnectionReset, "{e}");
                        break;
                    }
                }
            }
        });
        assert_eq!((usage.given_up, usage.calls, usage.failed_calls, usage.retries), (1, 0, 0, 0));
        let (url, seen) = serve_once("200 OK", r#"{"choices":[{"message":{"content":"{}"}}],"usage":{"prompt_tokens":7,"completion_tokens":1}}"#);
        let chat = OpenAiCompatChat { base_url: url.trim_end_matches("/v3/autotrust/v1/decide").to_string() + "/v1", ..chat };
        assert_eq!(chat.complete_json_unless("s", "u", &Stop::default()).unwrap().usage.unwrap().prompt_tokens, 7);
        assert!(seen.join().unwrap().to_ascii_lowercase().contains("authorization: bearer k"));
    }

    #[cfg(unix)]
    #[test]
    fn output_held_open_by_what_the_program_left_running_is_an_error_not_a_short_reply() {
        if !have(&["sh", "sleep"]) {
            return;
        }
        let dir = EmptyDir::new().unwrap();
        let started = Instant::now();
        let runner = SystemPrograms { grace: Duration::from_millis(200) };
        let args = ["-c".to_string(), "sleep 5 & echo hi".to_string()];
        let got = runner.run(&ProgramRun { program: "sh", args: &args, stdin: "", dir: dir.path(), env: &[], timeout: Duration::from_secs(20), stop: None });
        match got {
            Err(ProgramFailure::OutputIncomplete(e)) => assert!(e.contains("still open 200 ms after it ended"), "{e}"),
            other => panic!("expected OutputIncomplete, got {other:?}"),
        }
        // Not held for the grandchild's five seconds; it is stopped with its group.
        assert!(started.elapsed() < Duration::from_secs(3), "{:?}", started.elapsed());
        // A program that leaves nothing behind is read in full.
        let args = ["-c".to_string(), "echo hi".to_string()];
        let out = runner.run(&ProgramRun { program: "sh", args: &args, stdin: "", dir: dir.path(), env: &[], timeout: Duration::from_secs(20), stop: None }).unwrap();
        assert_eq!(out.stdout, "hi\n");
    }

    // The decision endpoint's shapes, as the marketing harness tests them
    // (adapted: text only, the model from the settings).

    #[test]
    fn decision_replies_must_answer_the_options_asked() {
        let opts = vec!["x".to_string(), "y".to_string()];
        let ok = r#"{"options":["x","y"],"probabilities":[0.25,0.75],"choice":"y","usage":{"prompt_tokens":49}}"#;
        let d = read_decision(ok, &opts);
        assert_eq!((d.probabilities, d.prompt_tokens, d.thought, d.reasoning), (Ok(vec![0.25, 0.75]), Some(49), false, None));
        let no_usage = r#"{"options":["x","y"],"probabilities":[0.25,0.75]}"#;
        assert_eq!(read_decision(no_usage, &opts).prompt_tokens, None);
        for bad in [
            r#"{"options":["y","x"],"probabilities":[0.25,0.75]}"#,
            r#"{"options":["x","y"],"probabilities":[1.0]}"#,
            r#"{"options":["x","y"],"probabilities":[-0.5,1.5]}"#,
            r#"{"code":400,"reason":"INVALID_REQUEST_BODY"}"#,
            "",
        ] {
            assert!(read_decision(bad, &opts).probabilities.is_err(), "{bad} was accepted");
        }
        // A reply that does not answer the options still says what it used.
        let wrong = r#"{"options":["y","x"],"probabilities":[0.25,0.75],"usage":{"prompt_tokens":40}}"#;
        assert_eq!(read_decision(wrong, &opts).prompt_tokens, Some(40));
    }

    #[test]
    fn each_kind_of_question_is_asked_as_the_endpoint_names_it() {
        let c = [Part::Text("a".into())];
        let b = decide_body("m/x", &c, "Q?", &Ask::YesNo, None).unwrap();
        assert_eq!((b["kind"].as_str(), b.get("options"), b.get("thinking")), (Some("noul"), None, None));
        assert_eq!((b["model"].as_str(), b["state"].clone(), b["question"].as_str()), (Some("m/x"), json!(["a"]), Some("Q?")));
        let b = decide_body("m/x", &c, "Q?", &Ask::Score, None).unwrap();
        assert_eq!(b["kind"], "score");
        let b = decide_body("m/x", &c, "Q?", &Ask::Choice(vec!["x".into(), "y".into()]), None).unwrap();
        assert_eq!((b["kind"].as_str(), b["options"].clone()), (Some("choice"), json!(["x", "y"])));
        let b = decide_body("m/x", &c, "Q?", &Ask::YesNo, Some(Thinking { below: 0.8 })).unwrap();
        assert_eq!(
            (b["thinking"].clone(), b["threshold"].clone(), b["return_reasoning"].clone(), b["reasoning_effort"].clone(), b["think_budget"].clone()),
            (json!("auto"), json!(0.8), json!(true), json!("low"), json!(1024))
        );
        // The endpoint refuses thinking about a score.
        assert!(decide_body("m/x", &c, "Q?", &Ask::Score, Some(Thinking { below: 0.8 })).is_err());
        assert_eq!(Ask::YesNo.options(), vec!["false", "true"]);
        assert_eq!(Ask::Score.options().len(), 6);
    }

    #[test]
    fn a_reply_that_thought_carries_its_reasoning_and_tokens() {
        let opts = Ask::YesNo.options();
        let thought = r#"{"options":["false","true"],"probabilities":[0.2,0.8],"num_model_requests":2,
            "usage":{"prompt_tokens":2033,"completion_tokens":327},
            "thinking":{"mode":"auto","used":true,"reasoning":"  The query is built from input.  "}}"#;
        let d = read_decision(thought, &opts);
        assert_eq!(d.probabilities, Ok(vec![0.2, 0.8]));
        assert_eq!((d.prompt_tokens, d.completion_tokens, d.thought), (Some(2033), Some(327), true));
        assert_eq!(d.reasoning.as_deref(), Some("The query is built from input."));
        // As the real endpoint answered on 2026-12-21, thinking asked for and not used.
        let plain = r#"{"kind":"noul","effective_kind":"noul","options":["false","true"],"probabilities":[0.0047,0.9953],"choice_index":1,"choice":"true","usage":{"prompt_tokens":70,"completion_tokens":1,"total_tokens":71},"num_model_requests":1,"thinking":{"mode":"auto","threshold":0.7,"used":false}}"#;
        let d = read_decision(plain, &opts);
        assert_eq!((d.thought, d.reasoning, d.completion_tokens, d.prompt_tokens), (false, None, Some(1), Some(70)));
        // A score reply must have the six scores in order.
        assert!(read_decision(plain, &Ask::Score.options()).probabilities.is_err());
    }

    #[test]
    fn novitas_address_is_recognised_by_its_host() {
        assert!(is_novita("https://api.novita.ai/openai/v1"));
        assert!(is_novita("https://API.novita.ai:443/v3"));
        assert!(!is_novita("https://openrouter.ai/api/v1"));
        assert!(!is_novita("https://api.novita.ai.evil.example/v1"));
        assert!(!is_novita("http://127.0.0.1:9/openai"));
        assert!(!is_novita(""));
        assert_eq!(host_of("https://user@Example.com:8443/a?b"), "example.com");
        assert_eq!(host_of("http://127.0.0.1:9/decide"), "127.0.0.1");
    }

    /// Serves one HTTP request on 127.0.0.1 with the status and body given,
    /// and hands back the request as received (head and body).
    fn serve_once(status: &'static str, body: &'static str) -> (String, std::thread::JoinHandle<String>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v3/autotrust/v1/decide", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            let mut got = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                let n = conn.read(&mut buf).unwrap();
                got.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&got).to_string();
                if let Some(end) = text.find("\r\n\r\n") {
                    let len = text[..end].lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap())).unwrap_or(0);
                    if got.len() >= end + 4 + len {
                        break;
                    }
                }
                if n == 0 {
                    break;
                }
            }
            let reply = format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            conn.write_all(reply.as_bytes()).unwrap();
            String::from_utf8_lossy(&got).to_string()
        });
        (url, handle)
    }

    #[test]
    fn without_a_key_nothing_is_sent_and_default_effort_is_never_sent() {
        // A listener nobody may reach: no key, no connection at all.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        let chat = OpenAiCompatChat { base_url: base.clone(), api_key: String::new(), model: "m".into(), effort: None };
        assert!(chat.complete_json("s", "u").unwrap_err().to_string().contains("nothing was sent"));
        assert_eq!(chat.token_prices(), None);
        let decide = NovitaClassifier { url: base, api_key: " ".into(), model: "d".into() };
        assert!(decide.decide(&[Part::Text("x".into())], "q", &Ask::YesNo, None).unwrap_err().to_string().contains("nothing was sent"));
        assert_eq!(listener.accept().map(|_| ()).unwrap_err().kind(), std::io::ErrorKind::WouldBlock, "no connection was made");
        // `default` is never sent as a reasoning effort.
        let (url, seen) = serve_once("200 OK", r#"{"choices":[{"message":{"content":"{}"}}],"usage":{"prompt_tokens":1,"completion_tokens":1}}"#);
        let base = url.trim_end_matches("/v3/autotrust/v1/decide").to_string() + "/v1";
        let chat = OpenAiCompatChat { base_url: base, api_key: "k".into(), model: "m".into(), effort: Some("default".into()) };
        chat.complete_json("s", "u").unwrap();
        let req = seen.join().unwrap();
        assert!(!req.contains("reasoning_effort") && req.to_ascii_lowercase().contains("authorization: bearer k"), "{req}");
    }

    fn classifier_at(url: String) -> NovitaClassifier {
        NovitaClassifier { url, api_key: "k-test".into(), model: "autotrust/jev-27b-vl".into() }
    }

    #[test]
    fn the_decision_endpoint_is_asked_as_built_and_its_reasoning_comes_back() {
        let reply = r#"{"options":["false","true"],"probabilities":[0.45,0.55],"num_model_requests":2,"usage":{"prompt_tokens":3300,"completion_tokens":400},"thinking":{"mode":"auto","used":true,"reasoning":"It depends on the caller."}}"#;
        let (url, seen) = serve_once("200 OK", reply);
        let d = classifier_at(url).decide(&[Part::Text("shown".into())], "Q?", &Ask::YesNo, Some(Thinking { below: 0.7 })).unwrap();
        assert_eq!((d.probabilities, d.prompt_tokens, d.completion_tokens, d.thought), (Ok(vec![0.45, 0.55]), Some(3300), Some(400), true));
        assert_eq!(d.reasoning.as_deref(), Some("It depends on the caller."));
        let request = seen.join().unwrap();
        assert!(request.starts_with("POST /v3/autotrust/v1/decide "), "{request}");
        assert!(request.to_ascii_lowercase().contains("authorization: bearer k-test"));
        let body: serde_json::Value = serde_json::from_str(&request[request.find("\r\n\r\n").unwrap() + 4..]).unwrap();
        assert_eq!(body, json!({"model": "autotrust/jev-27b-vl", "kind": "noul", "state": ["shown"], "question": "Q?", "thinking": "auto", "threshold": 0.7, "reasoning_effort": "low", "think_budget": 1024, "return_reasoning": true}));
    }

    #[test]
    fn a_decision_endpoint_that_fails_or_answers_other_options_says_so() {
        // An HTTP error: no reply, an error with the status.
        let (url, seen) = serve_once("500 Internal Server Error", r#"{"code":500,"reason":"busy"}"#);
        let e = classifier_at(url).decide(&[Part::Text("a".into())], "Q?", &Ask::YesNo, None).unwrap_err();
        assert!(format!("{e:#}").contains("decision request failed (500 Internal Server Error)"), "{e:#}");
        seen.join().unwrap();
        // A reply for other options: a reply (it may be billed), unusable.
        let (url, seen) = serve_once("200 OK", r#"{"options":["true","false"],"probabilities":[0.9,0.1],"usage":{"prompt_tokens":70}}"#);
        let d = classifier_at(url).decide(&[Part::Text("a".into())], "Q?", &Ask::YesNo, None).unwrap();
        assert!(d.probabilities.unwrap_err().to_string().contains("does not match the options asked"));
        assert_eq!(d.prompt_tokens, Some(70));
        seen.join().unwrap();
        // Nobody there: an error that names the endpoint.
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let e = classifier_at(format!("http://{closed}/decide")).decide(&[Part::Text("a".into())], "Q?", &Ask::YesNo, None).unwrap_err();
        assert!(format!("{e:#}").contains("calling the decision endpoint"), "{e:#}");
        // Thinking about a score is refused before anything is sent.
        assert!(classifier_at(format!("http://{closed}/decide")).decide(&[], "Q?", &Ask::Score, Some(Thinking { below: 0.7 })).is_err());
    }

    #[test]
    fn what_a_failed_call_used_is_known_where_it_can_be() {
        let chat = |url: String| OpenAiCompatChat { base_url: url.trim_end_matches("/v3/autotrust/v1/decide").into(), api_key: "k".into(), model: "m".into(), effort: Some("none".into()) };
        // Refused outright, failed after it was sent, never connected, no key.
        for (status, used) in [("401 Unauthorized", Spent::Nothing), ("429 Too Many Requests", Spent::Nothing), ("408 Request Timeout", Spent::Unknown), ("500 Internal Server Error", Spent::Unknown)] {
            let (url, seen) = serve_once(status, "{}");
            assert_eq!(spent(&chat(url).complete_json("s", "u").unwrap_err()), used, "{status}");
            seen.join().unwrap();
            let (url, seen) = serve_once(status, "{}");
            assert_eq!(spent(&classifier_at(url).decide(&[Part::Text("a".into())], "Q?", &Ask::YesNo, None).unwrap_err()), used, "{status}");
            seen.join().unwrap();
        }
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        assert_eq!(spent(&chat(format!("http://{closed}")).complete_json("s", "u").unwrap_err()), Spent::Nothing);
        assert_eq!(spent(&OpenAiCompatChat { api_key: String::new(), ..chat(String::new()) }.complete_json("s", "u").unwrap_err()), Spent::Nothing);
        // An agent: what its failed answer says; a refusal for a limit; no program; a time-out.
        let cli = |answer| spent(&recording(CliFlavour::ClaudeCode, None, answer).0.complete_json("s", "u").unwrap_err());
        let said = |usage: &str, before: &str| ok(&format!(r#"{before}{{"type":"result","is_error":true,"result":"no"{usage}}}"#));
        let limit = "{\"type\":\"rate_limit_event\",\"rate_limit_info\":{\"status\":\"rejected\",\"rateLimitType\":\"five_hour\"}}\n";
        assert_eq!(cli(said(r#","usage":{"input_tokens":2,"cache_read_input_tokens":700,"output_tokens":9}"#, "")), Spent::Tokens(TokenUsage { prompt_tokens: 702, completion_tokens: 9 }));
        assert_eq!((cli(said("", "")), cli(said("", limit))), (Spent::Unknown, Spent::Nothing));
        assert_eq!((cli(Err(ProgramFailure::NotFound)), cli(Err(ProgramFailure::TimedOut(String::new())))), (Spent::Nothing, Spent::Unknown));
        assert_eq!(cli(Err(ProgramFailure::NotStarted("could not start it".into()))), Spent::Nothing);
    }
}
