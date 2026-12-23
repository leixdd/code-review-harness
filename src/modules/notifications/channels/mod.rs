//! Where a message can go. A channel is one file with one `Channel` and one
//! line in `Channels::from_env`; it says whether it is set up and sends one
//! message, once. When to send, to try again or to give up is `sender.rs`'s.
//!
//! Every address, token and password comes from the server's environment
//! and stays in the channel: none is in an `Answer`, whose words are fixed
//! here, or in a `Debug`. An address is https, or on this machine; a
//! redirect is refused, not followed.

mod email;
mod line;
mod slack;
mod webhook;

use super::words::Message;
use chrono::{DateTime, Utc};
use reqwest::{redirect, Client, ClientBuilder, RequestBuilder, StatusCode, Url};
use std::ffi::OsString;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

/// The longest one try may take.
pub const SEND_WITHIN: Duration = Duration::from_secs(15);

/// Whether a channel can be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Setup {
    Ready,
    /// None of its variables, or not all, are set: those missing.
    Missing(Vec<&'static str>),
    /// One is set and cannot be used: which, and why, never its value.
    Wrong(&'static str, &'static str),
}

/// What came of one try. The words are ours and fixed: nothing a service
/// answered is repeated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// The service took it.
    Taken,
    /// It will not take it, however often it is asked.
    Refused(Option<u16>, &'static str),
    /// It did not take it now, and may later (after so many seconds).
    Later(Option<u16>, Option<u64>, &'static str),
    /// It was sent and no answer came: it may have arrived.
    Unknown(&'static str),
}

pub type Sending<'a> = Pin<Box<dyn Future<Output = Answer> + Send + 'a>>;

pub trait Channel: Send + Sync {
    /// Its name in the API, the tables and the metrics.
    fn name(&self) -> &'static str;
    /// Its name for people.
    fn label(&self) -> &'static str;
    fn setup(&self) -> Setup;
    /// Whether the receiver tells a repeat by its id, so that one with no
    /// answer can safely be sent again.
    fn knows_repeats(&self) -> bool;
    /// One try. `id` is the same in each try of one message.
    fn send<'a>(&'a self, id: Uuid, message: &'a Message) -> Sending<'a>;
}

/// The channels, in the order they are shown.
#[derive(Clone)]
pub struct Channels(pub Vec<Arc<dyn Channel>>);

impl std::fmt::Debug for Channels {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.0.iter().map(|c| c.name())).finish()
    }
}

impl Channels {
    /// Read once, at the start. What is missing or wrong switches off that
    /// channel only, and is shown.
    pub fn from_env(env: &dyn Fn(&str) -> Option<OsString>) -> Channels {
        let env = Env(env);
        Channels(vec![Arc::new(slack::Slack::from_env(&env)), Arc::new(line::Line::from_env(&env)), Arc::new(email::Email::from_env(&env)), Arc::new(webhook::Webhook::from_env(&env))])
    }

    pub fn get(&self, name: &str) -> Option<&Arc<dyn Channel>> {
        self.0.iter().find(|c| c.name() == name)
    }

    pub fn ready(&self) -> impl Iterator<Item = &Arc<dyn Channel>> {
        self.0.iter().filter(|c| c.setup() == Setup::Ready)
    }
}

/// The environment, as the channels read it.
struct Env<'a>(&'a dyn Fn(&str) -> Option<OsString>);

impl Env<'_> {
    /// Blank is not set. A line break at an end (a secret read from a file)
    /// is not part of the value; one inside makes it unusable.
    fn text(&self, name: &'static str) -> Result<Option<String>, Setup> {
        let Some(raw) = (self.0)(name) else { return Ok(None) };
        let value = raw.into_string().map_err(|_| Setup::Wrong(name, "it is not text"))?;
        let value = value.trim();
        if value.chars().any(char::is_control) {
            return Err(Setup::Wrong(name, "it has a line break or another control character in it"));
        }
        Ok((!value.is_empty()).then(|| value.to_string()))
    }

    /// All of them, or which are missing.
    fn all<const N: usize>(&self, names: [&'static str; N]) -> Result<[String; N], Setup> {
        let mut values = Vec::new();
        let mut missing = Vec::new();
        for name in names {
            match self.text(name)? {
                Some(v) => values.push(v),
                None => missing.push(name),
            }
        }
        <[String; N]>::try_from(values).map_err(|_| Setup::Missing(missing))
    }
}

