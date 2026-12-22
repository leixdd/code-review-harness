//! What GitHub sends to a webhook, before anything is done with it
//! (decision 0040): the signature over the raw body, and the few words read
//! from a body whose signature is right. No request, no table, no clock.
//!
//! A payload is only ever a hint: which event, which repository, which pull
//! request, which comment answers another. Everything a review or an answer
//! depends on is asked of GitHub again, so nothing here reads a title, a
//! branch, a commit, a comment's text or an author.

use anyhow::{bail, Result};
use axum::http::HeaderMap;
use hmac::{Hmac, KeyInit, Mac};
use serde::de::IgnoredAny;
use serde::Deserialize;
use sha2::Sha256;
use std::ffi::OsString;
use uuid::Uuid;

/// The least characters a secret has.
pub const MIN_SECRET_CHARS: usize = 32;

const SECRET: &str = "REVIEWER_WEBHOOK_SECRET";
const PREVIOUS: &str = "REVIEWER_WEBHOOK_SECRET_PREVIOUS";

/// What GitHub signs its deliveries with, from the environment only: the
/// one in use and, while it is being changed, the one before. Never shown:
/// its `Debug` says how many there are.
#[derive(Clone, Default)]
pub struct Secrets {
    current: Option<String>,
    previous: Option<String>,
}

impl std::fmt::Debug for Secrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Secrets({} set)", self.current.iter().chain(&self.previous).count())
    }
}

impl Secrets {
    /// An error names the variable, never what is in it.
    pub fn from_env(env: &dyn Fn(&str) -> Option<OsString>) -> Result<Secrets> {
        let read = |name: &str| -> Result<Option<String>> {
            let Some(value) = env(name).filter(|v| !v.is_empty()) else { return Ok(None) };
            let Ok(value) = value.into_string() else { bail!("{name} is not text") };
            // GitHub signs with exactly what is typed there.
            if value.trim() != value {
                bail!("{name} begins or ends with a blank or a line break: set exactly what GitHub's Secret field has");
            }
            if value.chars().count() < MIN_SECRET_CHARS {
                bail!("{name} is shorter than {MIN_SECRET_CHARS} characters: make one with `openssl rand -hex 32`");
            }
            Ok(Some(value))
        };
        let secrets = Secrets { current: read(SECRET)?, previous: read(PREVIOUS)? };
        if secrets.current.is_none() && secrets.previous.is_some() {
            bail!("{PREVIOUS} is set without {SECRET}: it is only for the time both are in use");
        }
        Ok(secrets)
    }

    /// Whether webhooks are on.
    pub fn any(&self) -> bool {
        self.current.is_some()
    }

    pub fn two(&self) -> bool {
        self.previous.is_some()
    }

    /// Whether the signature was made over exactly these bytes with one of
    /// the secrets. Compared in constant time, both always.
    pub fn signed(&self, signature: &Signature, body: &[u8]) -> bool {
        let with = |secret: &Option<String>| {
            secret.as_ref().is_some_and(|s| {
                // An HMAC takes a key of any length.
                Hmac::<Sha256>::new_from_slice(s.as_bytes()).is_ok_and(|mut mac| {
                    mac.update(body);
                    mac.verify_slice(&signature.0).is_ok()
                })
            })
        };
        with(&self.current) | with(&self.previous)
    }

    #[cfg(test)]
    pub fn of(current: &str, previous: Option<&str>) -> Secrets {
        Secrets { current: Some(current.into()), previous: previous.map(str::to_string) }
    }
}

/// `X-Hub-Signature-256` as sent, not yet compared with anything.
pub struct Signature([u8; 32]);

impl Signature {
    /// `sha256=` and 64 hex digits, once; anything else, GitHub's older
    /// SHA-1 header alone included, is no signature.
    pub fn of(headers: &HeaderMap) -> Option<Signature> {
        let hex = one(headers, "x-hub-signature-256")?.strip_prefix("sha256=")?.as_bytes();
        if hex.len() != 64 {
            return None;
        }
        let digit = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
        let mut out = [0u8; 32];
        for (byte, pair) in out.iter_mut().zip(hex.chunks_exact(2)) {
            *byte = digit(pair[0])? << 4 | digit(pair[1])?;
        }
        Some(Signature(out))
    }
}

