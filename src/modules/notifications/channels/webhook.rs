//! Any other tool: a signed JSON POST (docs/notifications.md has the shape
//! and how a receiver checks it). `X-Reviewer-Signature` is `sha256=` and
//! the HMAC-SHA256, in hexadecimal, of the timestamp, a dot and the exact
//! body; the timestamp is in `X-Reviewer-Timestamp`, so that an old request
//! cannot be sent again. `X-Reviewer-Delivery` is the same in each try, for
//! the receiver to drop a repeat by.

use super::{address, client, post, Answer, Channel, Env, Sending, Setup};
use crate::modules::notifications::words::{self, Message};
use hmac::{Hmac, KeyInit, Mac};
use reqwest::{Client, Url};
use sha2::Sha256;
use std::fmt::Write as _;
use uuid::Uuid;

const URL: &str = "REVIEWER_NOTIFY_WEBHOOK_URL";
const SECRET: &str = "REVIEWER_NOTIFY_WEBHOOK_SECRET";
const MIN_SECRET_CHARS: usize = 32;

pub struct Webhook(Result<(Url, String, Client), Setup>);

impl Webhook {
    pub fn from_env(env: &Env) -> Webhook {
        Webhook(env.all([URL, SECRET]).and_then(|[url, secret]| {
            let url = address(URL, &url)?;
            if secret.chars().count() < MIN_SECRET_CHARS {
                return Err(Setup::Wrong(SECRET, "it is shorter than 32 characters: make one with `openssl rand -hex 32`"));
            }
            let client = client(URL, &url)?;
            Ok((url, secret, client))
        }))
    }
}

pub(super) fn signature(secret: &str, timestamp: i64, body: &str) -> String {
    let mut out = String::from("sha256=");
    // An HMAC takes a key of any length.
    if let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(secret.as_bytes()) {
        mac.update(format!("{timestamp}.").as_bytes());
        mac.update(body.as_bytes());
        mac.finalize().into_bytes().iter().for_each(|b| {
            let _ = write!(out, "{b:02x}");
        });
    }
    out
}

impl Channel for Webhook {
    fn name(&self) -> &'static str {
        "webhook"
    }
    fn label(&self) -> &'static str {
        "Webhook"
    }
    fn setup(&self) -> Setup {
        self.0.as_ref().err().cloned().unwrap_or(Setup::Ready)
    }
    fn knows_repeats(&self) -> bool {
        true
    }
    fn send<'a>(&'a self, id: Uuid, message: &'a Message) -> Sending<'a> {
        Box::pin(async move {
            let Ok((url, secret, client)) = &self.0 else { return Answer::Refused(None, "The webhook is not set up.") };
            let body = words::json(id, message).to_string();
            let now = chrono::Utc::now().timestamp();
            let request = client
                .post(url.clone())
                .header("Content-Type", "application/json")
                .header("X-Reviewer-Delivery", id.to_string())
                .header("X-Reviewer-Timestamp", now.to_string())
                .header("X-Reviewer-Signature", signature(secret, now, &body))
                .body(body);
            match post(request).await {
                Ok(got) => got.answer(match got.status.as_u16() {
                    401 | 403 => "The receiver did not accept the signature: both sides need the same secret, and clocks that agree.",
                    404 | 410 => "There is nothing at that address: look at REVIEWER_NOTIFY_WEBHOOK_URL.",
                    _ => "The receiver refused the message.",
                }),
                Err(answer) => answer,
            }
        })
    }
}

#[cfg(test)]
mod tests {
    /// The example of docs/notifications.md, worked out there with openssl.
    #[test]
    fn the_signature_is_the_documented_one() {
        let got = super::signature("0123456789abcdef0123456789abcdef", 1_766_480_000, r#"{"id":"x"}"#);
        assert_eq!(got, "sha256=eefb609c6e14ac9e565f5f7877ef9a2641686634dea16c3d9fedf1deb838d0c5");
        assert!(include_str!("../../../../docs/notifications.md").contains(&got));
    }
}
