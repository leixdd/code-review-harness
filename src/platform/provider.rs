//! The model traits and the models behind them. Every AI call in the
//! crate goes through `ChatModel`; nothing outside this file names a
//! provider or a model, so a local model is a new implementation here and
//! another OpenAI-compatible server is a `--llm-url` and `--model` change.
//!
//! Two kinds of model: `OpenAiCompatChat`, an OpenAI-compatible API paid
//! per call, and `CliChat`, a command-line coding agent (Claude Code or
//! OpenCode) run in headless mode on the machine's own login.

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
                usage.add_reported_cost(reply.cost_usd);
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

    /// The provider a stored name stands for; anything unknown is the API,
    /// as stored usage from before there was a choice is.
    pub fn from_name(name: &str) -> Provider {
        name.parse().unwrap_or_default()
    }

    /// The command-line agent's name, for a provider that is one.
    pub fn tool(self) -> Option<&'static str> {
        match self {
            Provider::Api => None,
            Provider::ClaudeCli => Some("Claude Code"),
            Provider::OpenCodeCli => Some("OpenCode"),
        }
    }

    /// The model to ask for: the one given, else the API's default. A
    /// command-line agent with none given uses its own default (empty).
    pub fn model(self, given: Option<&str>) -> String {
        match given.map(str::trim).filter(|m| !m.is_empty()) {
            Some(m) => m.to_string(),
            None if self == Provider::Api => DEFAULT_API_MODEL.to_string(),
            None => String::new(),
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
}

/// Seconds one command-line call may take by default.
pub const DEFAULT_CLI_TIMEOUT_SECS: u64 = 600;

impl Default for CliSettings {
    fn default() -> CliSettings {
        CliSettings { claude_bin: "claude".into(), opencode_bin: "opencode".into(), opencode_agent: None, timeout: Duration::from_secs(DEFAULT_CLI_TIMEOUT_SECS) }
    }
}

/// One run of a program: arguments as a list (never a shell), the text
/// for its standard input, its working folder, extra environment variables
/// and how long it may take.
#[derive(Debug, Clone, PartialEq)]
pub struct ProgramRun<'a> {
    pub program: &'a str,
    pub args: &'a [String],
    pub stdin: &'a str,
    pub dir: &'a Path,
    pub env: &'a [(String, String)],
    pub timeout: Duration,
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
    TimedOut,
    Other(String),
}

/// Runs a program. The seam the tests use: they never start a real agent.
pub trait RunProgram: Send + Sync {
    fn run(&self, run: &ProgramRun) -> Result<ProgramOutput, ProgramFailure>;
}

/// Runs programs on this machine. The child is put in its own process
/// group, so a timeout stops whatever it started as well.
pub struct SystemPrograms;

impl RunProgram for SystemPrograms {
    fn run(&self, run: &ProgramRun) -> Result<ProgramOutput, ProgramFailure> {
        use std::io::{Read, Write};
        use std::process::{Command, Stdio};
        use std::sync::{mpsc, Arc, Mutex};

        let mut cmd = Command::new(run.program);
        cmd.args(run.args).current_dir(run.dir).envs(run.env.iter().map(|(k, v)| (k, v))).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(ProgramFailure::NotFound),
            Err(e) => return Err(ProgramFailure::Other(format!("could not start it: {e}"))),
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
        // briefly once the program has ended.
        let (done_tx, done_rx) = mpsc::channel::<()>();
        let read_into = |stream: Option<Box<dyn Read + Send>>| {
            let buffer = Arc::new(Mutex::new(Vec::new()));
            if let Some(mut stream) = stream {
                let (buffer, done) = (buffer.clone(), done_tx.clone());
                std::thread::spawn(move || {
                    let mut chunk = [0u8; 8192];
                    while let Ok(n) = stream.read(&mut chunk) {
                        if n == 0 {
                            break;
                        }
                        buffer.lock().unwrap_or_else(|p| p.into_inner()).extend_from_slice(&chunk[..n]);
                    }
                    let _ = done.send(());
                });
            } else {
                let _ = done_tx.send(());
            }
            buffer
        };
        let stdout = read_into(child.stdout.take().map(|s| Box::new(s) as Box<dyn Read + Send>));
        let stderr = read_into(child.stderr.take().map(|s| Box::new(s) as Box<dyn Read + Send>));
        let deadline = Instant::now() + run.timeout;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if Instant::now() >= deadline => {
                    stop_group(&mut child);
                    return Err(ProgramFailure::TimedOut);
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(20)),
                Err(e) => {
                    stop_group(&mut child);
                    return Err(ProgramFailure::Other(format!("could not wait for it: {e}")));
                }
            }
        };
        let grace = Instant::now() + Duration::from_secs(2);
        for _ in 0..2 {
            if done_rx.recv_timeout(grace.saturating_duration_since(Instant::now())).is_err() {
                break;
            }
        }
        let text = |b: &Arc<Mutex<Vec<u8>>>| String::from_utf8_lossy(&b.lock().unwrap_or_else(|p| p.into_inner())).into_owned();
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
        std::fs::create_dir(&path).with_context(|| format!("creating the empty working folder {}", path.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700));
        }
        Ok(EmptyDir(path))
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
    /// `claude -p --output-format json`: one JSON result on stdout.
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
    pub timeout: Duration,
    pub runner: Box<dyn RunProgram>,
}