/// A header given exactly once, as text.
fn one<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut all = headers.get_all(name).iter();
    let first = all.next()?;
    all.next().is_none().then(|| first.to_str().ok()).flatten()
}

/// What a delivery asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asks {
    /// To look at the pull request it names now.
    Look,
    /// To look at the review comment with this id, written in a thread.
    Reply(i64),
    /// Nothing: GitHub trying the address out.
    Ping,
    /// Nothing: an event or an action no review depends on.
    Nothing,
}

/// All that is taken from a delivery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delivery {
    pub id: Uuid,
    pub event: String,
    pub action: Option<String>,
    /// `owner/name`, checked; always there with `Look` and `Reply`.
    pub repository: Option<String>,
    /// Always there with `Look` and `Reply`.
    pub number: Option<i32>,
    pub asks: Asks,
}

#[derive(Deserialize)]
struct Named {
    full_name: String,
}

#[derive(Deserialize)]
struct AnyEvent {
    repository: Option<Named>,
}

#[derive(Deserialize)]
struct PullRequestEvent {
    action: String,
    number: i64,
    repository: Named,
    changes: Option<Changes>,
}

#[derive(Deserialize)]
struct ReviewCommentEvent {
    action: String,
    repository: Named,
    pull_request: Numbered,
    comment: Comment,
}

#[derive(Deserialize)]
struct Numbered {
    number: i64,
}

#[derive(Deserialize)]
struct Comment {
    id: i64,
    /// There when it was written in a thread.
    in_reply_to_id: Option<IgnoredAny>,
}

#[derive(Deserialize)]
struct Changes {
    /// There when the branch the pull request merges into was changed.
    base: Option<IgnoredAny>,
}

/// `owner/name` and nothing `parse_repo` would have to put right.
fn repository(name: &str) -> Option<String> {
    crate::shared::github::parse_repo(name).ok().filter(|n| n == name)
}

/// A word of GitHub's, as `pull_request` or `ready_for_review`.
fn word(s: &str) -> Option<String> {
    (!s.is_empty() && s.len() <= 60 && s.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')).then(|| s.to_string())
}

fn number(n: i64) -> Option<i32> {
    i32::try_from(n).ok().filter(|n| *n > 0)
}

const NO_REPOSITORY: &str = "The payload's repository is not owner/name.";
const NO_NUMBER: &str = "The payload's pull request number is not one.";
const NO_ACTION: &str = "The payload's action is not one.";

/// A delivery whose signature is right, read. An error is a sentence for
/// GitHub's own list of deliveries, where whoever sets the webhook up sees it.
pub fn read(headers: &HeaderMap, body: &[u8]) -> Result<Delivery, &'static str> {
    let id = one(headers, "x-github-delivery").filter(|s| s.len() == 36).and_then(|s| Uuid::parse_str(s).ok()).ok_or("X-GitHub-Delivery is missing or is not an id.")?;
    let event = one(headers, "x-github-event").and_then(word).ok_or("X-GitHub-Event is missing or is not an event's name.")?;
    let json = one(headers, "content-type").and_then(|t| t.split(';').next()).is_some_and(|t| t.trim().eq_ignore_ascii_case("application/json"));
    if !json {
        return Err("Set this webhook's content type to application/json.");
    }
    let mut delivery = Delivery { id, event, action: None, repository: None, number: None, asks: Asks::Nothing };
    if delivery.event == "pull_request_review_comment" {
        let e: ReviewCommentEvent = serde_json::from_slice(body).map_err(|_| "The payload is not a pull_request_review_comment event.")?;
        delivery.repository = Some(repository(&e.repository.full_name).ok_or(NO_REPOSITORY)?);
        delivery.number = Some(number(e.pull_request.number).ok_or(NO_NUMBER)?);
        let action = word(&e.action).ok_or(NO_ACTION)?;
        if action == "created" && e.comment.in_reply_to_id.is_some() && e.comment.id > 0 {
            delivery.asks = Asks::Reply(e.comment.id);
        }
        delivery.action = Some(action);
        return Ok(delivery);
    }
    if delivery.event != "pull_request" {
        match serde_json::from_slice::<AnyEvent>(body) {
            Ok(e) => delivery.repository = e.repository.and_then(|r| repository(&r.full_name)),
            // Another shape is another event's affair; text that is no JSON is not.
            Err(e) if e.is_data() => {}
            Err(_) => return Err("The payload is not valid JSON."),
        }
        if delivery.event == "ping" {
            delivery.asks = Asks::Ping;
        }
        return Ok(delivery);
    }
    let e: PullRequestEvent = serde_json::from_slice(body).map_err(|_| "The payload is not a pull_request event.")?;
    delivery.repository = Some(repository(&e.repository.full_name).ok_or(NO_REPOSITORY)?);
    delivery.number = Some(number(e.number).ok_or(NO_NUMBER)?);
    let action = word(&e.action).ok_or(NO_ACTION)?;
    let look = match action.as_str() {
        "opened" | "reopened" | "synchronize" | "ready_for_review" => true,
        "edited" => e.changes.is_some_and(|c| c.base.is_some()),
        _ => false,
    };
    delivery.action = Some(action);
    if look {
        delivery.asks = Asks::Look;
    }
    Ok(delivery)
}