/// Only this machine: `localhost` or a loopback address, as written.
fn is_loopback(host: &str) -> bool {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    host.eq_ignore_ascii_case("localhost") || host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// An address a request may go to: https, or http on this machine.
fn address(name: &'static str, value: &str) -> Result<Url, Setup> {
    let url = Url::parse(value).map_err(|_| Setup::Wrong(name, "it is not an address (https://...)"))?;
    let here = url.host_str().is_some_and(is_loopback);
    if url.scheme() != "https" && !(url.scheme() == "http" && here) {
        return Err(Setup::Wrong(name, "it must begin with https://"));
    }
    if url.host_str().is_none_or(str::is_empty) || !url.username().is_empty() || url.password().is_some() || url.fragment().is_some() {
        return Err(Setup::Wrong(name, "it must have a host, and no user, password or # part"));
    }
    Ok(url)
}

/// The client for one address, given in this variable.
fn client(name: &'static str, to: &Url) -> Result<Client, Setup> {
    let builder = Client::builder().redirect(redirect::Policy::none()).timeout(SEND_WITHIN).connect_timeout(Duration::from_secs(8)).user_agent("reviewer");
    let builder = if to.host_str().is_some_and(is_loopback) { builder.no_proxy() } else { builder };
    built(name, builder)
}

/// Another client would follow redirects and wait without end: with none,
/// the channel is off.
fn built(name: &'static str, builder: ClientBuilder) -> Result<Client, Setup> {
    builder.build().map_err(|_| Setup::Wrong(name, "this machine cannot make a connection of the kind it needs: look at the certificates it trusts"))
}

/// What a request came to: a status with the start of the body, only to be
/// compared with fixed words, or that it was not or may have been taken.
struct Got {
    status: StatusCode,
    after: Option<u64>,
    body: String,
}

/// The most of an answer that is read.
const ANSWER_BYTES: usize = 4096;

async fn post(request: RequestBuilder) -> Result<Got, Answer> {
    let mut res = request.send().await.map_err(|e| {
        if e.is_connect() || e.is_builder() {
            Answer::Later(None, None, "The service could not be reached: look at the address, and at what this server may connect to.")
        } else {
            Answer::Unknown("No answer came in time, so it may have arrived.")
        }
    })?;
    let after = res.headers().get(reqwest::header::RETRY_AFTER).and_then(|v| v.to_str().ok()).and_then(|v| retry_after(v, Utc::now()));
    let mut body = Vec::new();
    // The status has said it: a body that does not come changes nothing.
    while body.len() < ANSWER_BYTES {
        match tokio::time::timeout(Duration::from_secs(3), res.chunk()).await {
            Ok(Ok(Some(chunk))) => body.extend_from_slice(&chunk[..chunk.len().min(ANSWER_BYTES - body.len())]),
            _ => break,
        }
    }
    Ok(Got { status: res.status(), after, body: String::from_utf8_lossy(&body).into_owned() })
}

/// Seconds, or a date.
fn retry_after(value: &str, now: DateTime<Utc>) -> Option<u64> {
    let value = value.trim();
    value.parse().ok().or_else(|| DateTime::parse_from_rfc2822(value).ok().map(|t| (t.with_timezone(&Utc) - now).num_seconds().max(0) as u64))
}

impl Got {
    /// What every service means by a status; the words of `refused` for one
    /// that asking again does not change.
    fn answer(&self, refused: &'static str) -> Answer {
        let code = Some(self.status.as_u16());
        match self.status.as_u16() {
            200..=299 => Answer::Taken,
            300..=399 => Answer::Refused(code, "It answered with another address (a redirect), which is not followed: set the final address."),
            429 => Answer::Later(code, self.after, "It asked to wait: too many messages."),
            408 | 425 => Answer::Later(code, self.after, "It asked to try again."),
            500..=599 => Answer::Later(code, self.after, "The service had trouble of its own."),
            _ => Answer::Refused(code, refused),
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use serde_json::Value;
    use std::collections::HashMap;

    pub fn env(set: &[(&str, &str)]) -> Channels {
        let set: HashMap<String, String> = set.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        Channels::from_env(&|name| set.get(name).map(OsString::from))
    }

    /// A title as each channel puts it into its message.
    pub fn forms(title: &str) -> Vec<String> {
        use crate::modules::notifications::{model::{Facts, Kind}, words};
        let m = Message::of(&[(Kind::Findings, Facts { titles: vec![title.to_string()], ..Facts::default() })], None);
        let own = |v: Value, at: &str| v.pointer(at).and_then(Value::as_str).unwrap().split_once("\n- ").unwrap().1.to_string();
        vec![
            // Slack shows these three as the signs they stand for, and acts on none.
            own(slack::body(&m), "/text").replace("&lt;", "(").replace("&gt;", ")").replace("&amp;", "&"),
            own(line::body("C1", &m), "/messages/0/text"),
            // A mail's text, and the webhook's.
            words::text(&m, 100_000, str::len).split_once("\n- ").unwrap().1.to_string(),
            own(words::json(Uuid::nil(), &m), "/text"),
        ]
    }

    fn setup(channel: &str, set: &[(&str, &str)]) -> Setup {
        env(set).get(channel).unwrap().setup()
    }

    #[test]
    fn nothing_set_is_said_by_the_variables_missing() {
        let all = env(&[]);
        assert_eq!(all.ready().count(), 0);
        assert_eq!(all.0.iter().map(|c| c.name()).collect::<Vec<_>>(), crate::server::counters::CHANNELS);
        assert_eq!(setup("line", &[("REVIEWER_NOTIFY_LINE_TOKEN", "t")]), Setup::Missing(vec!["REVIEWER_NOTIFY_LINE_TO"]));
        assert_eq!(setup("slack", &[("REVIEWER_NOTIFY_SLACK_URL", " \n")]), Setup::Missing(vec!["REVIEWER_NOTIFY_SLACK_URL"]));
    }

    #[test]
    fn an_address_is_https_or_this_machine_and_slacks_is_slacks() {
        let slack = |url: &str| setup("slack", &[("REVIEWER_NOTIFY_SLACK_URL", url)]);
        for good in ["https://hooks.slack.com/services/T0/B0/x", "https://hooks.slack-gov.com/services/T0/B0/x", "http://127.0.0.1:8078/slack", "http://localhost:1/x\n", "http://[::1]:9/x"] {
            assert_eq!(slack(good), Setup::Ready, "{good}");
        }
        for bad in ["http://hooks.slack.com/services/x", "https://hooks.slack.com.evil.example/x", "https://evil.example/hooks.slack.com", "https://u:p@hooks.slack.com/x", "ftp://127.0.0.1/x", "http://127.0.0.1.evil.example/x", "http://10.0.0.1/x", "hooks.slack.com/x", "https://hooks.slack.com/a\nb"] {
            assert!(matches!(slack(bad), Setup::Wrong("REVIEWER_NOTIFY_SLACK_URL", _)), "{bad}");
        }
        let hook = |url: &str, secret: &str| setup("webhook", &[("REVIEWER_NOTIFY_WEBHOOK_URL", url), ("REVIEWER_NOTIFY_WEBHOOK_SECRET", secret)]);
        assert_eq!(hook("https://tools.example/hook", &"k".repeat(32)), Setup::Ready);
        assert!(matches!(hook("https://tools.example/hook", "short"), Setup::Wrong("REVIEWER_NOTIFY_WEBHOOK_SECRET", _)));
        assert!(matches!(hook("http://tools.example/hook", &"k".repeat(32)), Setup::Wrong("REVIEWER_NOTIFY_WEBHOOK_URL", _)));
    }

    #[test]
    fn a_client_that_cannot_be_made_switches_the_channel_off() {
        // A header with a line break in it is one way to fail that a test has.
        assert!(matches!(built("X", Client::builder().user_agent("a\nb")), Err(Setup::Wrong("X", _))));
        assert!(built("X", Client::builder()).is_ok());
        for source in [include_str!("mod.rs").split("#[cfg(test)]").next().unwrap(), include_str!("slack.rs"), include_str!("line.rs"), include_str!("webhook.rs"), include_str!("email.rs")] {
            assert!(!source.contains("Client::new") && !source.contains("Client::default") && !source.contains("build().unwrap"));
        }
    }

    #[test]
    fn retry_after_is_seconds_or_a_date() {
        let now = DateTime::parse_from_rfc3339("2026-12-23T10:00:00Z").unwrap().with_timezone(&Utc);
        assert_eq!((retry_after("30", now), retry_after("Wed, 23 Dec 2026 10:01:00 GMT", now), retry_after("Wed, 23 Dec 2026 09:00:00 GMT", now), retry_after("soon", now)), (Some(30), Some(60), Some(0), None));
    }

    #[test]
    fn a_status_says_whether_it_is_worth_another_try() {
        let of = |status| Got { status: StatusCode::from_u16(status).unwrap(), after: Some(9), body: String::new() }.answer("no");
        assert_eq!((of(200), of(204)), (Answer::Taken, Answer::Taken));
        assert!(matches!(of(429), Answer::Later(Some(429), Some(9), _)) && matches!(of(503), Answer::Later(..)));
        assert!(matches!(of(302), Answer::Refused(Some(302), _)) && matches!(of(400), Answer::Refused(Some(400), "no")) && matches!(of(410), Answer::Refused(..)));
    }
}
