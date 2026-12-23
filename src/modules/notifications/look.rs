//! Looking for what there is to tell. Everything is worked out again from
//! what is stored, for a day back, and written down once per subject, kind
//! and channel (a unique row), so looking twice, or after a restart, tells
//! nothing twice and misses nothing. The bus only says that it is time.

use super::model::{self, Facts, Kind, Notice, KEPT_HOURS};
use super::{db, BudgetNow, NotificationsState};
use crate::platform::log;
use crate::server::events::Received;
use chrono::{DateTime, Duration, Utc};
use std::sync::Arc;
use std::time::{Duration as Wait, Instant};

/// Without an event: what the bus lost, and what has none.
const EVERY: Wait = Wait::from_secs(30);
/// After an event: the merge check is written right after its review, and
/// is then in the same message.
const SETTLE: Wait = Wait::from_secs(2);
/// A look goes this far back, and every `WHOLE_EVERY` the whole day.
const OVERLAP_MINS: i64 = 15;
const WHOLE_EVERY: Wait = Wait::from_secs(600);

const EVENTS: [&str; 7] = ["review.finished", "review.failed", "pulls.changed", "reply.changed", "finding.withdrawn", "costs.budget", "limits.changed"];

pub async fn run(state: Arc<NotificationsState>) {
    let mut heard = state.events.subscribe();
    let mut whole: Option<Instant> = None;
    loop {
        let all = whole.is_none_or(|t| t.elapsed() >= WHOLE_EVERY);
        let back = if all { Duration::hours(KEPT_HOURS) } else { Duration::minutes(OVERLAP_MINS) };
        let ok = look(&state, back).await;
        if all && ok {
            whole = Some(Instant::now());
            if let Err(e) = db::forget(&state.pool).await {
                log::warn("notify.prune_failed", "old notifications could not be removed").reason(e).write();
            }
        }
        let tick = tokio::time::sleep(EVERY);
        tokio::pin!(tick);
        loop {
            tokio::select! {
                _ = &mut tick => break,
                got = heard.next() => match got {
                    Received::Event(e) if !EVENTS.contains(&e.kind.as_str()) => {}
                    Received::Closed => return,
                    _ => {
                        tokio::time::sleep(SETTLE).await;
                        break;
                    }
                },
            }
        }
    }
}

/// One look, each source on its own: one that cannot be read keeps the
/// others from nothing, and is read again at the next. Whether all were.
pub async fn look(state: &NotificationsState, back: Duration) -> bool {
    let _one = state.looking.lock().await;
    looked(state, back).await
}

/// The caller holds `looking`.
pub async fn looked(state: &NotificationsState, back: Duration) -> bool {
    let mut ok = true;
    let mut failed = |what: &'static str, why: log::Why| {
        ok = false;
        log::warn("notify.look_failed", "what there is to tell could not be read; it is read again").word("what", what).reason(why).write();
    };
    let mut new = 0;
    match reviews(state, back).await {
        Ok(n) => new += n,
        Err(e) => failed("reviews and replies", log::Reason::why(&e)),
    }
    match held(state).await {
        Ok(n) => new += n,
        Err(e) => failed("what holds automatic reviews", log::Reason::why(&e)),
    }
    match budget(state).await {
        Ok(n) => new += n,
        Err(e) => failed("the budget", log::Reason::why(&e)),
    }
    if new > 0 {
        state.events.publish("notifications.changed", serde_json::json!({}));
        state.wake.values().for_each(tokio::sync::Notify::notify_one);
    }
    ok
}

async fn reviews(state: &NotificationsState, back: Duration) -> anyhow::Result<u64> {
    let routes = db::routes(&state.pool).await?;
    let since = |kinds: &[Kind]| routes.iter().filter(|r| kinds.contains(&r.kind)).map(|r| r.since).min().map(|t| t.max(Utc::now() - back));
    let mut found: Vec<Notice> = Vec::new();
    if let (Some(ask), Some(since)) = (&state.given.sources.ended, since(&[Kind::Findings, Kind::Failed, Kind::Incomplete, Kind::Check])) {
        let telling = db::telling(&state.pool).await?;
        found.extend(ask(since).await?.iter().flat_map(|e| model::of_review(e, &telling, state.given.redact)));
    }
    if let (Some(ask), Some(since)) = (&state.given.sources.waiting, since(&[Kind::Waiting])) {
        found.extend(ask(since).await?.iter().map(model::of_waiting));
    }
    if found.is_empty() {
        return Ok(0);
    }
    let mut tx = state.pool.begin().await?;
    let new = db::add(&mut tx, &routes, &found).await?;
    tx.commit().await?;
    Ok(new)
}

/// Stores what is seen now and, in the same transaction, the notice of a
/// change. The first time, nothing: what was so before is no news.
async fn turned(state: &NotificationsState, name: &str, value: &str, notice: impl FnOnce(&str, DateTime<Utc>) -> Option<Notice>) -> anyhow::Result<u64> {
    let routes = db::routes(&state.pool).await?;
    let mut tx = state.pool.begin().await?;
    let Some((before, now)) = db::turn(&mut tx, name, value).await? else {
        tx.commit().await?;
        return Ok(0);
    };
    let new = match notice(&before, now) {
        Some(n) => db::add(&mut tx, &routes, &[n]).await?,
        None => 0,
    };
    tx.commit().await?;
    Ok(new)
}

async fn held(state: &NotificationsState) -> anyhow::Result<u64> {
    let Some(ask) = &state.given.sources.held else { return Ok(0) };
    let until = ask().await?;
    let word = if until.is_some() { "held" } else { "free" };
    turned(state, "held", word, |_, now| {
        let facts = Facts { word: Some(word.into()), until, ..Facts::default() };
        Some(Notice { kind: Kind::Held, subject: format!("{word} {}", now.timestamp_micros()), happened_at: now, facts })
    })
    .await
}

async fn budget(state: &NotificationsState) -> anyhow::Result<u64> {
    let Some(ask) = &state.given.sources.budget else { return Ok(0) };
    let Some(BudgetNow { month, level, warn_at_percent, pauses }) = ask().await? else {
        return turned(state, "budget", "none", |_, _| None).await;
    };
    let value = format!("{month} {level}");
    turned(state, "budget", &value, |before, now| {
        let facts = Facts { word: Some(level.into()), percent: Some(warn_at_percent), paused: pauses, ..Facts::default() };
        model::budget_rose(before, &value).then(|| Notice { kind: Kind::Budget, subject: format!("{value} {}", now.timestamp_micros()), happened_at: now, facts })
    })
    .await
}
