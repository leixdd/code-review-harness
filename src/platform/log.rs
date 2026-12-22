//! The server's log: one small path for every line (decision 0044). A line
//! has a level, a time, a stable event name, a fixed message and fields; it
//! is written as readable text, or as one JSON object per line.
//!
//! What a line can hold is decided by the types here, not by care at each
//! call. The event, the message and every field name are `&'static str`.
//! A field is a number, an id, a fixed word, a checked repository name, or
//! an error's `Why`, which only this file can make: it holds sentences of
//! our own (`ours`), statuses and codes in full, and of anything else (a git
//! host's or a model's answer, a program's output, a text built elsewhere)
//! only what kind of failure it reads like, out of a list fixed here
//! (`KINDS`), and how long it was. What is left goes through the redaction handed over at the
//! start (`Setup::redact`: the secret scanner's), loses its control and
//! unseen characters, and is cut. So no code, prompt, answer, title or
//! comment is ever logged, and no value can begin a second line or field.
//!
//! A line never fails or holds up what it tells of: it goes to a thread of
//! its own through a bounded queue, is left out (and counted) when that is
//! full, and an error writing it is ignored. Only when that thread could
//! not start, and for a panic that ends the program, is a line written
//! where it is told.
//!
//! The pipeline and the tools also run in the CLI, which has no log: there
//! `say` prints the sentence for people instead, exactly as given.

use serde_json::Value;
use std::cell::Cell;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::Write as _;
use std::marker::PhantomData;
use std::net::IpAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Error,
    Warn,
    Info,
    Debug,
}

impl Level {
    fn name(self) -> &'static str {
        match self {
            Level::Error => "error",
            Level::Warn => "warn",
            Level::Info => "info",
            Level::Debug => "debug",
        }
    }
}

impl std::str::FromStr for Level {
    type Err = String;
    fn from_str(s: &str) -> Result<Level, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "error" => Ok(Level::Error),
            "warn" | "warning" => Ok(Level::Warn),
            "" | "info" => Ok(Level::Info),
            "debug" => Ok(Level::Debug),
            _ => Err("the log level is error, warn, info or debug".into()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Text,
    Json,
}

impl std::str::FromStr for Format {
    type Err = String;
    fn from_str(s: &str) -> Result<Format, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "" | "text" => Ok(Format::Text),
            "json" => Ok(Format::Json),
            _ => Err("the log format is text or json".into()),
        }
    }
}

