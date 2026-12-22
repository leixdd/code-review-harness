//! The server's log: one small path for every line (decision 0044). A line
//! has a level, a time, a stable event name, a fixed message and fields; it
//! is written as readable text, or as one JSON object per line.
//!
//! What a line can hold is decided by the types here, not by care at each
//! call. The event, the message and every field name are `&'static str`.
//! A field is a number, an id, a fixed word, a checked repository name, or
//! an error's `Why`, which only this file can make: it holds sentences of
//! our own, statuses and codes, and of anything else (a git host's or a
//! model's answer, a program's output, a text built elsewhere) only how
//! long it was. What is left goes through the redaction handed over at the
//! start (`Setup::redact`: the secret scanner's), loses its control and
//! unseen characters, and is cut. So no code, prompt, answer, title or
//! comment is ever logged, and no value can begin a second line or field.
//!
//! A line never fails or holds up what it tells of: it goes to a thread of
//! its own through a bounded queue, is left out (and counted) when that is
//! full, and an error writing it is ignored.
//!
//! The pipeline and the tools also run in the CLI, which has no log: there
//! `say` prints the sentence for people instead, exactly as given.

use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::Write as _;
use std::net::IpAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::OnceLock;
use std::time::Duration;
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
    let (to, from) = sync_channel(WAITING);
    if LOGGER.set(Logger { setup, to }).is_err() {
        return;
    }
    let _ = std::thread::Builder::new().name("log".into()).spawn(move || write_all(from, setup, &mut std::io::stderr()));
    std::panic::set_hook(Box::new(|info| {
        // Only a literal's text is ours: a built one may quote what was read.
        let said = info.payload().downcast_ref::<&'static str>().copied();
        let mut line = error("panic", "a task stopped unexpectedly");
        if let Some(at) = info.location() {
            line = line.text("at", format!("{}:{}", at.file(), at.line()));
        }
        line.reason(said.unwrap_or("its text is not logged")).write();
    }));
}

fn write_all(from: Receiver<Sent>, setup: Setup, out: &mut dyn std::io::Write) {
    while let Ok(sent) = from.recv() {
        match sent {
            Sent::Line(line) => {
                let missed = LEFT_OUT.swap(0, Ordering::Relaxed);
                if missed > 0 {
                    let line = warn("log.left_out", "lines were left out: the log was not read fast enough").count("lines", missed);
                    let _ = out.write_all(line.render(&setup, chrono::Utc::now()).as_bytes());
                }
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
    let Some(logger) = LOGGER.get() else { return };
    let (done, wait) = sync_channel(1);
    if logger.to.try_send(Sent::Flush(done)).is_ok() {
        let _ = wait.recv_timeout(Duration::from_secs(1));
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
        match LOGGER.get() {
            Some(l) if self.level <= l.setup.level => {
                if l.to.try_send(Sent::Line(self.render(&l.setup, chrono::Utc::now()))).is_err() {
                    LEFT_OUT.fetch_add(1, Ordering::Relaxed);
                }
            }
            Some(_) => {}
            // Tests, and the account commands: no redaction, so no text either.
            None if self.level <= Level::Info => {
                let line = self.render(&Setup { level: Level::Info, format: Format::Text, redact: withhold, describe: |_| None }, chrono::Utc::now());
                let _ = std::io::stderr().write_all(line.as_bytes());
            }
            None => {}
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
    let words: Vec<String> = lines.join(" ").split(|c: char| c.is_whitespace() || c.is_control()).filter(|w| !w.is_empty()).map(plain_address).collect();
    let mut one = [words.join(" ")];
    redact(&mut one);
    let [one] = one;
    if one.chars().count() > TEXT_CHARS {
        format!("{}…", one.chars().take(TEXT_CHARS).collect::<String>())
    } else {
        one
    }
}

/// An address in a word without its user, password, query and fragment.
fn plain_address(word: &str) -> String {
    let Some(at) = word.find("://") else { return word.to_string() };
    let (before, rest) = word.split_at(at + 3);
    let end = rest.find(['?', '#']).unwrap_or(rest.len());
    // A bracket or quote that closed the address stays readable.
    let closing: String = if end < rest.len() { rest.chars().rev().take_while(|c| ")\"'`:,.;".contains(*c)).collect::<Vec<_>>().into_iter().rev().collect() } else { String::new() };
    let kept = &rest[..end];
    let host_end = kept.find('/').unwrap_or(kept.len());
    let from = kept[..host_end].rfind('@').map_or(0, |i| i + 1);
    format!("{before}{}{closing}", &kept[from..])
}

/// What a line says of an error. Only this file makes one.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Why(String);

/// An error as the log may show it. A `String` is a text whose origin is
/// not known, so only its length is said: hand over the error itself.
pub trait Reason {
    fn why(&self) -> Why;
}

fn not_logged(text: &str) -> String {
    format!("(a text of {} characters, not logged)", text.chars().count())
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
impl Reason for anyhow::Error {
    fn why(&self) -> Why {
        // A sentence with nothing in it is a literal of ours, also as the
        // outermost context.
        let mut said: Vec<String> = self.downcast_ref::<&'static str>().map(|s| s.to_string()).into_iter().collect();
        for e in self.chain() {
            match known(e) {
                Some(text) if !said.contains(&text) => said.push(text),
                Some(_) => {}
                // The literal above is this link's own text.
                None if said.len() == 1 && said[0] == e.to_string() => {}
                None => {
                    let text = not_logged(&e.to_string());
                    // One such note is enough.
                    if !said.iter().any(|s| s.starts_with("(a text of")) {
                        said.push(text);
                    }
                }
            }
        }
        Why(said.join(": "))
    }
}

/// An error whose words are ours (`ours`) up to where another program's
/// begin (`theirs`: a model's answer, an agent's output). It reads as both
/// together everywhere but in the log, which gets the first.
#[derive(Debug, Clone, PartialEq)]
pub struct Told {
    pub ours: String,
    pub theirs: String,
}

impl std::fmt::Display for Told {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}{}", self.ours, self.theirs)
    }
}
impl std::error::Error for Told {}

/// `Told` as an error to return.
pub fn told(ours: impl Into<String>, theirs: impl Into<String>) -> anyhow::Error {
    Told { ours: ours.into(), theirs: theirs.into() }.into()
}

/// What may be said of an error of a type we know, without a text it took
/// from elsewhere; `None`: not known.
fn known(e: &(dyn std::error::Error + 'static)) -> Option<String> {
    if let Some(t) = e.downcast_ref::<Told>() {
        let ours = t.ours.trim_end().trim_end_matches(':');
        return Some(if t.theirs.is_empty() { ours.to_string() } else { format!("{ours} {}", not_logged(&t.theirs)) });
    }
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
        for l in [warn("a.b", "m").setting("model", forged), warn("a.b", "m").repository(forged), warn("a.b", "m").one_of("job", forged, &["review"]), warn("a.b", "m").reason(told(forged, forged))] {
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
        assert_eq!(of(told("chat request failed (500): ", planted)), "chat request failed (500) (a text of 7 characters, not logged)");
        assert_eq!(told("a: ", planted).to_string(), "a: PLANTED");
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
        assert_eq!(all[1], "reading the reply: (a text of 13 characters, not logged)");
        assert!(all[2].contains("not the JSON expected (line 1"), "{}", all[2]);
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
