//! Slack, by an incoming webhook: one address, made for one channel, that
//! takes `{"text": ...}` and answers 200 `ok`, or 4xx with a word for why.
//! From https://docs.slack.dev/messaging/sending-messages-using-incoming-webhooks/
//! (the request, the words), .../messaging/formatting-message-text/ (`&`,
//! `<` and `>` escaped; `mrkdwn: false`; `link_names` left out, so no name
//! is looked up) and .../apis/web-api/rate-limits/ (one a second; 429 with
//! `Retry-After`). It has no key to tell a repeat by.

use super::{address, client, is_loopback, post, Answer, Channel, Env, Sending, Setup};
use crate::modules::notifications::words::{self, Message};
use reqwest::{Client, Url};
use uuid::Uuid;

const URL: &str = "REVIEWER_NOTIFY_SLACK_URL";
/// Slack splits a text of more than about 4,000 characters.
const MAX_CHARS: usize = 3_800;

pub struct Slack(Result<(Url, Client), Setup>);

impl Slack {
    pub fn from_env(env: &Env) -> Slack {
        Slack(env.all([URL]).and_then(|[url]| {
            let url = address(URL, &url)?;
            let host = url.host_str().unwrap_or_default();
            // Another service's address there would be given the messages.
            if !["hooks.slack.com", "hooks.slack-gov.com"].contains(&host) && !is_loopback(host) {
                return Err(Setup::Wrong(URL, "it is not a Slack incoming webhook (https://hooks.slack.com/services/...)"));
            }
            let client = client(URL, &url)?;
            Ok((url, client))
        }))
    }
}

/// `&`, `<` and `>`: nothing in the text is then a mention, a link or a command.
fn escaped(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

pub(super) fn body(message: &Message) -> serde_json::Value {
    let text = escaped(&words::text(message, MAX_CHARS, |t| escaped(t).chars().count()));
    serde_json::json!({ "text": text, "mrkdwn": false, "unfurl_links": false, "unfurl_media": false })
}

fn why(word: &str) -> &'static str {
    match word.trim() {
        "channel_is_archived" => "The Slack channel is archived: make a webhook for another one.",
        "channel_not_found" => "The Slack channel is gone: make a webhook for another one.",
        "action_prohibited" | "posting_to_general_channel_denied" => "Slack's admin does not allow posting to this channel.",
        "invalid_payload" | "no_text" | "too_many_attachments" => "Slack did not understand the message: this is a fault of the reviewer.",
        "invalid_token" | "no_active_hooks" | "no_service" | "no_service_id" | "no_team" | "team_disabled" | "user_not_found" => "Slack does not know this webhook any more: make a new one and set REVIEWER_NOTIFY_SLACK_URL.",
        _ => "Slack refused the message: make a new webhook if this goes on.",
    }
}

impl Channel for Slack {
    fn name(&self) -> &'static str {
        "slack"
    }
    fn label(&self) -> &'static str {
        "Slack"
    }
    fn setup(&self) -> Setup {
        self.0.as_ref().err().cloned().unwrap_or(Setup::Ready)
    }
    fn knows_repeats(&self) -> bool {
        false
    }
    fn send<'a>(&'a self, _: Uuid, message: &'a Message) -> Sending<'a> {
        Box::pin(async move {
            let Ok((url, client)) = &self.0 else { return Answer::Refused(None, "Slack is not set up.") };
            match post(client.post(url.clone()).json(&body(message))).await {
                Ok(got) => got.answer(why(&got.body)),
                Err(answer) => answer,
            }
        })
    }
}
