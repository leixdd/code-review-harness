//! The notifications module's queries, on its own tables (`notify_*`).

use super::look::Read;
use super::model::{Facts, Kind, Notice, Telling, KEPT_HOURS};
use super::sender::End;
use super::words::Message;
use crate::shared::types::Severity;
use chrono::{DateTime, Duration, Utc};
use serde_json::Value;
use sqlx::types::Json;
use sqlx::{PgConnection, PgPool};
use std::collections::HashMap;
use uuid::Uuid;

/// Days a delivery is listed, and what was told is remembered.
pub const KEPT_DAYS: i32 = 30;

/// Whether a channel is set up at this start: from not to set up, what
/// happened before now is not told.
pub async fn set_up(pool: &PgPool, channel: &str, ready: bool) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO notify_channels AS c (channel, set_up) VALUES ($1, $2) ON CONFLICT (channel) DO UPDATE
         SET set_up = EXCLUDED.set_up, since = CASE WHEN EXCLUDED.set_up AND NOT c.set_up THEN now() ELSE c.since END",
    )
    .bind(channel)
    .bind(ready)
    .execute(pool)
    .await
    .map(|_| ())
}

pub async fn telling(pool: &PgPool) -> sqlx::Result<Telling> {
    let (at, include_titles): (String, bool) = sqlx::query_as("SELECT findings_at, include_titles FROM notify_settings WHERE id").fetch_one(pool).await?;
    Ok(Telling { findings_at: Severity::parse(&at).unwrap_or(Severity::Critical), include_titles })
}

/// A switch that is on, to a channel that is set up.
#[derive(Debug, Clone)]
pub struct To {
    pub kind: Kind,
    pub channel: String,
    pub since: DateTime<Utc>,
}

pub async fn routes(pool: &PgPool) -> sqlx::Result<Vec<To>> {
    let rows: Vec<(String, String, DateTime<Utc>)> = sqlx::query_as("SELECT r.kind, r.channel, greatest(r.since, c.since) FROM notify_routes r JOIN notify_channels c ON c.channel = r.channel AND c.set_up").fetch_all(pool).await?;
    Ok(rows.into_iter().filter_map(|(kind, channel, since)| Some(To { kind: Kind::parse(&kind)?, channel, since })).collect())
}

/// Every switch that is on, also to a channel that is not set up now.
pub async fn switches(pool: &PgPool) -> sqlx::Result<Vec<(String, String)>> {
    sqlx::query_as("SELECT kind, channel FROM notify_routes ORDER BY kind, channel").fetch_all(pool).await
}

/// Writes the notices for every channel their kind goes to, but of what
/// happened before its switch, or its repository, was on; how many are new.
pub async fn add(tx: &mut PgConnection, routes: &[To], notices: &[Notice]) -> sqlx::Result<u64> {
    let repositories: HashMap<String, (bool, DateTime<Utc>)> =
        sqlx::query_as::<_, (String, bool, DateTime<Utc>)>("SELECT repository, silent, since FROM notify_repositories").fetch_all(&mut *tx).await?.into_iter().map(|(r, silent, since)| (r, (silent, since))).collect();
    let mut new = 0;
    for n in notices {
        let repository = n.facts.repository.as_deref().map(str::to_lowercase).and_then(|r| repositories.get(&r));
        if repository.is_some_and(|(silent, since)| *silent || n.happened_at < *since) {
            continue;
        }
        for to in routes.iter().filter(|r| r.kind == n.kind && n.happened_at >= r.since) {
            new += sqlx::query("INSERT INTO notify_notices (id, channel, kind, subject, happened_at, facts) VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (channel, kind, subject) DO NOTHING")
                .bind(Uuid::new_v4())
                .bind(&to.channel)
                .bind(n.kind.name())
                .bind(&n.subject)
                .bind(n.happened_at)
                .bind(Json(&n.facts))
                .execute(&mut *tx)
                .await?
                .rows_affected();
        }
    }
    Ok(new)
}

/// Stores what is seen now under a name; when it was something else before,
/// what, and the time of the change.
pub async fn turn(tx: &mut PgConnection, name: &str, value: &str) -> sqlx::Result<Option<(String, DateTime<Utc>)>> {
    let before: Option<String> = sqlx::query_scalar("SELECT value FROM notify_states WHERE name = $1 FOR UPDATE").bind(name).fetch_optional(&mut *tx).await?;
    if before.as_deref() == Some(value) {
        return Ok(None);
    }
    let at: DateTime<Utc> = sqlx::query_scalar("INSERT INTO notify_states (name, value) VALUES ($1, $2) ON CONFLICT (name) DO UPDATE SET value = EXCLUDED.value, at = now() RETURNING at").bind(name).bind(value).fetch_one(&mut *tx).await?;
    Ok(before.map(|b| (b, at)))
}

