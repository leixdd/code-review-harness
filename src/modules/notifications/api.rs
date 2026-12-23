//! The notifications module's handlers. No answer holds an address, a token
//! or a password: a channel is `ready`, or names the variables missing.

use super::channels::{Channel, Setup};
use super::db::{self, Change};
use super::model::{Kind, KEPT_HOURS};
use super::{look, sender, words, NotificationsState};
use crate::server::access::Note;
use crate::server::http::{ApiError, ApiJson};
use crate::shared::types::Severity;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use chrono::Duration;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::Arc;

type AppState = State<Arc<NotificationsState>>;

/// Deliveries listed, and what of one digest is.
const LISTED: i64 = 30;
const TOLD: usize = 5;

fn setup_json(c: &dyn Channel) -> Value {
    let (state, missing, problem) = match c.setup() {
        Setup::Ready => ("ready", vec![], None),
        Setup::Missing(names) => ("missing", names, None),
        Setup::Wrong(name, why) => ("wrong", vec![name], Some(format!("{name} cannot be used: {why}."))),
    };
    json!({ "name": c.name(), "label": c.label(), "state": state, "variables": missing, "problem": problem })
}

fn result_words(status: &str) -> &'static str {
    match status {
        "waiting" => "Tried again",
        "sending" => "Being sent",
        "sent" => "Sent",
        "refused" => "Refused",
        "gave_up" => "Gave up",
        "unsure" => "Not known",
        _ => "Too old",
    }
}

async fn view(state: &NotificationsState) -> Result<Value, ApiError> {
    let telling = db::telling(&state.pool).await?;
    let on = db::switches(&state.pool).await?;
    let waiting = db::waiting(&state.pool).await?;
    let list = db::last(&state.pool, LISTED).await?;
    let told = db::told(&state.pool, &list.iter().map(|d| d.id).collect::<Vec<_>>()).await?;
    let channels: Vec<Value> = state
        .given
        .channels
        .0
        .iter()
        .map(|c| {
            let mut v = setup_json(c.as_ref());
            v["waiting"] = json!(waiting.get(c.name()).copied().unwrap_or(0));
            v
        })
        .collect();
    let kinds: Vec<Value> = Kind::ALL
        .iter()
        .map(|k| json!({ "name": k.name(), "label": k.label(), "help": k.help(), "channels": on.iter().filter(|(kind, _)| kind == k.name()).map(|(_, c)| c).collect::<Vec<_>>() }))
        .collect();
    let deliveries: Vec<Value> = list
        .iter()
        .map(|d| {
            let of: Vec<_> = told.iter().filter(|t| t.0 == d.id).collect();
            let what: Vec<Value> = of
                .iter()
                .take(TOLD)
                .map(|(_, kind, f)| json!({ "kind": kind, "label": Kind::parse(kind).map(Kind::label), "repository": f.repository, "number": f.number, "review_id": f.review_id }))
                .collect();
            json!({
                "id": d.id, "channel": d.channel, "test": d.test, "at": d.created_at, "ended_at": d.ended_at, "result": d.status, "says": result_words(&d.status),
                "tries": d.tries, "next_try_at": (d.status == "waiting").then_some(d.next_try_at), "answered": d.answered, "why": d.why, "what": what, "more": of.len().saturating_sub(TOLD),
            })
        })
        .collect();
    let pace = &state.given.pace;
    Ok(json!({
        "channels": channels, "kinds": kinds, "findings_at": telling.findings_at.name(), "include_titles": telling.include_titles, "deliveries": deliveries,
        "public_url_set": state.given.origin.is_some(), "gather_secs": pace.gather_secs, "hourly": pace.hourly, "expires_hours": KEPT_HOURS, "kept_days": db::KEPT_DAYS,
    }))
}