#[cfg(test)]
pub fn sign(secret: &str, body: &[u8]) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).unwrap();
    mac.update(body);
    format!("sha256={}", mac.finalize().into_bytes().iter().map(|b| format!("{b:02x}")).collect::<String>())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ID: &str = "72d3162e-cc78-11e3-81ab-4c9367dc0958";
    const KEY: &str = "a secret made up for these tests only";

    fn headers(list: &[(&'static str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in list {
            h.append(*k, v.parse().unwrap());
        }
        h
    }
    fn signature(value: &str) -> Option<Signature> {
        Signature::of(&headers(&[("x-hub-signature-256", value)]))
    }

    /// GitHub's published example (docs.github.com, "Validating webhook
    /// deliveries", "Testing the webhook payload validation").
    #[test]
    fn githubs_own_test_vector_is_accepted() {
        let github = Secrets::of("It's a Secret to Everybody", None);
        let s = signature("sha256=757107ea0eb2509fc211221cce984b8a37570b6d7586c22c46f4379c8b043e17").unwrap();
        assert!(github.signed(&s, b"Hello, World!"));
        assert!(!github.signed(&s, b"Hello, World"));
        assert!(!Secrets::of("It's a secret to Everybody", None).signed(&s, b"Hello, World!"));
    }

    #[test]
    fn only_a_whole_sha256_header_given_once_is_a_signature() {
        let good = sign(KEY, b"x");
        assert!(signature(&good).is_some());
        let hex = &good[7..];
        for bad in ["", "sha256=", hex, &format!("sha1={}", &hex[..40]), &format!("sha256={}", &hex[..63]), &format!("sha256={hex}0"), &format!("sha256= {hex}"), &format!("SHA256={hex}"), &format!("sha256={}g", &hex[..63]), &format!("sha256=+{}", &hex[..63]), &format!("{good},{good}")] {
            assert!(signature(bad).is_none(), "{bad}");
        }
        assert!(Signature::of(&headers(&[])).is_none());
        // GitHub's older header alone.
        assert!(Signature::of(&headers(&[("x-hub-signature", "sha1=01dc10d0c83e72ed246219cdd91669667fe2ca59")])).is_none());
        // Two of them: which one was meant is anyone's guess.
        assert!(Signature::of(&headers(&[("x-hub-signature-256", &good), ("x-hub-signature-256", &good)])).is_none());
        // Not ASCII.
        let mut h = HeaderMap::new();
        h.insert("x-hub-signature-256", axum::http::HeaderValue::from_bytes(&[b"sha256=".as_slice(), &[0xc3; 64]].concat()).unwrap());
        assert!(Signature::of(&h).is_none());
    }

    #[test]
    fn both_secrets_are_accepted_while_one_is_being_changed() {
        let old = "the one before, also made up for tests";
        let s = |key: &str| signature(&sign(key, b"body")).unwrap();
        let both = Secrets::of(KEY, Some(old));
        assert!(both.signed(&s(KEY), b"body") && both.signed(&s(old), b"body"));
        assert!(!both.signed(&s("a third one"), b"body") && !both.signed(&s(old), b"bodY"));
        assert!(!Secrets::of(KEY, None).signed(&s(old), b"body"));
        // No secret signs nothing, not even an empty one.
        assert!(!Secrets::default().signed(&s(""), b"body"));
    }

    #[test]
    fn a_secret_is_long_enough_exact_and_never_shown() {
        let env = |current: Option<&str>, previous: Option<&str>| {
            let (c, p) = (current.map(OsString::from), previous.map(OsString::from));
            Secrets::from_env(&move |name| if name == SECRET { c.clone() } else if name == PREVIOUS { p.clone() } else { None })
        };
        assert!(!env(None, None).unwrap().any() && !env(Some(""), Some("")).unwrap().any());
        let one = env(Some(KEY), None).unwrap();
        assert!(one.any() && !one.two() && env(Some(KEY), Some(KEY)).unwrap().two());
        assert_eq!(format!("{one:?}"), "Secrets(1 set)");
        for (current, previous, says) in [
            (Some("short but secret"), None, "shorter than 32"),
            (Some(KEY), Some("short but secret"), "REVIEWER_WEBHOOK_SECRET_PREVIOUS is shorter"),
            (Some("a secret made up for these tests only\n"), None, "line break"),
            (None, Some(KEY), "is set without"),
        ] {
            let e = env(current, previous).unwrap_err().to_string();
            assert!(e.contains(says) && !e.contains("secret made up") && !e.contains("but secret"), "{e}");
        }
    }

    fn event(event: &str, body: serde_json::Value) -> Result<Delivery, &'static str> {
        read(&headers(&[("x-github-delivery", ID), ("x-github-event", event), ("content-type", "application/json")]), body.to_string().as_bytes())
    }

    #[test]
    fn a_pull_request_event_gives_its_repository_and_number_and_nothing_else() {
        let body = |action: &str| json!({"action": action, "number": 12, "pull_request": {"title": "TITLE", "head": {"sha": "abc"}}, "repository": {"full_name": "Ann/Shop.js", "private": true}, "sender": {"login": "ann"}});
        for action in ["opened", "reopened", "synchronize", "ready_for_review"] {
            let d = event("pull_request", body(action)).unwrap();
            assert_eq!(d, Delivery { id: ID.parse().unwrap(), event: "pull_request".into(), action: Some(action.into()), repository: Some("Ann/Shop.js".into()), number: Some(12), asks: Asks::Look });
        }
        for action in ["closed", "labeled", "assigned", "converted_to_draft", "review_requested", "edited", "locked", "dequeued"] {
            assert_eq!(event("pull_request", body(action)).unwrap().asks, Asks::Nothing, "{action}");
        }
        // Edited: only when the base branch changed.
        let edited = |changes: serde_json::Value| {
            let mut b = body("edited");
            b["changes"] = changes;
            event("pull_request", b).unwrap().asks
        };
        assert_eq!(edited(json!({"base": {"ref": {"from": "main"}, "sha": {"from": "abc"}}})), Asks::Look);
        assert_eq!(edited(json!({"title": {"from": "x"}})), Asks::Nothing);
        assert_eq!(edited(json!({"base": null})), Asks::Nothing);
    }

    #[test]
    fn every_other_event_asks_for_nothing() {
        let ping = event("ping", json!({"zen": "Keep it logically awesome.", "hook_id": 1, "repository": {"full_name": "ann/shop"}})).unwrap();
        assert_eq!((ping.asks, ping.repository.as_deref(), ping.number), (Asks::Ping, Some("ann/shop"), None));
        // An organisation's ping names no repository.
        assert_eq!(event("ping", json!({"zen": "x"})).unwrap().asks, Asks::Ping);
        for other in ["push", "pull_request_review", "check_run", "issues", "pull_request_target"] {
            let d = event(other, json!({"action": "opened", "number": 12, "repository": {"full_name": "ann/shop"}})).unwrap();
            assert_eq!((d.asks, d.number), (Asks::Nothing, None), "{other}");
        }
        assert_eq!(event("push", json!({"repository": "not an object"})).unwrap().repository, None);
        assert_eq!(event("push", json!({"repository": {"full_name": "<b>x</b>/y"}})).unwrap().repository, None);
    }

    #[test]
    fn what_is_not_as_github_sends_it_is_refused_with_a_sentence() {
        let good = json!({"action": "opened", "number": 12, "repository": {"full_name": "ann/shop"}});
        let with = |key: &str, value: serde_json::Value| {
            let mut b = good.clone();
            b[key] = value;
            event("pull_request", b)
        };
        for name in ["shop", "ann/shop/x", "https://github.com/ann/shop", "ann/shop.git", " ann/shop", "ann/shop/", "ann/../x", "ann/sh op", "ann/shop?x", "ann/shop#1", "ann/\u{0}", ""] {
            assert!(with("repository", json!({"full_name": name})).is_err(), "{name:?}");
        }
        for number in [json!(0), json!(-1), json!(1.5), json!("12"), json!(null), json!(4_294_967_297i64), json!([12])] {
            assert!(with("number", number.clone()).is_err(), "{number}");
        }
        for action in [json!("Opened"), json!("opened; drop"), json!(""), json!(null), json!("x".repeat(61))] {
            assert!(with("action", action.clone()).is_err(), "{action}");
        }
        assert!(event("pull_request", json!({"action": "opened"})).is_err() && event("pull_request", json!([])).is_err());
        // Which of two is meant is not guessed.
        let h = |id: &str, event: &str, kind: &str| headers(&[("x-github-delivery", id), ("x-github-event", event), ("content-type", kind)]);
        let twice = br#"{"action": "opened", "number": 12, "number": 13, "repository": {"full_name": "ann/shop"}}"#;
        assert!(read(&h(ID, "pull_request", "application/json"), twice).is_err());
        let body = good.to_string();
        assert!(read(&h(ID, "pull_request", "application/json; charset=utf-8"), body.as_bytes()).is_ok());
        assert_eq!(read(&h(ID, "pull_request", "application/x-www-form-urlencoded"), body.as_bytes()).unwrap_err(), "Set this webhook's content type to application/json.");
        for id in ["", "12", "72d3162ecc7811e381ab4c9367dc0958", "{72d3162e-cc78-11e3-81ab-4c9367dc09}"] {
            assert!(read(&h(id, "ping", "application/json"), b"{}").is_err(), "{id}");
        }
        for name in ["", "Pull_Request", "pull request", "<b>"] {
            assert!(read(&h(ID, name, "application/json"), b"{}").is_err(), "{name}");
        }
        assert!(read(&h(ID, "ping", "application/json"), b"zen=x").is_err());
    }

    #[test]
    fn a_comment_event_names_a_reply_and_nothing_it_says_is_used() {
        let body = |action: &str, comment: serde_json::Value| json!({"action": action, "comment": comment, "pull_request": {"number": 12}, "repository": {"full_name": "ann/shop"}});
        let reply = json!({"id": 77, "in_reply_to_id": 5, "body": "BODY"});
        let d = event("pull_request_review_comment", body("created", reply.clone())).unwrap();
        assert_eq!((d.asks, d.number, d.repository.as_deref()), (Asks::Reply(77), Some(12), Some("ann/shop")));
        for (action, comment) in [("edited", reply.clone()), ("deleted", reply), ("created", json!({"id": 77})), ("created", json!({"id": 77, "in_reply_to_id": null}))] {
            assert_eq!(event("pull_request_review_comment", body(action, comment)).unwrap().asks, Asks::Nothing, "{action}");
        }
        assert!(event("pull_request_review_comment", body("created", json!({"in_reply_to_id": 5}))).map_or(true, |d| d.asks == Asks::Nothing));
    }
}
