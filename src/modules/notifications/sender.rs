//! One channel's task: puts what waits together into a message, sends it,
//! tries again, gives up. What it is about to do is written first, so a stop
//! at any point leaves a row that says how far it got.
//!
//! Whether a message can arrive twice: where the receiver knows a repeat
//! (LINE by its retry key, the webhook by the delivery's id) one with no
//! answer is asked for again until there is one, and arrives once. Slack and
//! mail have nothing of the kind: one whose outcome is not known (no answer,
//! or a stop of the server while it was sent) is sent once more and then
//! left, so it arrives at least once as far as can be, and at most twice.

use super::channels::{Answer, Channel, SEND_WITHIN};
use super::model::{Pace, KEPT_HOURS, TRIES, UNKNOWN_TRIES};
use super::words::Message;
use super::{db, NotificationsState};
use crate::platform::log;
use chrono::{Duration, Utc};
use std::sync::Arc;
use std::time::Duration as Wait;

/// With nothing to do; a new notice wakes it before.
const IDLE: Wait = Wait::from_secs(60);
/// The database is away.
const AWAY: Wait = Wait::from_secs(10);

pub async fn run(state: Arc<NotificationsState>, channel: Arc<dyn Channel>) {
    let name = channel.name();
    // A try the last process did not write the end of.
    while let Err(e) = left_over(&state, channel.as_ref()).await {
        log::error("notify.read_failed", "the notifications left by the last run could not be read").word("channel", name).reason(e).write();
        tokio::time::sleep(AWAY).await;
    }
    loop {
        let wait = match step(&state, channel.as_ref()).await {
            Ok(None) => continue,
            Ok(Some(wait)) => wait,
            Err(e) => {
                log::error("notify.failed", "notifications could not be read or written").word("channel", name).reason(e).write();
                AWAY
            }
        };
        tokio::select! {
            _ = tokio::time::sleep(wait) => {}
            _ = async { match state.wake.get(name) { Some(n) => n.notified().await, None => std::future::pending().await } } => {}
        }
    }
}

const STOPPED: &str = "The server stopped while it was sent, so it may have arrived.";

async fn left_over(state: &NotificationsState, channel: &dyn Channel) -> sqlx::Result<()> {
    for d in db::sending(&state.pool, channel.name()).await? {
        let end = if d.test { End::Over("unsure") } else { after(&state.given.pace, &d, channel.knows_repeats(), &Answer::Unknown(STOPPED)) };
        settle(state, channel, &d, &Answer::Unknown(STOPPED), end).await?;
    }
    Ok(())
}

/// The next thing to do, done (`None`: look again at once), or how long
/// there is nothing.
pub async fn step(state: &NotificationsState, channel: &dyn Channel) -> sqlx::Result<Option<Wait>> {
    let name = channel.name();
    let until = |t: chrono::DateTime<Utc>| Some((t - Utc::now()).to_std().unwrap_or_default().clamp(Wait::from_millis(50), IDLE));
    if let Some(d) = db::open(&state.pool, name).await? {
        if d.expires_at <= Utc::now() {
            settle(state, channel, &d, &Answer::Later(None, None, db::TOO_OLD), End::Over("expired")).await?;
            return Ok(None);
        }
        if d.next_try_at > Utc::now() {
            return Ok(until(d.next_try_at.min(d.expires_at)));
        }
        let d = db::trying(&state.pool, d.id).await?;
        let (answer, end) = match d.message.clone().and_then(|m| serde_json::from_value::<Message>(m.0).ok()) {
            Some(message) => {
                let answer = send(channel, d.id, message).await;
                let end = after(&state.given.pace, &d, channel.knows_repeats(), &answer);
                (answer, end)
            }
            // The channel has one at a time: it must not wait behind this.
            None => (Answer::Refused(None, db::UNREADABLE), End::Over("gave_up")),
        };
        // Sent or not, it is not sent again before that is written.
        while let Err(e) = settle(state, channel, &d, &answer, end).await {
            log::error("notify.write_failed", "what came of a notification could not be written; it is tried again").word("channel", name).id("delivery", d.id).reason(e).write();
            tokio::time::sleep(AWAY).await;
        }
        return Ok(None);
    }
    let old = db::expire(&state.pool, name).await?;
    if old > 0 {
        state.given.counters.notification(name, "expired");
        state.events.publish("notifications.changed", serde_json::json!({}));
    }
    if !db::any_waiting(&state.pool, name).await? {
        return Ok(Some(IDLE));
    }
    let next = state.given.pace.next(&db::sent_lately(&state.pool, name).await?, Utc::now());
    if next > Utc::now() {
        return Ok(until(next));
    }
    let odd = db::put_together(&state.pool, name, Duration::hours(KEPT_HOURS), |notices| Message::of(notices, state.given.origin.as_deref())).await?;
    if odd > 0 {
        log::error("notify.unreadable", "notices kept here could not be read and are not sent").word("channel", name).count("notices", odd as i64).write();
        state.given.counters.notification(name, "gave_up");
        state.events.publish("notifications.changed", serde_json::json!({}));
    }
    Ok(None)
}