/// Takes what looks like a secret out of some lines; how many it took.
pub type Redact = fn(&mut [String]) -> usize;
/// What may be said of an error type a higher layer owns; `None`: not its own.
pub type Describe = fn(&(dyn std::error::Error + 'static)) -> Option<String>;

/// How the server logs, and what it hands over from the layers above.
#[derive(Clone, Copy)]
pub struct Setup {
    pub level: Level,
    pub format: Format,
    pub redact: Redact,
    pub describe: Describe,
}

struct Logger {
    setup: Setup,
    to: SyncSender<Sent>,
}

enum Sent {
    Line(String),
    Flush(SyncSender<()>),
}

static LOGGER: OnceLock<Logger> = OnceLock::new();
static LEFT_OUT: AtomicU64 = AtomicU64::new(0);

/// Lines that may wait to be written; the next ones are left out.
const WAITING: usize = 4096;
/// The longest an error or a setting is in a line, in characters.
const TEXT_CHARS: usize = 300;

/// Starts the log, once; from then on `say` logs too, and a panic is a line
/// that says where, never with what text.
pub fn install(setup: Setup) {
    let mut first = false;
    let logger = LOGGER.get_or_init(|| {
        first = true;
        started(setup, |writing| std::thread::Builder::new().name(THREAD.into()).spawn(writing).map(|_| ()))
    });
    if !first {
        return;
    }
    std::panic::set_hook(Box::new(|info| {
        // Only a literal's text is ours: a built one may quote what was read.
        let said = info.payload().downcast_ref::<&'static str>().copied();
        let mut line = error("panic", "a task stopped unexpectedly");
        if let Some(at) = info.location() {
            line = line.text("at", format!("{}:{}", at.file(), at.line()));
        }
        let line = line.reason(said.unwrap_or("its text is not logged"));
        match std::thread::current().name() {
            // The program ends with this thread, and may do so before the
            // log's own has written: this line is written here. So is one
            // of the log's thread, which nothing reads after it.
            Some("main") => logger.last_words(line, FLUSH_WITHIN, &mut std::io::stderr()),
            Some(THREAD) => logger.last_words(line, Duration::ZERO, &mut std::io::stderr()),
            _ => line.write(),
        }
    }));
}

const THREAD: &str = "log";
/// The longest the end of the program waits for the lines before it.
const FLUSH_WITHIN: Duration = Duration::from_secs(2);

/// The log with its thread, which `spawn` starts. When it cannot, the queue
/// has no reader and each line is written where it is told (`Logger::send`).
fn started(setup: Setup, spawn: impl FnOnce(Box<dyn FnOnce() + Send>) -> std::io::Result<()>) -> Logger {
    let (to, from) = sync_channel(WAITING);
    let logger = Logger { setup, to };
    if let Err(e) = spawn(Box::new(move || write_all(from, setup, &mut std::io::stderr()))) {
        logger.send(error("log.no_thread", "the log's thread could not start: lines are written where they are told").reason(e), &mut std::io::stderr());
    }
    logger
}

impl Logger {
    /// Hands a line to the log's thread; `straight` takes it when there is none.
    fn send(&self, line: Line, straight: &mut dyn std::io::Write) {
        match self.to.try_send(Sent::Line(line.render(&self.setup, chrono::Utc::now()))) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                LEFT_OUT.fetch_add(1, Ordering::Relaxed);
            }
            Err(TrySendError::Disconnected(Sent::Line(line))) => {
                let _ = straight.write_all(line.as_bytes());
            }
            Err(TrySendError::Disconnected(Sent::Flush(_))) => {}
        }
    }

    /// Waits until the lines so far are written, also when the queue is
    /// full now, but no longer than `within`: whether they were.
    fn flush(&self, within: Duration) -> bool {
        let until = Instant::now() + within;
        let (done, wait) = sync_channel(1);
        let mut asked = Sent::Flush(done);
        loop {
            match self.to.try_send(asked) {
                Ok(()) => return wait.recv_timeout(until.saturating_duration_since(Instant::now())).is_ok(),
                Err(TrySendError::Full(back)) if Instant::now() < until => asked = back,
                Err(_) => return false,
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The last line of the program: after those before it, written here.
    fn last_words(&self, line: Line, within: Duration, out: &mut dyn std::io::Write) {
        self.flush(within);
        let _ = out.write_all(line.render(&self.setup, chrono::Utc::now()).as_bytes());
        let _ = out.flush();
    }
}

fn write_all(from: Receiver<Sent>, setup: Setup, out: &mut dyn std::io::Write) {
    while let Ok(sent) = from.recv() {
        let missed = LEFT_OUT.swap(0, Ordering::Relaxed);
        if missed > 0 {
            let line = warn("log.left_out", "lines were left out: the log was not read fast enough").count("lines", missed);
            let _ = out.write_all(line.render(&setup, chrono::Utc::now()).as_bytes());
        }
        match sent {
            Sent::Line(line) => {
                let _ = out.write_all(line.as_bytes());
            }
            Sent::Flush(done) => {
                let _ = out.flush();
                let _ = done.send(());
            }
        }
    }
}

/// Waits a moment for the lines so far, before the program ends.
pub fn flush() {
    if let Some(logger) = LOGGER.get() {
        logger.flush(FLUSH_WITHIN);
    }
}

thread_local! {
    static ABOUT: Cell<Option<Uuid>> = const { Cell::new(None) };
}

/// The review a thread works on: each line it writes carries its id, those
/// of the model calls and tools that know of no review too. A thread it
/// starts is told of it: `let review = log::about_now();` before, and
/// `let _review = review.here();` in it.
#[derive(Debug, Clone, Copy)]
pub struct About(Option<Uuid>);

pub fn about(review: Uuid) -> About {
    About(Some(review))
}
pub fn about_now() -> About {
    About(ABOUT.get())
}

impl About {
    /// From now on in this thread, until what it answers is dropped.
    #[must_use = "it holds only while this is kept"]
    pub fn here(self) -> AboutHere {
        AboutHere(ABOUT.replace(self.0), PhantomData)
    }
}

/// Puts back what the thread was about before. Stays in its thread.
pub struct AboutHere(Option<Uuid>, PhantomData<*const ()>);

impl Drop for AboutHere {
    fn drop(&mut self) {
        ABOUT.set(self.0);
    }
}

/// Whether lines of this level are written.
pub fn on(level: Level) -> bool {
    level <= LOGGER.get().map_or(Level::Info, |l| l.setup.level)
}

/// A line's field. Private: a line's own methods decide what goes in.
#[derive(Debug, Clone, PartialEq)]
enum Field {
    Whole(u64),
    Number(f64),
    Word(&'static str),
    Id(Uuid),
    /// Its characters are checked: needs no quotes.
    Name(String),
    /// Anything else, cleaned when it is written: always quoted.
    Text(String),
    Seconds(BTreeMap<&'static str, f64>),
}

/// One line, before it is written.
#[must_use = "a line is written by `write` or `say`"]
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    level: Level,
    event: &'static str,
    message: &'static str,
    fields: Vec<(&'static str, Field)>,
}

fn line(level: Level, event: &'static str, message: &'static str) -> Line {
    Line { level, event, message, fields: Vec::new() }
}

/// Something failed that was not put right.
pub fn error(event: &'static str, message: &'static str) -> Line {
    line(Level::Error, event, message)
}
/// Something failed and the server went on, or needs a person's look.
pub fn warn(event: &'static str, message: &'static str) -> Line {
    line(Level::Warn, event, message)
}
pub fn info(event: &'static str, message: &'static str) -> Line {
    line(Level::Info, event, message)
}
pub fn debug(event: &'static str, message: &'static str) -> Line {
    line(Level::Debug, event, message)
}

impl Line {
    fn with(mut self, name: &'static str, field: Field) -> Line {
        self.fields.push((name, field));
        self
    }

    pub fn review(self, id: Uuid) -> Line {
        self.with("review", Field::Id(id))
    }
    pub fn id(self, name: &'static str, id: Uuid) -> Line {
        self.with(name, Field::Id(id))
    }
    /// `owner/name`, or a checkout's folder: only when it reads like one.
    pub fn repository(self, name: &str) -> Line {
        self.with("repository", checked(name, 200, |c| c.is_ascii_alphanumeric() || "._-/".contains(c)))
    }
    /// A finding's id in its review (`f-12`).
    pub fn finding(self, id: &str) -> Line {
        self.with("finding", checked(id, 40, |c| c.is_ascii_alphanumeric() || "._-".contains(c)))
    }
    /// A commit, short.
    pub fn commit(self, sha: &str) -> Line {
        self.with("commit", checked(&sha.chars().take(12).collect::<String>(), 12, |c| c.is_ascii_hexdigit()))
    }
    /// A route as it was declared (`/api/reviews/{id}`), never the path asked for.
    pub fn route(self, pattern: &str) -> Line {
        self.with("route", checked(pattern, 200, |c| c.is_ascii_alphanumeric() || "._-/{}*".contains(c)))
    }
    /// A case of the evaluation set, by its folder's name.
    pub fn case(self, name: &str) -> Line {
        self.with("case", checked(name, 100, |c| c.is_ascii_alphanumeric() || "._-".contains(c)))
    }
    /// An action's name in the audit log (`sign_in.failed`).
    pub fn action(self, name: &str) -> Line {
        self.with("action", checked(name, 60, |c| c.is_ascii_lowercase() || "._".contains(c)))
    }
    pub fn pull(self, number: impl TryInto<u64>) -> Line {
        self.count("pull", number)
    }
    pub fn count(self, name: &'static str, n: impl TryInto<u64>) -> Line {
        let n = n.try_into().unwrap_or(0);
        self.with(name, Field::Whole(n))
    }
    pub fn attempt(self, n: u32) -> Line {
        self.count("attempt", n)
    }
    pub fn secs(self, secs: f64) -> Line {
        self.with("secs", Field::Number(secs))
    }
    pub fn number(self, name: &'static str, n: f64) -> Line {
        self.with(name, Field::Number(n))
    }
    pub fn word(self, name: &'static str, word: &'static str) -> Line {
        self.with(name, Field::Word(word))
    }
    /// One of the words given; any other text is only `other`.
    pub fn one_of(self, name: &'static str, given: &str, words: &[&'static str]) -> Line {
        self.with(name, Field::Word(words.iter().find(|w| **w == given).copied().unwrap_or("other")))
    }
    pub fn address(self, address: IpAddr) -> Line {
        self.with("address", Field::Name(address.to_string()))
    }
    pub fn until(self, time: chrono::DateTime<chrono::Utc>) -> Line {
        self.with("until", Field::Name(time.format("%Y-%m-%dT%H:%M:%SZ").to_string()))
    }
    /// Seconds by name, as a review's stages.
    pub fn seconds(self, name: &'static str, secs: BTreeMap<&'static str, f64>) -> Line {
        self.with(name, Field::Seconds(secs))
    }
    /// Why something failed: what `Reason` lets through of it.
    pub fn reason(self, why: impl Reason) -> Line {
        self.with("error", Field::Text(why.why().0))
    }
    /// A value the operator set (a model's name, an address, a folder) or
    /// our own sentence about one, in the server's start-up lines only:
    /// `tests::only_the_start_logs_settings` holds the list of files.
    pub fn setting(self, name: &'static str, value: &str) -> Line {
        self.text(name, value.to_string())
    }
    fn text(self, name: &'static str, value: String) -> Line {
        self.with(name, Field::Text(value))
    }

    /// Writes it to the server's log.
    pub fn write(self) {
        let line = self.of_its_review();
        match LOGGER.get() {
            Some(l) if line.level <= l.setup.level => l.send(line, &mut std::io::stderr()),
            Some(_) => {}
            // Tests, and the account commands: no redaction, so no text either.
            None if line.level <= Level::Info => {
                let line = line.render(&Setup { level: Level::Info, format: Format::Text, redact: withhold, describe: |_| None }, chrono::Utc::now());
                let _ = std::io::stderr().write_all(line.as_bytes());
            }
            None => {}
        }
    }

    /// With the review its thread works on, unless it names one.
    fn of_its_review(self) -> Line {
        match ABOUT.get() {
            Some(id) if !self.fields.iter().any(|(name, _)| *name == "review") => self.review(id),
            _ => self,
        }
    }

    /// Writes it to the server's log; in the CLI, which has none, prints
    /// `people`'s sentence instead.
    pub fn say(self, people: impl FnOnce() -> String) {
        if LOGGER.get().is_some() {
            self.write();
        } else {
            eprintln!("{}", people());
        }
    }

    /// As the server would write it, for the tests of what it hands over.
    #[cfg(test)]
    pub(crate) fn as_written(&self, setup: &Setup) -> String {
        self.render(setup, chrono::Utc::now())
    }

    /// The line as written, its end included.
    fn render(&self, setup: &Setup, at: chrono::DateTime<chrono::Utc>) -> String {
        let time = at.format("%Y-%m-%dT%H:%M:%S%.3fZ");
        let mut out = String::new();
        match setup.format {
            Format::Json => {
                let _ = write!(out, "{{\"time\":\"{time}\",\"level\":\"{}\",\"event\":{},\"message\":{}", self.level.name(), quoted(self.event), quoted(self.message));
                for (name, field) in &self.fields {
                    let value = match field {
                        Field::Whole(n) => n.to_string(),
                        Field::Number(n) => number(*n),
                        Field::Word(w) => quoted(w),
                        Field::Id(id) => quoted(&id.to_string()),
                        Field::Name(n) => quoted(n),
                        Field::Text(t) => quoted(&clean(t, setup.redact)),
                        Field::Seconds(all) => format!("{{{}}}", all.iter().map(|(k, s)| format!("{}:{}", quoted(k), number(*s))).collect::<Vec<_>>().join(",")),
                    };
                    let _ = write!(out, ",{}:{value}", quoted(name));
                }
                out.push('}');
            }
            Format::Text => {
                let _ = write!(out, "{time} {:<5} {} {}", self.level.name().to_ascii_uppercase(), self.event, self.message);
                for (name, field) in &self.fields {
                    let _ = match field {
                        Field::Whole(n) => write!(out, " {name}={n}"),
                        Field::Number(n) => write!(out, " {name}={}", number(*n)),
                        // A fixed text of several words is quoted as others are.
                        Field::Word(w) if w.contains(|c: char| c.is_whitespace() || c == '"' || c == '=') => write!(out, " {name}={}", quoted(w)),
                        Field::Word(w) => write!(out, " {name}={w}"),
                        Field::Id(id) => write!(out, " {name}={id}"),
                        Field::Name(n) => write!(out, " {name}={n}"),
                        Field::Text(t) => write!(out, " {name}={}", quoted(&clean(t, setup.redact))),
                        Field::Seconds(all) => all.iter().try_for_each(|(k, s)| write!(out, " {name}.{k}={}", number(*s))),
                    };
                }
            }
        }
        out.push('\n');
        out
    }
}

/// A name whose every character is allowed, else a word that says so.
fn checked(name: &str, most: usize, allowed: impl Fn(char) -> bool) -> Field {
    if !name.is_empty() && name.len() <= most && name.chars().all(allowed) {
        Field::Name(name.to_string())
    } else {
        Field::Word("(not-a-plain-name)")
    }
}

fn quoted(s: &str) -> String {
    Value::from(s).to_string()
}

/// At most three decimals (six below 0.01: a cost); never `NaN`, which is not JSON.
fn number(n: f64) -> String {
    let places = if n.abs() < 0.01 { 1e6 } else { 1e3 };
    let n = (n * places).round() / places;
    if n.is_finite() { Value::from(n).to_string() } else { "null".into() }
}

/// With no redaction handed over nothing is known to be clean.
fn withhold(lines: &mut [String]) -> usize {
    lines.iter_mut().for_each(|l| *l = "(not shown: the log was not started)".into());
    lines.len()
}

/// Characters a reader does not see, or that turn the text around.
fn unseen(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e0fff}')
}

/// The one way a text gets into a line: secrets out (as it came, and again
/// as one line, so a break cannot hide one), addresses without a name, a
/// password or a query, no control or unseen character, cut.
fn clean(text: &str, redact: Redact) -> String {
    // Far more than is kept, so a long text costs little.
    let start: String = text.chars().take(20 * TEXT_CHARS).filter(|c| !unseen(*c)).collect();
    let mut lines: Vec<String> = start.lines().map(str::to_string).collect();
    redact(&mut lines);
    let joined = lines.join(" ");
    let mut one = [plain_addresses(joined.split(|c: char| c.is_whitespace() || c.is_control()).filter(|w| !w.is_empty()).collect())];
    redact(&mut one);
    let [one] = one;
    if one.chars().count() > TEXT_CHARS {
        format!("{}…", one.chars().take(TEXT_CHARS).collect::<String>())
    } else {
        one
    }
}

/// The words with every address in them without its user, password, query
/// and fragment. A password that was not escaped can hold any character, a
/// blank, `/` or `@` too, so when it is not plain where the address begins,
/// nothing of it is shown.
fn plain_addresses(words: Vec<&str>) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut left = words.as_slice();
    while let Some((word, after)) = left.split_first() {
        left = after;
        let Some(at) = word.find("://") else {
            out.push(word.to_string());
            continue;
        };
        let (before, rest) = word.split_at(at + 3);
        // An `@` in the words up to the next address may still end its password.
        let next = after.iter().position(|w| w.contains("://")).unwrap_or(after.len());
        let hidden = after[..next].iter().rposition(|w| w.contains('@'));
        left = &after[hidden.map_or(0, |i| i + 1)..];
        match plain_address(rest).filter(|_| hidden.is_none()) {
            Some(address) => out.push(format!("{before}{address}")),
            None => out.push(format!("{before}(address not shown)")),
        }
    }
    out.join(" ")
}

/// What follows `://` in a word; `None`: not plainly an address with at
/// most a user and a password whose special characters are escaped.
fn plain_address(rest: &str) -> Option<String> {
    let rest = match rest.rsplit_once('@') {
        Some((user, _)) if user.contains(['/', '?', '#', '@', '\\']) => return None,
        Some((_, rest)) => rest,
        None => rest,
    };
    const CLOSING: &str = ")\"'`:,.;";
    let host = rest[..rest.find(['/', '?', '#', '\\']).unwrap_or(rest.len())].trim_end_matches(|c| CLOSING.contains(c));
    // What is no port may be a password whose rest is missing.
    let port = host.rsplit_once(':').map(|(_, port)| port).filter(|_| !host.ends_with(']'));
    if port.is_some_and(|p| !p.bytes().all(|b| b.is_ascii_digit())) {
        return None;
    }
    let end = rest.find(['?', '#']).unwrap_or(rest.len());
    // A bracket or quote that closed the address stays readable.
    let closing = if end < rest.len() { &rest[rest.trim_end_matches(|c| CLOSING.contains(c)).len()..] } else { "" };
    Some(format!("{}{closing}", &rest[..end]))
}

/// What a line says of an error. Only this file makes one.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Why(String);

/// An error as the log may show it. A `String` is a text whose origin is
/// not known, so only its kind is said: hand over the error itself.
pub trait Reason {
    fn why(&self) -> Why;
}

/// What a failure told in others' words may be of, by what it reads like:
/// the first line with a phrase in the text, in small letters. Only our
/// words on the left are ever logged.
const KINDS: [(&str, &[&str]); 12] = [
    ("not logged in", &["not logged in", "/login", "log in", "login required", "oauth token", "session expired"]),
    ("out of credit", &["credit balance", "insufficient balance", "insufficient_quota", "insufficient credit", "payment required", "billing"]),
    ("a limit was reached", &["rate limit", "rate_limit", "usage limit", "limit reached", "hit your limit", "too many requests", "quota"]),
    ("the key was refused", &["api key", "api_key", "unauthorized", "authentication", "invalid token", "bad credentials"]),
    ("the request was too long", &["prompt is too long", "context length", "context window", "maximum context", "context_length"]),
    ("the model is not known there", &["model not found", "model_not_found", "unknown model", "invalid model", "model does not exist"]),
    ("not allowed", &["permission denied", "permission_denied", "forbidden", "not allowed"]),
    ("timed out", &["timed out", "timeout", "time-out", "deadline exceeded"]),
    ("connection refused", &["connection refused", "econnrefused"]),
    ("no connection", &["connection reset", "econnreset", "connection error", "connection closed", "network error", "enotfound", "eai_again", "dns error", "name resolution", "could not resolve"]),
    ("overloaded or not available", &["overloaded", "service unavailable", "temporarily unavailable", "bad gateway", "internal server error"]),
    ("not found", &["no such file", "command not found", "not found"]),
];

/// What the log says of a text that is not ours: its kind and its length.
fn not_logged(text: &str) -> String {
    let start = text.chars().take(20 * TEXT_CHARS).collect::<String>().to_lowercase();
    if start.trim().is_empty() {
        return "it said nothing".into();
    }
    let of = format!("a text of {} characters, not logged", text.chars().count());
    match KINDS.iter().find(|(_, said)| said.iter().any(|s| start.contains(s))) {
        Some((kind, _)) => format!("it reads like: {kind} ({of})"),
        None => format!("of no kind known here ({of})"),
    }
}

impl Reason for &'static str {
    fn why(&self) -> Why {
        Why(self.to_string())
    }
}
impl Reason for Why {
    fn why(&self) -> Why {
        self.clone()
    }
}
impl Reason for String {
    fn why(&self) -> Why {
        Why(not_logged(self))
    }
}
impl<T: Reason> Reason for &T {
    fn why(&self) -> Why {
        (*self).why()
    }
}
impl<T> Reason for std::sync::PoisonError<T> {
    fn why(&self) -> Why {
        Why("a task stopped unexpectedly while it held this (see the `panic` line)".into())
    }
}
impl Reason for sqlx::Error {
    fn why(&self) -> Why {
        Why(known(self).unwrap_or_default())
    }
}
impl Reason for std::io::Error {
    fn why(&self) -> Why {
        Why(known(self).unwrap_or_default())
    }
}
impl Reason for serde_json::Error {
    fn why(&self) -> Why {
        Why(known(self).unwrap_or_default())
    }
}
impl Reason for tokio::task::JoinError {
    fn why(&self) -> Why {
        Why(known(self).unwrap_or_default())
    }
}
impl Reason for reqwest::Error {
    fn why(&self) -> Why {
        of_chain(None, None, std::iter::successors(Some(self as &(dyn std::error::Error + 'static)), |e| e.source()))
    }
}
impl Reason for anyhow::Error {
    fn why(&self) -> Why {
        // Also as a context, where the chain does not give their type.
        of_chain(self.downcast_ref::<&'static str>().copied(), self.downcast_ref::<Told>(), self.chain())
    }
}

/// An error and those behind it: our words and what is known of each. Of
/// one that is neither, its kind, and only when it is the last and nothing
/// before it was of a type known here, which says more.
fn of_chain<'a>(literal: Option<&'static str>, told: Option<&Told>, chain: impl Iterator<Item = &'a (dyn std::error::Error + 'static)>) -> Why {
    let (mut said, mut typed, mut unknown) = (Vec::<String>::new(), false, None);
    for e in chain {
        let shown = || e.to_string();
        unknown = None;
        let text = if let Some(t) = e.downcast_ref::<Told>().or_else(|| e.downcast_ref::<ToldWith>().map(|t| &t.told)) {
            t.said()
        } else if let Some(t) = known(e) {
            typed = true;
            t
        } else if let Some(text) = literal.filter(|l| **l == shown()) {
            text.to_string()
        } else if let Some(t) = told.filter(|t| t.to_string() == shown()) {
            t.said()
        } else {
            unknown = Some(not_logged(&shown()));
            continue;
        };
        if !said.contains(&text) {
            said.push(text);
        }
    }
    said.extend(unknown.filter(|_| !typed));
    Why(said.join(": "))
}

/// What a sentence of ours may name in its gaps: numbers, words fixed in
/// the code, and names (`Named`). Never any other text.
pub trait Plain {
    fn plain(&self) -> String;
}
macro_rules! plain {
    ($($t:ty)*) => { $(impl Plain for $t { fn plain(&self) -> String { self.to_string() } })* };
}
plain!(u16 u32 u64 usize i32 i64 &'static str reqwest::StatusCode);

/// A name of ours or one the operator set (a program, an address, a
/// folder, a git command): never one from a diff, a model or a request.
pub struct Named<T: std::fmt::Display>(pub T);
impl<T: std::fmt::Display> Plain for Named<T> {
    fn plain(&self) -> String {
        self.0.to_string()
    }
}
/// The failure behind it, as the log may show it.
impl Plain for Why {
    fn plain(&self) -> String {
        self.0.clone()
    }
}

/// `text` with each `{}` filled.
fn filled(text: &'static str, with: &[&dyn Plain]) -> String {
    let mut parts = text.split("{}");
    let mut out = parts.next().unwrap_or("").to_string();
    for (i, part) in parts.enumerate() {
        out += &with.get(i).map(|p| p.plain()).unwrap_or_default();
        out += part;
    }
    out
}

/// An error of ours. It reads as `shown` everywhere but in the log, which
/// gets `ours` in full and of `theirs` (a model's answer, an agent's
/// output) only the kind.
#[derive(Debug, Clone, PartialEq)]
pub struct Told {
    ours: String,
    theirs: Option<String>,
    shown: String,
}

impl Told {
    /// A sentence of ours, logged in full.
    pub fn ours(text: &'static str, with: &[&dyn Plain]) -> Told {
        let ours = filled(text, with);
        Told { shown: ours.clone(), theirs: None, ours }
    }
    /// A sentence of ours up to where another's words begin.
    pub fn and(text: &'static str, with: &[&dyn Plain], theirs: impl Into<String>) -> Told {
        let (ours, theirs) = (filled(text, with), theirs.into());
        Told { shown: format!("{ours}{theirs}"), theirs: Some(theirs), ours }
    }
    /// One that quotes what was given, so the log has a sentence of its own.
    pub fn instead(text: &'static str, with: &[&dyn Plain], shown: impl Into<String>) -> Told {
        Told { ours: filled(text, with), theirs: None, shown: shown.into() }
    }

    fn said(&self) -> String {
        match &self.theirs {
            None => self.ours.clone(),
            Some(t) => format!("{}: {}", self.ours.trim_end().trim_end_matches(':'), not_logged(t)),
        }
    }
}

impl std::fmt::Display for Told {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.shown)
    }
}
impl std::error::Error for Told {}

impl Reason for Told {
    fn why(&self) -> Why {
        Why(self.said())
    }
}

/// The same with a fact for the caller beside its words (what a failed call
/// used, that an answer was lost). It reads and is logged as the sentence.
#[derive(Debug)]
pub struct ToldWith {
    pub told: Told,
    fact: Box<dyn std::any::Any + Send + Sync>,
}

impl ToldWith {
    pub fn new(told: Told, fact: impl std::any::Any + Send + Sync) -> ToldWith {
        ToldWith { told, fact: Box::new(fact) }
    }
    pub fn fact<T: 'static>(&self) -> Option<&T> {
        self.fact.downcast_ref()
    }
}

impl std::fmt::Display for ToldWith {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.told.fmt(f)
    }
}
impl std::error::Error for ToldWith {}

/// `Told::ours`, `Told::and` and `Told::instead` as errors to return.
pub fn ours(text: &'static str, with: &[&dyn Plain]) -> anyhow::Error {
    Told::ours(text, with).into()
}
pub fn told(text: &'static str, with: &[&dyn Plain], theirs: impl Into<String>) -> anyhow::Error {
    Told::and(text, with, theirs).into()
}
pub fn instead(text: &'static str, with: &[&dyn Plain], shown: impl Into<String>) -> anyhow::Error {
    Told::instead(text, with, shown).into()
}

/// What may be said of an error of a type we know, without a text it took
/// from elsewhere; `None`: not known.
fn known(e: &(dyn std::error::Error + 'static)) -> Option<String> {
    if let Some(e) = e.downcast_ref::<sqlx::Error>() {
        return Some(match e {
            sqlx::Error::Database(d) => {
                let code = d.code().unwrap_or_default().into_owned();
                // The message of a refused value (22…, 23…) may quote it.
                if code.starts_with("22") || code.starts_with("23") {
                    format!("the database refused a value (code {code})")
                } else {
                    format!("the database answered {} (code {code})", d.message())
                }
            }
            sqlx::Error::Io(e) => format!("no connection to the database ({})", e.kind()),
            sqlx::Error::PoolTimedOut => "no connection to the database came free in time".into(),
            sqlx::Error::PoolClosed => "the connections to the database are closed".into(),
            sqlx::Error::RowNotFound => "the database has no such row".into(),
            sqlx::Error::ColumnDecode { .. } | sqlx::Error::Decode(_) => "a stored value could not be read".into(),
            _ => "the database could not be asked".into(),
        });
    }
    if let Some(e) = e.downcast_ref::<reqwest::Error>() {
        let what = match () {
            _ if e.is_timeout() => "no answer in time",
            _ if e.is_connect() => "no connection",
            _ if e.is_body() || e.is_decode() => "the answer could not be read",
            _ => "the request failed",
        };
        return Some(e.status().map_or(what.to_string(), |s| format!("{what} (HTTP {})", s.as_u16())));
    }
    if let Some(e) = e.downcast_ref::<std::io::Error>() {
        return Some(e.kind().to_string());
    }
    if let Some(e) = e.downcast_ref::<serde_json::Error>() {
        return Some(format!("not the JSON expected (line {}, column {})", e.line(), e.column()));
    }
    if let Some(e) = e.downcast_ref::<tokio::task::JoinError>() {
        return Some(if e.is_panic() { "it stopped unexpectedly (see the `panic` line)" } else { "it was stopped" }.into());
    }
    LOGGER.get().and_then(|l| (l.setup.describe)(e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::{anyhow, Context};

    /// Stands in for the scanner (a higher layer), which has its own tests;
    /// the server's own is tested in `server/mod.rs`.
    fn redact(lines: &mut [String]) -> usize {
        let mut n = 0;
        for l in lines {
            n += l.matches("SECRET-1").count();
            *l = l.replace("SECRET-1", "[gone]");
        }
        n
    }

    fn written(line: &Line, format: Format) -> String {
        let at = chrono::DateTime::parse_from_rfc3339("2026-12-22T09:08:07.006Z").unwrap().to_utc();
        line.render(&Setup { level: Level::Debug, format, redact, describe: |_| None }, at)
    }

    #[test]
    fn a_line_in_both_formats() {
        let l = info("review.finished", "a review finished").review(Uuid::nil()).repository("leixdd/shop").pull(12).word("status", "complete").secs(12.34567).seconds("stages", BTreeMap::from([("checking", 1.5), ("reviewing", 9.0)])).number("cost_usd", 0.0000712);
        assert_eq!(written(&l, Format::Text), "2026-12-22T09:08:07.006Z INFO  review.finished a review finished review=00000000-0000-0000-0000-000000000000 repository=leixdd/shop pull=12 status=complete secs=12.346 stages.checking=1.5 stages.reviewing=9.0 cost_usd=0.000071\n");
        let v: Value = serde_json::from_str(&written(&l, Format::Json)).unwrap();
        assert_eq!((v["level"].as_str(), v["event"].as_str(), v["pull"].as_u64(), v["stages"]["reviewing"].as_f64()), (Some("info"), Some("review.finished"), Some(12), Some(9.0)));
        assert!(serde_json::from_str::<Value>(&written(&l.number("x", f64::NAN), Format::Json)).is_ok());
    }

    #[test]
    fn no_value_begins_a_line_or_a_field() {
        let forged = "x\" level=error\n2026-12-22T00:00:00.000Z ERROR forged.event a line\r\u{2028}\u{85}\u{1b}[31m\u{202e}\",\"level\":\"error\"}\n{\"event\":\"forged\"}";
        for l in [warn("a.b", "m").setting("model", forged), warn("a.b", "m").repository(forged), warn("a.b", "m").one_of("job", forged, &["review"]), warn("a.b", "m").reason(told("ours: ", &[], forged))] {
            let text = written(&l, Format::Text);
            assert_eq!((text.lines().count(), text.matches('\n').count()), (1, 1), "{text}");
            assert!(!text.trim_end().contains(|c: char| c.is_control() || unseen(c)), "{text}");
            // The one field that is not ours is one JSON string to the line's end.
            if let Some((_, value)) = text.split_once("=\"") {
                assert!(serde_json::from_str::<String>(&format!("\"{}", value.trim_end())).is_ok(), "{text}");
            }
            let json = written(&l, Format::Json);
            assert_eq!(json.matches('\n').count(), 1);
            let v: Value = serde_json::from_str(&json).unwrap();
            assert_eq!((v["event"].as_str(), v["level"].as_str(), v.as_object().unwrap().len()), (Some("a.b"), Some("warn"), 5), "{json}");
        }
        assert!(written(&warn("a.b", "m").repository(forged), Format::Text).ends_with(" repository=(not-a-plain-name)\n"));
    }

    #[test]
    fn a_text_loses_its_secrets_queries_and_length() {
        assert_eq!(clean("calling https://ann:pw@host:1/v1/x?key=k#f: no SECRET-1", redact), "calling https://host:1/v1/x: no [gone]");
        assert_eq!(clean("(http://h/a?b=c)", redact), "(http://h/a)");
        // A secret split by a character nobody sees is still one.
        assert_eq!(clean("SEC\u{200b}RET-1", redact), "[gone]");
        let long = clean(&"word ".repeat(9000), redact);
        assert_eq!(long.chars().count(), TEXT_CHARS + 1);
    }

    #[test]
    fn only_words_of_ours_are_said_of_an_error() {
        let planted = "PLANTED";
        let of = |e: anyhow::Error| e.why().0;
        assert_eq!(of(anyhow!("the thread panicked")), "the thread panicked");
        assert_eq!(of(told("chat request failed ({}): ", &[&500u16], planted)), "chat request failed (500): of no kind known here (a text of 7 characters, not logged)");
        assert_eq!(told("a: ", &[], planted).to_string(), "a: PLANTED");
        // Ours is logged in full, also behind a context or as one; the rest is not.
        assert_eq!(of(ours("over {} MB, at {}", &[&5usize, &Named("host:1")])), "over 5 MB, at host:1");
        assert_eq!(of(ours("no list", &[]).context("reading the reply")), "reading the reply: no list");
        assert_eq!(of(ours("no list", &[]).context(Told::ours("reading {}", &[&"it"]))), "reading it: no list");
        assert_eq!(of(anyhow::Error::from(std::io::Error::from(std::io::ErrorKind::NotFound)).context(Told::ours("starting git", &[])).context("reading the change")), "reading the change: starting git: entity not found");
        assert_eq!((of(instead("not a revision", &[], planted)), instead("not a revision", &[], planted).to_string()), ("not a revision".into(), planted.into()));
        let quoted = serde_json::from_str::<u32>("\"PLANTED\"").unwrap_err();
        let all = [
            of(anyhow!("title {planted}")),
            of(anyhow!("title {planted}").context("reading the reply")),
            of(Err::<(), _>(quoted).with_context(|| format!("reply {planted}")).unwrap_err()),
            of(std::io::Error::other(planted).into()),
            of(sqlx::Error::Decode(planted.into()).into()),
            of(sqlx::Error::Protocol(planted.into()).into()),
            planted.to_string().why().0,
        ];
        for text in &all {
            assert!(!text.contains(planted) && !text.is_empty(), "{text}");
        }
        assert_eq!(all[1], "reading the reply: of no kind known here (a text of 13 characters, not logged)");
        assert!(all[2].contains("not the JSON expected (line 1"), "{}", all[2]);
    }

    /// What someone at night gets of a failure told in others' words: its
    /// kind, never the words.
    #[test]
    fn a_text_of_others_is_said_by_its_kind() {
        for (text, kind) in [
            ("Invalid API key PLANTED · Please run /login", "not logged in"),
            ("PLANTED: Your credit balance is too low", "out of credit"),
            ("{\"error\":{\"type\":\"rate_limit_error\",\"message\":\"PLANTED\"}}", "a limit was reached"),
            ("401 Unauthorized PLANTED", "the key was refused"),
            ("Prompt is too long: PLANTED", "the request was too long"),
            ("Request timed out. PLANTED", "timed out"),
            ("connect ECONNREFUSED 127.0.0.1:443 PLANTED", "connection refused"),
            ("getaddrinfo ENOTFOUND PLANTED", "no connection"),
            ("Overloaded PLANTED", "overloaded or not available"),
        ] {
            let said = told("`claude` failed (exit code 1): ", &[], text).why().0;
            assert_eq!(said, format!("`claude` failed (exit code 1): it reads like: {kind} (a text of {} characters, not logged)", text.chars().count()));
            assert!(text.to_string().why().0.starts_with(&format!("it reads like: {kind}")));
        }
        assert_eq!(told("a: ", &[], " \n").why().0, "a: it said nothing");
    }

    #[test]
    fn a_failed_request_says_what_kind_it_was() {
        let to = |url: String| reqwest::blocking::Client::builder().no_proxy().timeout(Duration::from_millis(300)).build().unwrap().get(url).send();
        // Never given out by the system, so no other test listens there.
        let closed: std::net::SocketAddr = "127.0.0.1:1".parse().unwrap();
        let e = to(format!("http://{closed}/PLANTED")).unwrap_err();
        assert_eq!(e.why().0, "no connection: connection refused");
        let e: anyhow::Error = Err::<(), _>(e).with_context(|| Told::ours("calling {}", &[&Named(closed)])).unwrap_err();
        assert_eq!(e.why().0, format!("calling {closed}: no connection: connection refused"));
        // It takes the connection and never answers.
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let e = to(format!("http://{}/PLANTED", silent.local_addr().unwrap())).unwrap_err();
        assert!(e.why().0.starts_with("no answer in time") && !e.why().0.contains("PLANTED"), "{}", e.why().0);
    }

    #[test]
    fn a_line_carries_the_review_its_thread_works_on() {
        let (a, b) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let of = || written(&warn("a.b", "m").of_its_review(), Format::Text);
        let outer = about(a).here();
        assert!(of().trim_end().ends_with(&format!("review={a}")));
        assert_eq!(written(&warn("a.b", "m").review(b).of_its_review(), Format::Text).matches("review=").count(), 1);
        let review = about_now();
        std::thread::scope(|s| {
            s.spawn(|| assert!(!of().contains("review=")));
            s.spawn(move || {
                let _review = review.here();
                assert!(written(&warn("a.b", "m").of_its_review(), Format::Text).contains(&a.to_string()));
            });
        });
        {
            let _inner = about(b).here();
            assert!(of().contains(&b.to_string()));
        }
        assert!(of().contains(&a.to_string()));
        drop(outer);
        assert!(!of().contains("review="));
    }

    /// Every character a password may hold, escaped or not: none of it, nor
    /// the user, is left, and what is no password stays readable.
    #[test]
    fn an_address_never_shows_its_user_or_password() {
        let odd = "/?#@:%\\ \t\n\r&=+;,.'\"()[]{}<>|^~`!$*_-é漢\u{200b}\u{2028}";
        let mut passwords: Vec<String> = odd.chars().flat_map(|c| [format!("PLANT{c}ED"), format!("{c}PLANTED"), format!("PLANTED{c}"), format!("PLANT{c}{c}8080{c}ED")]).collect();
        passwords.extend(["PLANTED".into(), "PLANT://ED".into(), "12@PLANTED/x y@z".into(), odd.replace('\t', "PLANTED")]);
        for p in &passwords {
            for user in ["PLANTEDuser", ""] {
                for (before, after) in [("calling ", "/v1/chat: no connection"), ("(", ")"), ("", "?q=PLANTED#PLANTED and http://plain.example/v2 too")] {
                    let said = clean(&format!("{before}https://{user}:{p}@host.example:1{after}"), redact);
                    assert!(!said.contains("PLANT") && !said.contains("ED"), "{p:?}: {said}");
                }
            }
        }
        // The same with the end cut off, as in a text that was shortened.
        assert_eq!(clean("at https://ann:PLANTED", redact), "at https://(address not shown)");
        for (given, said) in [("https://ann:p%40ss@host:1/v1", "https://host:1/v1"), ("http://[::1]:80/v1?k=1", "http://[::1]:80/v1"), ("http://[::1]", "http://[::1]"), ("see https://h.example: gone", "see https://h.example: gone"), ("(http://h:1/a)", "(http://h:1/a)"), ("at 127.0.0.1:9 a@b", "at 127.0.0.1:9 a@b")] {
            assert_eq!(clean(given, redact), said);
        }
    }

    fn plain_setup() -> Setup {
        Setup { level: Level::Info, format: Format::Text, redact, describe: |_| None }
    }

    #[test]
    fn a_line_is_written_where_it_is_told_when_the_thread_cannot_start() {
        let logger = started(plain_setup(), |_| Err(std::io::ErrorKind::WouldBlock.into()));
        let mut out = Vec::new();
        logger.send(info("a.b", "first"), &mut out);
        logger.send(info("a.b", "second"), &mut out);
        let text = String::from_utf8(out).unwrap();
        assert!(text.lines().count() == 2 && text.contains("first") && text.contains("second"), "{text}");
        assert!(!logger.flush(Duration::from_secs(5)));
    }

    #[test]
    fn a_flush_waits_for_room_and_for_the_lines_before_it_and_not_for_ever() {
        // The reader starts late, with the queue full.
        let (to, from) = sync_channel(2);
        let logger = Logger { setup: plain_setup(), to };
        for _ in 0..2 {
            logger.send(info("a.b", "waiting"), &mut std::io::sink());
        }
        let reader = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            let mut out = Vec::new();
            write_all(from, plain_setup(), &mut out);
            String::from_utf8(out).unwrap()
        });
        assert!(logger.flush(Duration::from_secs(10)));
        // The last words come after the lines before them.
        let mut last = Vec::new();
        logger.last_words(error("panic", "the end"), Duration::from_secs(10), &mut last);
        assert!(String::from_utf8(last).unwrap().contains(" ERROR panic the end"));
        drop(logger);
        assert_eq!(reader.join().unwrap().matches("waiting").count(), 2);
        // Nobody ever reads: it gives up in time, and says so.
        let (to, _from) = sync_channel(1);
        let stuck = Logger { setup: plain_setup(), to };
        stuck.send(info("a.b", "waiting"), &mut std::io::sink());
        let began = Instant::now();
        assert!(!stuck.flush(Duration::from_millis(100)));
        assert!(began.elapsed() >= Duration::from_millis(100) && began.elapsed() < Duration::from_secs(5));
    }

    /// Run alone in a program of its own by the test below: a panic on the
    /// thread named `main`, and the program ends with it.
    #[test]
    #[ignore = "ends its program: run by a_panic_on_the_main_thread_reaches_standard_error"]
    fn ends_with_a_panic_on_the_main_thread() {
        if std::env::var_os("REVIEWER_LOG_TEST_PANIC").is_none() {
            return;
        }
        let ended = std::thread::Builder::new().name("main".into()).spawn(|| {
            install(plain_setup());
            info("a.b", "the line before").write();
            panic!("a literal of ours");
        });
        let _ = ended.unwrap().join();
        std::process::exit(101);
    }

    #[test]
    fn a_panic_on_the_main_thread_reaches_standard_error() {
        for _ in 0..5 {
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "platform::log::tests::ends_with_a_panic_on_the_main_thread", "--ignored", "--nocapture"])
                .env("REVIEWER_LOG_TEST_PANIC", "1")
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&out.stderr);
            assert_eq!(out.status.code(), Some(101), "{text}");
            let (before, panic) = (text.find("the line before"), text.find(" ERROR panic a task stopped unexpectedly at="));
            assert!(before.is_some() && before < panic && text.contains("error=\"a literal of ours\""), "{text}");
        }
    }

    #[test]
    fn a_log_nobody_can_write_to_stops_nothing() {
        struct Full;
        impl std::io::Write for Full {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::ErrorKind::StorageFull.into())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Err(std::io::ErrorKind::BrokenPipe.into())
            }
        }
        let (to, from) = sync_channel(4);
        to.send(Sent::Line("x\n".into())).unwrap();
        let (done, wait) = sync_channel(1);
        to.send(Sent::Flush(done)).unwrap();
        drop(to);
        write_all(from, Setup { level: Level::Info, format: Format::Text, redact, describe: |_| None }, &mut Full);
        assert!(wait.try_recv().is_ok());
    }

    #[test]
    fn levels_and_formats_are_read_plainly() {
        assert_eq!((" WARN ".parse(), "".parse(), "x".parse::<Level>().is_err()), (Ok(Level::Warn), Ok(Level::Info), true));
        assert_eq!(("JSON".parse(), "".parse(), "xml".parse::<Format>().is_err()), (Ok(Format::Json), Ok(Format::Text), true));
        assert!(Level::Error < Level::Debug);
    }

    /// Every `.rs` file under `src`, with its text up to its tests.
    fn sources(dir: &std::path::Path, out: &mut Vec<(String, String)>) {
        for e in std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()) {
            if e.is_dir() {
                sources(&e, out);
            } else if e.extension().is_some_and(|x| x == "rs") {
                let text = std::fs::read_to_string(&e).unwrap();
                let code = text.split("\n#[cfg(test)]\nmod tests {").next().unwrap_or("").to_string();
                out.push((e.to_string_lossy().replace('\\', "/"), code));
            }
        }
    }

    #[test]
    fn a_fact_beside_a_sentence_changes_neither_what_is_shown_nor_what_is_logged() {
        let told = || Told::and("chat request failed ({}): ", &[&502u16], "the key is hunter2");
        let plain: anyhow::Error = told().into();
        let with: anyhow::Error = ToldWith::new(told(), 7u8).into();
        assert_eq!((with.to_string(), with.why()), (plain.to_string(), plain.why()));
        assert!(!with.why().0.contains("hunter2") && with.context("reviewing").downcast_ref::<ToldWith>().and_then(|t| t.fact::<u8>()) == Some(&7));
    }

    /// The server writes nothing past the log, and only its start logs
    /// settings: a new `eprintln!` in a module fails here.
    #[test]
    fn everything_goes_through_the_log_and_only_the_start_logs_settings() {
        let mut all = Vec::new();
        sources(std::path::Path::new("src"), &mut all);
        assert!(all.len() > 50);
        let code = |text: &str, what: &str| text.lines().filter(|l| !l.trim_start().starts_with("//")).any(|l| l.contains(what));
        // For people at a terminal: the CLI, and the account commands.
        let prints: Vec<&str> = all.iter().filter(|(p, t)| code(t, "eprintln!(") && !p.ends_with("platform/log.rs")).map(|(p, _)| p.as_str()).collect();
        assert_eq!(prints, ["src/main.rs"], "use platform::log instead of eprintln!");
        let mut settings: Vec<&str> = all.iter().filter(|(p, t)| code(t, ".setting(") && !p.ends_with("platform/log.rs")).map(|(p, _)| p.as_str()).collect();
        settings.sort();
        assert_eq!(settings, ["src/bin/server.rs", "src/server/mod.rs"]);
    }
}