/// `GET /api/notifications`.
pub async fn all(State(state): AppState) -> Result<Json<Value>, ApiError> {
    view(&state).await.map(Json)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Update {
    findings_at: Option<String>,
    include_titles: Option<bool>,
    /// `{"findings": {"slack": true}}`: only the switches that change.
    #[serde(default)]
    switches: BTreeMap<String, BTreeMap<String, bool>>,
}

fn checked(state: &NotificationsState, u: &Update) -> Result<Change, ApiError> {
    let findings_at = match u.findings_at.as_deref() {
        None => None,
        Some("critical") => Some(Severity::Critical),
        Some("major") => Some(Severity::Major),
        Some(_) => return Err(ApiError::bad_request("A finding is told of from critical or from major.")),
    };
    let mut switches = Vec::new();
    for (kind, channels) in &u.switches {
        let kind = Kind::parse(kind).ok_or_else(|| ApiError::bad_request(format!("There is no such notification; there are: {}.", Kind::ALL.map(Kind::name).join(", "))))?;
        for (name, on) in channels {
            let channel = state.given.channels.get(name).ok_or_else(|| ApiError::bad_request(format!("There is no such channel; there are: {}.", state.given.channels.0.iter().map(|c| c.name()).collect::<Vec<_>>().join(", "))))?;
            if *on && channel.setup() != Setup::Ready {
                return Err(ApiError::bad_request(format!("{} is not set up on the server yet: docs/notifications.md says how.", channel.label())));
            }
            switches.push((kind, channel.name().to_string(), *on));
        }
    }
    Ok(Change { findings_at, include_titles: u.include_titles, switches })
}

fn changed(state: &NotificationsState) {
    state.events.publish("notifications.changed", json!({}));
}

/// `PUT /api/notifications`: only the keys and the switches given change.
pub async fn change(State(state): AppState, note: Note, ApiJson(update): ApiJson<Update>) -> Result<Json<Value>, ApiError> {
    let change = checked(&state, &update)?;
    if change == Change::default() {
        return Err(ApiError::bad_request("Say what to change: findings_at, include_titles or switches."));
    }
    {
        let _one = state.looking.lock().await;
        // What happened under the settings before is told by them.
        let read = look::looked(&state, Duration::hours(KEPT_HOURS)).await;
        if !change.may_follow(&read) {
            return Err(ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "What happened until now could not be read, so nothing was changed: it would have been told by the new settings, or not at all. Try again in a moment."));
        }
        db::change(&state.pool, &change).await?;
    }
    note.happened();
    note.target("notifications");
    let mut said: Vec<String> = change.switches.iter().map(|(k, c, on)| format!("{} to {c} {}", k.name(), if *on { "on" } else { "off" })).collect();
    said.extend(change.findings_at.map(|s| format!("findings from {}", s.name())));
    said.extend(change.include_titles.map(|t| format!("titles {}", if t { "on" } else { "off" })));
    note.detail(said.join(", "));
    changed(&state);
    view(&state).await.map(Json)
}

/// `POST /api/notifications/channels/{channel}/test`: one message now, once,
/// whatever the switches and the pace; answers what the service said. The
/// text is fixed, and the address is the server's.
pub async fn test(State(state): AppState, note: Note, Path(name): Path<String>) -> Result<Json<Value>, ApiError> {
    let channel = state.given.channels.get(&name).cloned().ok_or_else(|| ApiError::not_found("channel"))?;
    if channel.setup() != Setup::Ready {
        return Err(ApiError::new(StatusCode::CONFLICT, format!("{} is not set up on the server yet: docs/notifications.md says how.", channel.label())));
    }
    let turn = state.testing.get(channel.name()).cloned().unwrap_or_default();
    let Ok(turn) = turn.try_lock_owned() else { return Err(ApiError::new(StatusCode::CONFLICT, "A test is being sent already: wait for its answer.")) };
    note.target(format!("channel {}", channel.name()));
    // In a task of its own: a page that is closed does not leave it half done.
    let sent = tokio::spawn(async move {
        let _turn = turn;
        let d = db::add_test(&state.pool, channel.name()).await?;
        note.happened();
        let answer = sender::send(channel.as_ref(), d.id, words::Message::test(state.given.origin.as_deref())).await;
        let end = match sender::after(&state.given.pace, &d, false, &answer) {
            sender::End::Again(_) if matches!(answer, super::channels::Answer::Unknown(_)) => sender::End::Over("unsure"),
            sender::End::Again(_) => sender::End::Over("gave_up"),
            end => end,
        };
        sender::settle(&state, channel.as_ref(), &d, &answer, end).await?;
        let list = view(&state).await?;
        let own = list["deliveries"].as_array().and_then(|l| l.iter().find(|v| v["id"] == json!(d.id)).cloned());
        Ok::<_, ApiError>(own.unwrap_or(Value::Null))
    });
    sent.await.map_err(|e| ApiError::internal("sending the test", e))?.map(Json)
}

async fn connected(state: &NotificationsState) -> Result<Option<Vec<String>>, ApiError> {
    match &state.given.sources.connected {
        Some(ask) => ask().await.map(Some).map_err(|e| ApiError::internal("reading the connected repositories", e)),
        None => Ok(None),
    }
}

/// `GET /api/notifications/repositories`.
pub async fn repositories(State(state): AppState) -> Result<Json<Value>, ApiError> {
    let silent = db::silenced(&state.pool).await?;
    let list = connected(&state).await?;
    let known = list.is_some();
    let list: Vec<Value> = list.unwrap_or_default().into_iter().map(|r| json!({ "silent": silent.contains(&r.to_lowercase()), "repository": r })).collect();
    Ok(Json(json!({ "repositories": list, "repositories_known": known })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Follow {
    silent: bool,
}

/// `PUT /api/notifications/repositories/{owner}/{name}`.
pub async fn change_repository(State(state): AppState, note: Note, Path((owner, name)): Path<(String, String)>, ApiJson(f): ApiJson<Follow>) -> Result<Json<Value>, ApiError> {
    let asked = format!("{owner}/{name}");
    let repository = connected(&state).await?.unwrap_or_default().into_iter().find(|r| r.eq_ignore_ascii_case(&asked)).ok_or_else(|| ApiError::not_found("connected repository"))?;
    {
        let _one = state.looking.lock().await;
        db::silence(&state.pool, &repository, f.silent).await?;
    }
    note.happened();
    note.target(format!("repository {repository}"));
    note.detail(if f.silent { "silenced" } else { "followed" });
    changed(&state);
    Ok(Json(json!({ "repository": repository, "silent": f.silent })))
}