/// The characters of the program's error output kept in a failure.
const STDERR_KEPT: usize = 300;

impl CliChat {
    /// The agent for `provider`, run on this machine; `None` for the API.
    pub fn for_provider(provider: Provider, settings: &CliSettings, model: &str) -> Option<CliChat> {
        let (flavour, program) = match provider {
            Provider::Api => return None,
            Provider::ClaudeCli => (CliFlavour::ClaudeCode, settings.claude_bin.clone()),
            Provider::OpenCodeCli => (CliFlavour::OpenCode, settings.opencode_bin.clone()),
        };
        Some(CliChat {
            flavour,
            program,
            model: Some(model.trim()).filter(|m| !m.is_empty()).map(str::to_owned),
            agent: settings.opencode_agent.clone().filter(|a| !a.trim().is_empty()),
            timeout: settings.timeout,
            runner: Box::new(SystemPrograms),
        })
    }

    /// The arguments and the standard input for one call.
    pub fn command(&self, system: &str, user: &str) -> (Vec<String>, String) {
        let mut args: Vec<String> = Vec::new();
        let mut push = |a: &str| args.push(a.to_string());
        match self.flavour {
            CliFlavour::ClaudeCode => {
                // Print mode, one JSON result, no built-in tools, no MCP
                // servers from any config, nothing saved to resume. The
                // system prompt is the harness's own instructions; the
                // request (with the diff) goes on stdin.
                for a in ["-p", "--output-format", "json", "--tools", "", "--strict-mcp-config", "--no-session-persistence"] {
                    push(a);
                }
                // `=` keeps instructions that start with a dash a value.
                push(&format!("--system-prompt={system}"));
                if let Some(m) = &self.model {
                    push("--model");
                    push(m);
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

    fn failed(&self, code: Option<i32>, detail: &str) -> anyhow::Error {
        let detail: String = detail.trim().chars().take(STDERR_KEPT).collect();
        let how = code.map(|c| format!("exit code {c}")).unwrap_or_else(|| "stopped by a signal".into());
        let detail = if detail.is_empty() { "no error output; is it logged in on the server's machine?".to_string() } else { detail };
        anyhow!("`{}` failed ({how}): {detail}", self.program)
    }

    /// The reply in what the program wrote.
    pub fn read(&self, out: &ProgramOutput) -> Result<ChatReply> {
        match self.flavour {
            CliFlavour::ClaudeCode => self.read_claude(out),
            CliFlavour::OpenCode => self.read_opencode(out),
        }
    }

    /// Claude Code's one JSON result: `result` (the text), `is_error`,
    /// `usage` (input, cache and output tokens) and `total_cost_usd`.
    fn read_claude(&self, out: &ProgramOutput) -> Result<ChatReply> {
        let parsed: Option<serde_json::Value> = serde_json::from_str(out.stdout.trim())
            .ok()
            .or_else(|| out.stdout.lines().rev().find_map(|l| serde_json::from_str::<serde_json::Value>(l.trim()).ok().filter(|v| v.is_object())));
        let Some(v) = parsed.filter(|v| v.is_object()) else {
            if out.code != Some(0) {
                return Err(self.failed(out.code, &out.stderr));
            }
            let shown: String = out.stdout.trim().chars().take(STDERR_KEPT).collect();
            bail!("`{}` sent no JSON result: {shown}", self.program);
        };
        let subtype = v["subtype"].as_str().unwrap_or("");
        if v["is_error"].as_bool() == Some(true) || subtype.starts_with("error") {
            let message = v["result"].as_str().filter(|s| !s.trim().is_empty()).unwrap_or(if subtype.is_empty() { out.stderr.as_str() } else { subtype });
            return Err(self.failed(out.code, message));
        }
        if out.code != Some(0) {
            return Err(self.failed(out.code, &out.stderr));
        }
        let u = &v["usage"];
        let n = |k: &str| u[k].as_u64().unwrap_or(0);
        let usage = (u["input_tokens"].is_u64() || u["output_tokens"].is_u64()).then(|| TokenUsage {
            prompt_tokens: n("input_tokens") + n("cache_creation_input_tokens") + n("cache_read_input_tokens"),
            completion_tokens: n("output_tokens"),
        });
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
            return Err(self.failed(out.code, &message));
        }
        if out.code != Some(0) {
            return Err(self.failed(out.code, &out.stderr));
        }
        let content = Some(text.trim()).filter(|s| !s.is_empty()).map(str::to_owned);
        Ok(ChatReply { content, usage, cost_usd: cost })
    }
}

impl ChatModel for CliChat {
    fn complete_json(&self, system: &str, user: &str) -> Result<ChatReply> {
        let (args, stdin) = self.command(system, user);
        let dir = EmptyDir::new()?;
        let env = [("NO_COLOR".to_string(), "1".to_string())];
        let run = ProgramRun { program: &self.program, args: &args, stdin: &stdin, dir: dir.path(), env: &env, timeout: self.timeout };
        let out = match self.runner.run(&run) {
            Ok(out) => out,
            Err(ProgramFailure::NotFound) => bail!("`{}` was not found on the PATH of the server's machine: install it and log in there", self.program),
            Err(ProgramFailure::TimedOut) => bail!("`{}` gave no answer within {} s and was stopped", self.program, self.timeout.as_secs()),
            Err(ProgramFailure::Other(e)) => bail!("`{}` could not be run: {e}", self.program),
        };
        drop(dir);
        self.read(&out)
    }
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
        let reply = |t: Option<&str>| Ok(ChatReply { content: t.map(str::to_owned), usage: Some(TokenUsage { prompt_tokens: 10, completion_tokens: 2 }), cost_usd: None });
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
            timeout: Duration::from_secs(600),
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
        assert_eq!(args, ["-p", "--output-format", "json", "--tools", "", "--strict-mcp-config", "--no-session-persistence", "--system-prompt=- Be strict."]);
        assert_eq!(stdin, PROMPT);
        assert!(args.iter().all(|a| !a.contains("Review this diff")));
        // A fresh empty folder, removed afterwards.
        assert!(empty && !dir.exists(), "{}", dir.display());
        let (chat, seen) = recording(CliFlavour::ClaudeCode, Some("sonnet"), ok(r#"{"result":"{}"}"#));
        chat.complete_json("s", PROMPT).unwrap();
        assert!(seen.lock().unwrap()[0].1.ends_with(&["--model".to_string(), "sonnet".to_string()]));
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
        let e = agent(CliFlavour::ClaudeCode, None, Err(ProgramFailure::TimedOut)).complete_json("s", "u").unwrap_err().to_string();
        assert_eq!(e, "`claude` gave no answer within 600 s and was stopped");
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
        assert_eq!(Provider::from_name("something old"), Provider::Api);
        assert_eq!(Provider::Api.model(None), DEFAULT_API_MODEL);
        assert_eq!(Provider::ClaudeCli.model(None), "");
        assert_eq!(Provider::ClaudeCli.model(Some(" opus ")), "opus");
        assert!(CliChat::for_provider(Provider::Api, &CliSettings::default(), "m").is_none());
        let chat = CliChat::for_provider(Provider::OpenCodeCli, &CliSettings { opencode_agent: Some("review".into()), ..CliSettings::default() }, "").unwrap();
        assert_eq!((chat.program.as_str(), chat.model.as_deref(), chat.agent.as_deref()), ("opencode", None, Some("review")));
        assert!(Provider::ClaudeCli.describe("").contains("Claude Code login") && Provider::Api.describe("m").contains("paid per call"));
    }

    // The runner itself, with harmless programs (never a model).

    #[test]
    fn the_runner_pipes_stdin_and_runs_in_the_folder_given() {
        let dir = EmptyDir::new().unwrap();
        let path = dir.path().to_path_buf();
        assert!(path.is_dir() && std::fs::read_dir(&path).unwrap().next().is_none());
        let run = |program: &str, args: &[String], stdin: &str| SystemPrograms.run(&ProgramRun { program, args, stdin, dir: &path, env: &[], timeout: Duration::from_secs(20) });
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

    #[test]
    fn the_runner_stops_a_program_that_runs_too_long() {
        let dir = EmptyDir::new().unwrap();
        let started = Instant::now();
        let got = SystemPrograms.run(&ProgramRun { program: "sleep", args: &["30".to_string()], stdin: "", dir: dir.path(), env: &[], timeout: Duration::from_millis(300) });
        assert_eq!(got, Err(ProgramFailure::TimedOut));
        assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
    }
}
