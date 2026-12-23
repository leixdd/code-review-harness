//! LINE, by the Messaging API's push message (LINE Notify ended in 2025).
//! From https://developers.line.biz/en/reference/messaging-api/#send-push-message:
//! `POST /v2/bot/message/push` with a channel access token, `to` (a user's,
//! group's or room's id) and text messages of at most 5,000 UTF-16 units.
//! `X-Line-Retry-Key` makes a repeat within 24 hours a 409, "already
//! accepted" (.../docs/messaging-api/retrying-api-request/), so an answer
//! that was lost is safely asked for again. A 429 has no `Retry-After`, and
//! can mean that the month's messages are used up, which waiting a little
//! does not change.

use super::{address, client, post, Answer, Channel, Env, Sending, Setup};
use crate::modules::notifications::words::{self, Message};
use reqwest::{Client, Url};
use uuid::Uuid;

const TOKEN: &str = "REVIEWER_NOTIFY_LINE_TOKEN";
const TO: &str = "REVIEWER_NOTIFY_LINE_TO";
const API: &str = "REVIEWER_NOTIFY_LINE_API_URL";
const DEFAULT_API: &str = "https://api.line.me";
const MAX_UNITS: usize = 4_800;

struct Ready {
    push: Url,
    token: String,
    to: String,
    client: Client,
}

pub struct Line(Result<Ready, Setup>);

impl Line {
    pub fn from_env(env: &Env) -> Line {
        Line(env.all([TOKEN, TO]).and_then(|[token, to]| {
            if token.chars().any(|c| !c.is_ascii_graphic()) {
                return Err(Setup::Wrong(TOKEN, "it has a character a token never has"));
            }
            // `U`, `C` or `R` and 32 hexadecimal digits.
            if !(to.len() == 33 && to.starts_with(['U', 'C', 'R']) && to[1..].bytes().all(|b| b.is_ascii_hexdigit())) {
                return Err(Setup::Wrong(TO, "it is not an id from LINE: a user's begins with U, a group's with C, a room's with R, and 32 digits follow (not the LINE ID people search for)"));
            }
            let api = env.text(API)?.unwrap_or_else(|| DEFAULT_API.into());
            let mut push = address(API, &api)?;
            push.set_path("/v2/bot/message/push");
            push.set_query(None);
            let client = client(API, &push)?;
            Ok(Ready { push, token, to, client })
        }))
    }
}

pub(super) fn body(to: &str, message: &Message) -> serde_json::Value {
    let text = words::text(message, MAX_UNITS, |t| t.encode_utf16().count());
    serde_json::json!({ "to": to, "messages": [{ "type": "text", "text": text }] })
}

impl Channel for Line {
    fn name(&self) -> &'static str {
        "line"
    }
    fn label(&self) -> &'static str {
        "LINE"
    }
    fn setup(&self) -> Setup {
        self.0.as_ref().err().cloned().unwrap_or(Setup::Ready)
    }
    fn knows_repeats(&self) -> bool {
        true
    }
    fn send<'a>(&'a self, id: Uuid, message: &'a Message) -> Sending<'a> {
        Box::pin(async move {
            let Ok(r) = &self.0 else { return Answer::Refused(None, "LINE is not set up.") };
            let request = r.client.post(r.push.clone()).bearer_auth(&r.token).header("X-Line-Retry-Key", id.to_string()).json(&body(&r.to, message));
            let got = match post(request).await {
                Ok(got) => got,
                Err(answer) => return answer,
            };
            match got.status.as_u16() {
                // An earlier try of this message was taken.
                409 => Answer::Taken,
                429 if got.body.contains("monthly limit") => Answer::Refused(Some(429), "This month's LINE messages are used up: raise the plan of the LINE Official Account, or wait for the next month."),
                400 => got.answer("LINE does not know the receiver, or the official account is not in that group: look at REVIEWER_NOTIFY_LINE_TO, and invite the account."),
                401 => got.answer("LINE does not accept the token: issue a new one and set REVIEWER_NOTIFY_LINE_TOKEN."),
                403 => got.answer("LINE does not allow this account to send messages: look at its plan and the token's channel."),
                _ => got.answer("LINE refused the message."),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::notifications::channels::tests::env;

    /// What LINE answers is in `notifications/tests.rs`: a 409 is taken, a
    /// used-up month refused.
    #[test]
    fn it_is_set_up_with_a_token_and_an_id_from_line_only() {
        let id = "0123456789abcdef0123456789abcdef";
        let with = |token: &str, to: &str, api: &str| env(&[(TOKEN, token), (TO, to), (API, api)]).get("line").unwrap().setup();
        for kind in ["U", "C", "R"] {
            assert_eq!(with("t0k/e+n=", &format!("{kind}{id}"), ""), Setup::Ready, "{kind}");
        }
        let good = format!("C{id}");
        assert_eq!(with("t", &format!(" {good}\n"), "http://127.0.0.1:1"), Setup::Ready);
        for bad in [&good[..32], &format!("{good}0"), &format!("X{id}"), &format!("c{id}"), id, "@our-line-id", &format!("C{}", id.replace('a', "g")), &format!("C{}é", &id[..30])] {
            assert!(matches!(with("t", bad, ""), Setup::Wrong(TO, _)), "{bad}");
        }
        for bad in ["a b", "a\u{e9}", "a\tb"] {
            assert!(matches!(with(bad, &good, ""), Setup::Wrong(TOKEN, _)), "{bad:?}");
        }
        for bad in ["http://api.line.me", "api.line.me", "https://u:p@api.line.me"] {
            assert!(matches!(with("t", &good, bad), Setup::Wrong(API, _)), "{bad}");
        }
        assert_eq!((with("", &good, ""), with("t", "", "")), (Setup::Missing(vec![TOKEN]), Setup::Missing(vec![TO])));
    }
}