/// What an admin changes; `None` leaves it as it is.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Change {
    pub findings_at: Option<Severity>,
    pub include_titles: Option<bool>,
    /// A kind to a channel, on or off.
    pub switches: Vec<(Kind, String, bool)>,
}

impl Change {
    /// Whether it may be made after this look. What the look could not read
    /// is found later and told by the new settings: a finding under another
    /// line (or, as from before the line moved, not at all), or with its
    /// title; a hold or a budget as if it turned after its switch went on.
    /// Harmless is what only tells less, and a switch of the other kinds
    /// going on: they carry their own time, and nothing before it is told.
    pub fn may_follow(&self, read: &Read) -> bool {
        let on = |k: Kind| self.switches.iter().any(|(kind, _, on)| *kind == k && *on);
        let of_reviews = self.findings_at.is_some() || self.include_titles == Some(true);
        (read.reviews || !of_reviews) && (read.held || !on(Kind::Held)) && (read.budget || !on(Kind::Budget))
    }
}

/// In one transaction. A switch that goes on tells what happens from now,
/// and so does a lower severity; what waits for one that goes off is gone.
pub async fn change(pool: &PgPool, c: &Change) -> sqlx::Result<()> {
    let mut tx = pool.begin().await?;
    if let Some(at) = c.findings_at {
        let moved = sqlx::query("UPDATE notify_settings SET findings_at = $1 WHERE id AND findings_at <> $1").bind(at.name()).execute(&mut *tx).await?.rows_affected();
        if moved > 0 {
            sqlx::query("UPDATE notify_routes SET since = now() WHERE kind = 'findings'").execute(&mut *tx).await?;
        }
    }
    if let Some(titles) = c.include_titles {
        sqlx::query("UPDATE notify_settings SET include_titles = $1 WHERE id").bind(titles).execute(&mut *tx).await?;
        if !titles {
            // Also of what waits. The notices first: one being put into a
            // message now is waited for, and that message is then seen.
            sqlx::query("UPDATE notify_notices SET facts = facts - 'titles' WHERE facts ? 'titles'").execute(&mut *tx).await?;
            let made: Vec<(Uuid, Json<Value>)> = sqlx::query_as("SELECT id, message FROM notify_deliveries WHERE status IN ('waiting', 'sending') AND message IS NOT NULL FOR UPDATE").fetch_all(&mut *tx).await?;
            for (id, message) in made {
                // One that cannot be read is never sent.
                let Ok(mut message) = serde_json::from_value::<Message>(message.0) else { continue };
                message.items.iter_mut().for_each(|i| i.facts.titles.clear());
                sqlx::query("UPDATE notify_deliveries SET message = $2 WHERE id = $1").bind(id).bind(Json(message)).execute(&mut *tx).await?;
            }
        }
    }
    for (kind, channel, on) in &c.switches {
        if *on {
            sqlx::query("INSERT INTO notify_routes (kind, channel) VALUES ($1, $2) ON CONFLICT DO NOTHING").bind(kind.name()).bind(channel).execute(&mut *tx).await?;
        } else {
            sqlx::query("DELETE FROM notify_routes WHERE kind = $1 AND channel = $2").bind(kind.name()).bind(channel).execute(&mut *tx).await?;
            sqlx::query("DELETE FROM notify_notices WHERE kind = $1 AND channel = $2 AND delivery_id IS NULL").bind(kind.name()).bind(channel).execute(&mut *tx).await?;
        }
    }
    tx.commit().await
}

pub async fn silenced(pool: &PgPool) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar("SELECT repository FROM notify_repositories WHERE silent").fetch_all(pool).await
}