/// One try, never longer than `SEND_WITHIN` and a little, whatever it does.
pub async fn send(channel: &dyn Channel, id: uuid::Uuid, message: Message) -> Answer {
    tokio::time::timeout(SEND_WITHIN + Wait::from_secs(3), channel.send(id, &message)).await.unwrap_or(Answer::Unknown("No answer came in time, so it may have arrived."))
}

/// What becomes of a message after a try.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    Over(&'static str),
    /// Tried again after so many seconds.
    Again(i64),
}

pub fn after(pace: &Pace, d: &db::Delivery, knows_repeats: bool, answer: &Answer) -> End {
    let again = |asked| if d.tries >= TRIES { End::Over("gave_up") } else { End::Again(pace.wait(d.tries, asked)) };
    match answer {
        Answer::Taken => End::Over("sent"),
        Answer::Refused(..) => End::Over("refused"),
        Answer::Later(_, asked, _) => again(*asked),
        Answer::Unknown(_) if knows_repeats => match again(None) {
            End::Over(_) => End::Over("unsure"),
            more => more,
        },
        Answer::Unknown(_) if d.unknown + 1 >= UNKNOWN_TRIES || d.tries >= TRIES => End::Over("unsure"),
        Answer::Unknown(_) => again(None),
    }
}

/// Writes what came of a try, and says it.
pub async fn settle(state: &NotificationsState, channel: &dyn Channel, d: &db::Delivery, answer: &Answer, end: End) -> sqlx::Result<()> {
    let (answered, why, unknown) = match answer {
        Answer::Taken => (None, None, false),
        Answer::Refused(code, why) | Answer::Later(code, _, why) => (*code, Some(*why), false),
        Answer::Unknown(why) => (None, Some(*why), true),
    };
    db::settle(&state.pool, d.id, end, answered.map(i32::from), why, unknown).await?;
    let line = match end {
        End::Over("sent") => log::info("notify.sent", "a notification was sent"),
        End::Over(result) => {
            let words = ["refused", "gave_up", "unsure", "expired"];
            log::warn("notify.not_sent", "a notification was not sent, or is not known to have been").one_of("result", result, &words)
        }
        End::Again(secs) => log::info("notify.again", "a notification is tried again").count("in_secs", secs),
    };
    let line = line.word("channel", channel.name()).id("delivery", d.id).attempt(d.tries.max(0) as u32);
    let line = answered.map_or(line.clone(), |c| line.count("status", c));
    why.map_or(line.clone(), |w| line.word("why", w)).write();
    if let End::Over(result) = end {
        state.given.counters.notification(channel.name(), result);
    }
    state.events.publish("notifications.changed", serde_json::json!({}));
    Ok(())
}