/// Followed again, a repository tells what happens from now.
pub async fn silence(pool: &PgPool, repository: &str, silent: bool) -> sqlx::Result<()> {
    let mut tx = pool.begin().await?;
    let name = repository.to_lowercase();
    sqlx::query(
        "INSERT INTO notify_repositories AS r (repository, silent) VALUES ($1, $2) ON CONFLICT (repository) DO UPDATE
         SET silent = EXCLUDED.silent, since = now() WHERE r.silent <> EXCLUDED.silent",
    )
    .bind(&name)
    .bind(silent)
    .execute(&mut *tx)
    .await?;
    if silent {
        sqlx::query("DELETE FROM notify_notices WHERE lower(facts->>'repository') = $1 AND delivery_id IS NULL").bind(&name).execute(&mut *tx).await?;
    }
    tx.commit().await
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Delivery {
    pub id: Uuid,
    pub test: bool,
    /// A `Message`, read when it is sent: one that cannot be read must not
    /// keep the rows from being read.
    pub message: Option<Json<Value>>,
    pub tries: i32,
    pub unknown: i32,
    pub next_try_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

/// The message a channel is not done with; it has one at a time.
pub async fn open(pool: &PgPool, channel: &str) -> sqlx::Result<Option<Delivery>> {
    sqlx::query_as("SELECT * FROM notify_deliveries WHERE channel = $1 AND status = 'waiting' AND NOT test ORDER BY created_at LIMIT 1").bind(channel).fetch_optional(pool).await
}

/// Those a stopped server was sending.
pub async fn sending(pool: &PgPool, channel: &str) -> sqlx::Result<Vec<Delivery>> {
    sqlx::query_as("SELECT * FROM notify_deliveries WHERE channel = $1 AND status = 'sending'").bind(channel).fetch_all(pool).await
}

/// Marks it as being sent, and gives it as it is now.
pub async fn trying(pool: &PgPool, id: Uuid) -> sqlx::Result<Delivery> {
    sqlx::query_as("UPDATE notify_deliveries SET status = 'sending', tries = tries + 1 WHERE id = $1 RETURNING *").bind(id).fetch_one(pool).await
}

/// A test is sent once, by the request that asks for it.
pub async fn add_test(pool: &PgPool, channel: &str) -> sqlx::Result<Delivery> {
    sqlx::query_as("INSERT INTO notify_deliveries (id, channel, test, status, tries, expires_at) VALUES ($1, $2, true, 'sending', 1, now()) RETURNING *").bind(Uuid::new_v4()).bind(channel).fetch_one(pool).await
}

/// What came of a try. A message that has ended is not kept.
pub async fn settle(pool: &PgPool, id: Uuid, end: End, answered: Option<i32>, why: Option<&str>, unknown: bool) -> sqlx::Result<()> {
    let (status, wait) = match end {
        End::Over(status) => (status, None),
        End::Again(secs) => ("waiting", Some(secs as f64)),
    };
    let mut tx = pool.begin().await?;
    sqlx::query(
        "UPDATE notify_deliveries SET status = $2, answered = $3, why = $4, unknown = unknown + $5,
                next_try_at = COALESCE(now() + make_interval(secs => $6), next_try_at),
                message = CASE WHEN $6::float8 IS NULL THEN NULL ELSE message END, ended_at = CASE WHEN $6::float8 IS NULL THEN now() END
         WHERE id = $1",
    )
    .bind(id)
    .bind(status)
    .bind(answered)
    .bind(why)
    .bind(i32::from(unknown))
    .bind(wait)
    .execute(&mut *tx)
    .await?;
    if wait.is_none() {
        sqlx::query("UPDATE notify_notices SET facts = facts - 'titles' WHERE delivery_id = $1 AND facts ? 'titles'").bind(id).execute(&mut *tx).await?;
    }
    tx.commit().await
}

/// Why something was dropped: `KEPT_HOURS`, in words.
pub const TOO_OLD: &str = "It could not be sent within a day.";
const _: () = assert!(KEPT_HOURS == 24, "TOO_OLD says a day");

/// Notices that waited too long become one delivery that was never sent, so
/// they are listed; how many.
pub async fn expire(pool: &PgPool, channel: &str) -> sqlx::Result<u64> {
    let mut tx = pool.begin().await?;
    let old: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM notify_notices WHERE channel = $1 AND delivery_id IS NULL AND created_at < now() - make_interval(hours => $2) FOR UPDATE").bind(channel).bind(KEPT_HOURS as i32).fetch_all(&mut *tx).await?;
    if !old.is_empty() {
        let id = Uuid::new_v4();
        sqlx::query("INSERT INTO notify_deliveries (id, channel, status, expires_at, ended_at, why) VALUES ($1, $2, 'expired', now(), now(), $3)").bind(id).bind(channel).bind(TOO_OLD).execute(&mut *tx).await?;
        sqlx::query("UPDATE notify_notices SET delivery_id = $1, facts = facts - 'titles' WHERE id = ANY($2)").bind(id).bind(&old).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(old.len() as u64)
}

pub async fn any_waiting(pool: &PgPool, channel: &str) -> sqlx::Result<bool> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM notify_notices WHERE channel = $1 AND delivery_id IS NULL)").bind(channel).fetch_one(pool).await
}

/// When the last messages ended, newest first.
pub async fn sent_lately(pool: &PgPool, channel: &str) -> sqlx::Result<Vec<DateTime<Utc>>> {
    sqlx::query_scalar(
        "SELECT COALESCE(ended_at, created_at) AS at FROM notify_deliveries WHERE channel = $1 AND NOT test AND tries > 0 AND created_at > now() - interval '2 days' ORDER BY at DESC LIMIT 100",
    )
    .bind(channel)
    .fetch_all(pool)
    .await
}

/// What a notice keeps, read on its own: one that cannot be (an older
/// version's, or a kind there is no more) keeps no other from being told.
fn read(kind: &str, facts: Value) -> Option<(Kind, Facts)> {
    Some((Kind::parse(kind)?, serde_json::from_value(facts).ok()?))
}

/// All that waits, in one message: the two are written together. Notices
/// that cannot be read end in a delivery of their own; how many.
pub async fn put_together(pool: &PgPool, channel: &str, keep: Duration, make: impl FnOnce(&[(Kind, Facts)]) -> Message) -> sqlx::Result<usize> {
    let mut tx = pool.begin().await?;
    let rows: Vec<(Uuid, String, Json<Value>, DateTime<Utc>)> = sqlx::query_as("SELECT id, kind, facts, created_at FROM notify_notices WHERE channel = $1 AND delivery_id IS NULL ORDER BY happened_at, created_at, kind FOR UPDATE").bind(channel).fetch_all(&mut *tx).await?;
    let (mut ids, mut notices, mut odd, mut oldest) = (Vec::new(), Vec::new(), Vec::new(), None);
    for (id, kind, facts, at) in rows {
        match read(&kind, facts.0) {
            Some(notice) => {
                ids.push(id);
                notices.push(notice);
                oldest = Some(oldest.map_or(at, |o: DateTime<Utc>| o.min(at)));
            }
            None => odd.push(id),
        }
    }
    const GIVE: &str = "UPDATE notify_notices SET delivery_id = $1 WHERE id = ANY($2)";
    if !odd.is_empty() {
        let id = Uuid::new_v4();
        sqlx::query("INSERT INTO notify_deliveries (id, channel, status, expires_at, ended_at, why) VALUES ($1, $2, 'gave_up', now(), now(), $3)").bind(id).bind(channel).bind(UNREADABLE).execute(&mut *tx).await?;
        sqlx::query(GIVE).bind(id).bind(&odd).execute(&mut *tx).await?;
    }
    if let Some(oldest) = oldest {
        let id = Uuid::new_v4();
        sqlx::query("INSERT INTO notify_deliveries (id, channel, message, expires_at) VALUES ($1, $2, $3, $4)").bind(id).bind(channel).bind(Json(make(&notices))).bind(oldest + keep).execute(&mut *tx).await?;
        sqlx::query(GIVE).bind(id).bind(&ids).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(odd.len())
}

/// Why something kept here was not sent.
pub const UNREADABLE: &str = "What was kept of it could not be read, so it was not sent.";

/// A delivery as listed, with what it was about.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Listed {
    pub id: Uuid,
    pub channel: String,
    pub test: bool,
    pub status: String,
    pub tries: i32,
    pub next_try_at: DateTime<Utc>,
    pub answered: Option<i32>,
    pub why: Option<String>,
    pub created_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
}

pub async fn last(pool: &PgPool, most: i64) -> sqlx::Result<Vec<Listed>> {
    sqlx::query_as("SELECT * FROM notify_deliveries ORDER BY created_at DESC, id LIMIT $1").bind(most).fetch_all(pool).await
}

/// What these deliveries told, by delivery.
pub async fn told(pool: &PgPool, deliveries: &[Uuid]) -> sqlx::Result<Vec<(Uuid, String, Facts)>> {
    let rows: Vec<(Uuid, String, Json<Value>)> = sqlx::query_as("SELECT delivery_id, kind, facts FROM notify_notices WHERE delivery_id = ANY($1) ORDER BY happened_at, kind").bind(deliveries).fetch_all(pool).await?;
    Ok(rows.into_iter().map(|(id, kind, facts)| (id, kind, serde_json::from_value(facts.0).unwrap_or_default())).collect())
}

/// Notices that wait, by channel.
pub async fn waiting(pool: &PgPool) -> sqlx::Result<HashMap<String, i64>> {
    Ok(sqlx::query_as::<_, (String, i64)>("SELECT channel, count(*) FROM notify_notices WHERE delivery_id IS NULL GROUP BY channel").fetch_all(pool).await?.into_iter().collect())
}

/// Old deliveries with their notices, and notices of a channel no longer
/// set up, which nobody sends.
pub async fn forget(pool: &PgPool) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM notify_deliveries WHERE created_at < now() - make_interval(days => $1)").bind(KEPT_DAYS).execute(pool).await?;
    sqlx::query("DELETE FROM notify_notices WHERE created_at < now() - make_interval(days => $1)").bind(KEPT_DAYS).execute(pool).await?;
    sqlx::query("UPDATE notify_deliveries SET status = 'expired', message = NULL, ended_at = now(), why = 'The channel is no longer set up.' WHERE status IN ('waiting', 'sending') AND expires_at < now() AND channel IN (SELECT channel FROM notify_channels WHERE NOT set_up)").execute(pool).await.map(|_| ())
}
