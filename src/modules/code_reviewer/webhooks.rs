//! GitHub's webhooks (decision 0040): where the server can be reached from
//! outside, a pull request is looked at as soon as GitHub says it changed,
//! instead of at the poller's next look.
//!
//! `POST /api/webhooks/github` checks the signature over the raw body, reads
//! which pull request is meant (`signed`), writes the delivery down and
//! answers; the work comes after. Every delivery with a right signature gets
//! the same answer, whatever it names. The work is the poller's own
//! (`poller::queue_new`) for that one pull request, asked of GitHub again,
//! one look of a repository at a time, so the two can neither judge
//! differently nor review one head twice.
//!
//! A review comment named by a `pull_request_review_comment` delivery is
//! looked at the same way for the answers to replies (`replies::named`).
//!
//! Beside a repository's webhook the poller goes on, less often
//! (`left_out`). Nothing here has to survive a stop: the first look after a
//! start leaves no repository out.

use super::signed::{self, Asks, Delivery, Secrets, Signature};
use super::{api, db, limits, model, notify, poller, replies, ReviewerState};
use crate::platform::log;
use crate::server::access::ClientAddress;
use crate::server::counters::Counters;
use crate::server::http::{self, ApiError};
use axum::body::Bytes;
use axum::extract::{FromRequest, Request, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::{DateTime, Utc};
use serde_json::json;
use sqlx::PgPool;
use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv6Addr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio::sync::{OwnedMutexGuard, Semaphore};
use uuid::Uuid;

/// The largest body read. A pull request event is some tens of kilobytes;
/// one with the longest description GitHub takes, all of it escaped and
/// given twice (edited), stays under this.
pub const MAX_BODY_BYTES: usize = 1_048_576;

const PATH: &str = "/api/webhooks/github";

/// How long a body may take to arrive: GitHub itself gives up after 10 s.
const BODY_WAIT: Duration = Duration::from_secs(10);

/// A look waits until a pull request has been still for this long, but
/// never longer than the second: a burst of pushes is one look.
const STILL: Duration = Duration::from_secs(3);
const AT_MOST: Duration = Duration::from_secs(10);

/// Pull requests asked of GitHub at the same time.
const LOOKS_AT_ONCE: usize = 4;

/// Refusals a minute from one address before it is told to wait.
const REFUSALS: u32 = 30;
const WINDOW: Duration = Duration::from_secs(60);
const MAX_ADDRESSES: usize = 10_000;

/// How long deliveries are kept. GitHub sends one again for 3 days.
const KEPT_DAYS: i32 = 7;
/// How many the page is given.
const LISTED: i64 = 30;

/// The poller looks this often at a repository whose webhook works.
const SAFETY_NET_MINS: i32 = 15;
/// It works when a pull request event of it came within this time.
const WORKS_HOURS: i32 = 24;

/// What the shell hands over.
#[derive(Debug, Clone, Default)]
pub struct Setup {
    pub secrets: Secrets,
    /// `REVIEWER_PUBLIC_URL`, for the address shown.
    pub public_origin: Option<String>,
}

type Key = (Uuid, i32);

struct Waiting {
    since: Instant,
    due: Instant,
    deliveries: Vec<Uuid>,
}

#[derive(Default)]
struct Refusals {
    by: HashMap<IpAddr, (Instant, u32)>,
    count: u64,
    last_at: Option<DateTime<Utc>>,
}

/// The module's state for webhooks: the secrets and what is under way.
pub struct Webhooks {
    setup: Setup,
    refusals: Mutex<Refusals>,
    /// Requests from an address with many refusals are checked one by one.
    lane: tokio::sync::Mutex<()>,
    /// The pull requests to look at, each once.
    waiting: Mutex<HashMap<Key, Waiting>>,
    /// One look of a repository at a time, the poller's or ours.
    looking: Mutex<HashMap<Uuid, Arc<tokio::sync::Mutex<()>>>>,
    at_once: Semaphore,
    /// The poller has looked everywhere once since the start.
    looked: AtomicBool,
    removed_old: Mutex<Option<Instant>>,
}

impl Default for Webhooks {
    fn default() -> Webhooks {
        Webhooks::new(Setup::default())
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// An IPv6 network is one sender: it has more addresses than can be counted.
fn sender(address: IpAddr) -> IpAddr {
    match address {
        IpAddr::V6(a) => IpAddr::V6(Ipv6Addr::from(u128::from(a) & !(u128::MAX >> 64))),
        v4 => v4,
    }
}

impl Refusals {
    fn many(&self, from: IpAddr, now: Instant) -> bool {
        self.by.get(&from).is_some_and(|(since, n)| *n >= REFUSALS && now < *since + WINDOW)
    }

    /// Counts one; how many this minute, and when the minute ends.
    fn add(&mut self, from: IpAddr, now: Instant) -> (u32, Duration) {
        self.count += 1;
        self.last_at = Some(Utc::now());
        if self.by.len() >= MAX_ADDRESSES && !self.by.contains_key(&from) {
            self.by.retain(|_, (since, _)| now < *since + WINDOW);
            if self.by.len() >= MAX_ADDRESSES {
                self.by.clear();
            }
        }
        let e = self.by.entry(from).or_insert((now, 0));
        if now >= e.0 + WINDOW {
            *e = (now, 0);
        }
        e.1 = e.1.saturating_add(1);
        (e.1, (e.0 + WINDOW).saturating_duration_since(now))
    }
}

impl Webhooks {
    /// Whether this server takes them.
    pub fn on(&self) -> bool {
        self.setup.secrets.any()
    }

    pub fn new(setup: Setup) -> Webhooks {
        Webhooks {
            setup,
            refusals: Default::default(),
            lane: Default::default(),
            waiting: Default::default(),
            looking: Default::default(),
            at_once: Semaphore::new(LOOKS_AT_ONCE),
            looked: AtomicBool::new(false),
            removed_old: Default::default(),
        }
    }

    /// The same answer for every wrong signature, and one line a minute in
    /// the server's log.
    fn refuse(&self, from: IpAddr, counters: &Counters) -> Response {
        counters.webhook("refused");
        let (n, wait) = lock(&self.refusals).add(from, Instant::now());
        if n == 1 {
            log::info("webhook.refused", "a delivery was refused: its signature is missing or not right (more from there within a minute are only counted)").address(from).write();
        }
        if n > REFUSALS {
            let mut res = ApiError::new(StatusCode::TOO_MANY_REQUESTS, "Too many deliveries whose signature is missing or not right.").into_response();
            res.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from(wait.as_secs() + 1));
            return res;
        }
        ApiError::new(StatusCode::UNAUTHORIZED, "The signature is missing or not right.").into_response()
    }

    /// Notes that the pull request is to be looked at; true when nobody
    /// waits for it yet, so the caller does.
    fn note(&self, key: Key, delivery: Uuid, now: Instant) -> bool {
        let mut waiting = lock(&self.waiting);
        if let Some(w) = waiting.get_mut(&key) {
            w.due = (now + STILL).min(w.since + AT_MOST);
            w.deliveries.push(delivery);
            return false;
        }
        waiting.insert(key, Waiting { since: now, due: now + STILL, deliveries: vec![delivery] });
        true
    }

    fn due(&self, key: &Key) -> Option<Instant> {
        lock(&self.waiting).get(key).map(|w| w.due)
    }

    fn take(&self, key: &Key) -> Vec<Uuid> {
        lock(&self.waiting).remove(key).map(|w| w.deliveries).unwrap_or_default()
    }

    fn looking_at(&self, repository: Uuid) -> Arc<tokio::sync::Mutex<()>> {
        lock(&self.looking).entry(repository).or_default().clone()
    }
}

/// `POST /api/webhooks/github`: 202 for every delivery whose signature is
/// right, before anything is done with it.
///
/// A right signature is accepted whatever its sender's address did before:
/// anyone can have GitHub itself send them wrong ones to this address, and
/// behind a proxy all may share one. Many refusals only slow the checking of
/// that address down, one request after another.
pub async fn receive(State(state): State<Arc<ReviewerState>>, req: Request) -> Response {
    let hooks = &state.webhooks;
    if !hooks.setup.secrets.any() {
        return ApiError::new(StatusCode::NOT_FOUND, "Webhooks are off on this server.").into_response();
    }
    let Some(ClientAddress(from)) = req.extensions().get::<ClientAddress>().copied() else {
        return ApiError::internal("knowing who asks", "the request did not pass the guard").into_response();
    };
    let from = sender(from);
    // Before a byte of the body is read.
    let Some(signature) = Signature::of(req.headers()) else { return hooks.refuse(from, &state.counters) };
    let headers = req.headers().clone();
    let body = match tokio::time::timeout(BODY_WAIT, Bytes::from_request(req, &())).await {
        Ok(Ok(b)) => b,
        Ok(Err(e)) => return http::bytes_rejection(e, MAX_BODY_BYTES).into_response(),
        Err(_) => return ApiError::new(StatusCode::REQUEST_TIMEOUT, "The request body took too long to arrive.").into_response(),
    };
    let many = lock(&hooks.refusals).many(from, Instant::now());
    let right = {
        let _one_by_one = if many { Some(hooks.lane.lock().await) } else { None };
        hooks.setup.secrets.signed(&signature, &body)
    };
    if !right {
        return hooks.refuse(from, &state.counters);
    }
    let delivery = match signed::read(&headers, &body) {
        Ok(d) => d,
        Err(why) => {
            state.counters.webhook("unreadable");
            return ApiError::bad_request(why).into_response();
        }
    };
    // In a task of its own: GitHub going away stops neither the writing nor
    // the work.
    let (written, answer) = tokio::sync::oneshot::channel();
    let work = state.clone();
    tokio::spawn(async move {
        let new = record(&work.pool, &delivery).await;
        let _ = written.send(new.is_ok());
        match new {
            Ok(true) => dealt_with(&work, delivery).await,
            Ok(false) => work.counters.webhook("repeated"),
            Err(e) => {
                work.counters.webhook("not_written");
                log::error("webhook.write_failed", "a delivery could not be written down").id("delivery", delivery.id).reason(e).write()
            }
        }
    });
    if answer.await.unwrap_or(false) {
        (StatusCode::ACCEPTED, Json(json!({ "status": "accepted" }))).into_response()
    } else {
        ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "The delivery could not be written down.").into_response()
    }
}

/// What came of a delivery.
#[derive(Debug, Clone, PartialEq)]
enum Outcome {
    /// With why it is held, when automatic reviews wait for a limit.
    Queued(Uuid, Option<String>),
    /// With the same, when the review in flight is one that waits.
    InFlight(Option<String>),
    /// With why, when it is no matter of commits.
    NothingNew(Option<&'static str>),
    Skipped(String),
    NotOpen,
    AutoOff,
    NotConnected,
    Paused(String),
    Failed(String),
    /// A reply to one of our comments, to be answered.
    Reply,
    RepliesOff,
}

impl Outcome {
    fn name(&self) -> &'static str {
        match self {
            Outcome::Queued(..) => "queued",
            Outcome::InFlight(_) => "in_flight",
            Outcome::NothingNew(_) => "nothing_new",
            Outcome::Skipped(_) => "skipped",
            Outcome::NotOpen => "not_open",
            Outcome::AutoOff => "auto_off",
            Outcome::NotConnected => "not_connected",
            Outcome::Paused(_) => "paused",
            Outcome::Failed(_) => "failed",
            Outcome::Reply => "reply",
            Outcome::RepliesOff => "replies_off",
        }
    }

    fn detail(&self) -> Option<&str> {
        match self {
            Outcome::Queued(_, held) | Outcome::InFlight(held) => held.as_deref(),
            Outcome::NothingNew(why) => *why,
            Outcome::Skipped(why) | Outcome::Paused(why) | Outcome::Failed(why) => Some(why),
            _ => None,
        }
    }

    /// Something may be left to do, so the poller's next look is not left
    /// out. GitHub can also answer with the commits of a moment ago.
    fn look_again(&self) -> bool {
        matches!(self, Outcome::InFlight(_) | Outcome::NothingNew(None) | Outcome::Paused(_) | Outcome::Failed(_))
    }
}

/// In words, for the page.
fn says(outcome: &str, detail: Option<&str>) -> String {
    let words = match outcome {
        "waiting" => "Being looked at",
        "queued" => "Review queued",
        "in_flight" => "A review of it is queued or running; what is new is reviewed after it",
        "nothing_new" => "Nothing new to review",
        "skipped" => "Not reviewed automatically",
        "not_open" => "The pull request is not open",
        "auto_off" => "Automatic review is off for this repository",
        "not_connected" => "This repository is not connected here",
        "paused" => "Automatic review is paused",
        "failed" => "Could not be looked at; left to the next poll",
        "left_to_poll" => "The server stopped first; left to the next poll",
        "reply" => "A reply to one of our comments",
        "replies_off" => "Replies are not answered in this repository",
        "ping" => "GitHub reached this server",
        _ => "Nothing to do for this event",
    };
    match detail {
        Some(d) => format!("{words}: {d}"),
        None => words.to_string(),
    }
}

/// The work a new delivery asks for, after it was answered.
async fn dealt_with(state: &Arc<ReviewerState>, delivery: Delivery) {
    state.events.publish("webhooks.changed", notify::webhooks(first_outcome(delivery.asks)));
    // The others are counted once it is known what came of them (`settle`).
    if matches!(delivery.asks, Asks::Ping | Asks::Nothing) {
        state.counters.webhook(first_outcome(delivery.asks));
    }
    remove_old(state).await;
    let (Some(name), Some(number)) = (&delivery.repository, delivery.number) else { return };
    if delivery.event == "pull_request_review_comment" {
        return comment(state, &delivery, name).await;
    }
    if let Err(e) = sqlx::query("UPDATE repositories SET webhook_at = now() WHERE lower(full_name) = lower($1)").bind(name).execute(&state.pool).await {
        log::warn("webhook.note_failed", "noting that a repository has a webhook failed").repository(name).reason(e).write();
    }
    if delivery.asks != Asks::Look {
        return;
    }
    let repository = match db::repository_named(&state.pool, name).await {
        Ok(Some(r)) if r.auto_review => r,
        Ok(r) => return settle(state, None, &[delivery.id], if r.is_some() { Outcome::AutoOff } else { Outcome::NotConnected }).await,
        Err(e) => {
            log::error("webhook.look_failed", "a repository's settings could not be read").repository(name).reason(e).write();
            return settle(state, None, &[delivery.id], Outcome::Failed("its settings could not be read".into())).await;
        }
    };
    let key = (repository.id, number);
    if !state.webhooks.note(key, delivery.id, Instant::now()) {
        return;
    }
    while let Some(due) = state.webhooks.due(&key).filter(|d| *d > Instant::now()) {
        tokio::time::sleep_until(due.into()).await;
    }
    let look = look_begins(state, key.0).await;
    let _slot = state.webhooks.at_once.acquire().await;
    // What comes from here on may be newer than what GitHub now answers.
    let deliveries = state.webhooks.take(&key);
    let outcome = looked_at(state, key).await;
    settle(state, Some(key.0), &deliveries, outcome).await;
    drop(look);
}

/// A review comment a delivery named: asked of GitHub and taken up as the
/// poller would (`replies::named`).
async fn comment(state: &Arc<ReviewerState>, delivery: &Delivery, name: &str) {
    let Asks::Reply(id) = delivery.asks else { return };
    let repository = match db::repository_named(&state.pool, name).await {
        Ok(Some(r)) => r,
        Ok(None) => return settle(state, None, &[delivery.id], Outcome::NotConnected).await,
        Err(e) => {
            log::error("webhook.look_failed", "a repository's settings could not be read").repository(name).reason(e).write();
            return settle(state, None, &[delivery.id], Outcome::Failed("its settings could not be read".into())).await;
        }
    };
    let _slot = state.webhooks.at_once.acquire().await;
    let outcome = match replies::named(state, &repository, id).await {
        Ok(replies::Named::TakenUp) => Outcome::Reply,
        Ok(replies::Named::Off) => Outcome::RepliesOff,
        Ok(replies::Named::Nothing) => Outcome::NothingNew(Some("it is no reply to one of our comments, or it was seen before")),
        Err(e) => {
            log::error("webhook.look_failed", "looking at the comment a delivery named failed").repository(name).reason(&e).write();
            Outcome::Failed(format!("{e:#}"))
        }
    };
    // Its webhook works, unless this one is left to the poller.
    let works = !matches!(outcome, Outcome::Failed(_));
    if let Err(e) = sqlx::query("UPDATE repositories SET reply_webhook_at = CASE WHEN $2 THEN now() END WHERE id = $1").bind(repository.id).bind(works).execute(&state.pool).await {
        log::warn("webhook.note_failed", "noting that a repository's webhook tells of comments failed").repository(name).reason(e).write();
    }
    settle(state, None, &[delivery.id], outcome).await;
}

/// Why a review the poller or a webhook queued does not run yet. A record
/// of now: a later reading may move the time.
fn held_for(hold: &limits::Hold) -> String {
    format!("held until {}. {}", hold.until.format("%Y-%m-%d %H:%M UTC"), hold.why)
}

/// The poller's look, at one pull request.
async fn looked_at(state: &Arc<ReviewerState>, (id, number): Key) -> Outcome {
    // As it is now: it was let wait.
    let repository = match db::get_repository(&state.pool, id).await {
        Ok(Some(r)) => r,
        Ok(None) => return Outcome::NotConnected,
        Err(e) => {
            log::error("webhook.look_failed", "a repository's settings could not be read").id("repository_id", id).reason(e).write();
            return Outcome::Failed("its settings could not be read".into());
        }
    };
    if !repository.auto_review {
        return Outcome::AutoOff;
    }
    if state.config.github_token.is_none() {
        return Outcome::Failed(api::NOT_CONNECTED.into());
    }
    if let Some(why) = state.auto_paused_now().await {
        return Outcome::Paused(why);
    }
    let (host, name) = (state.config.github(), repository.full_name.clone());
    let asked = tokio::task::spawn_blocking(move || crate::shared::github::GitHost::open_pull(&host, &name, number as u64)).await;
    let pull = match asked {
        Ok(Ok(Some(p))) => p,
        Ok(Ok(None)) => return Outcome::NotOpen,
        Ok(Err(e)) => {
            log::warn("webhook.github_failed", "a pull request could not be read").repository(&repository.full_name).pull(number as u64).reason(&e).write();
            return Outcome::Failed(format!("{e:#}"));
        }
        Err(e) => {
            log::error("webhook.stopped", "asking GitHub stopped unexpectedly").repository(&repository.full_name).pull(number as u64).reason(&e).write();
            return Outcome::Failed(format!("asking GitHub stopped unexpectedly: {e}"));
        }
    };
    let pulls = [pull];
    let found = match poller::queue_new(state, &repository, &pulls).await {
        Ok(f) => f,
        Err(why) => return Outcome::Failed(why),
    };
    if let Some(review) = found.queued.first() {
        log::info("webhook.queued", "a pull request was queued").repository(&repository.full_name).pull(number).review(*review).write();
        state.events.publish("repository.changed", notify::repository(repository.id));
        return Outcome::Queued(*review, found.held.as_ref().map(held_for));
    }
    let outcome = why_not(&repository, &pulls, &found);
    if let (Outcome::InFlight(_), Some(hold)) = (&outcome, &found.held) {
        // Only one that waits in the queue is held: not a person's, nor one running.
        match db::auto_queued(&state.pool, id, number).await {
            Ok(true) => return Outcome::InFlight(Some(held_for(hold))),
            Ok(false) => {}
            Err(e) => log::warn("webhook.read_failed", "the review in flight could not be read").repository(&repository.full_name).pull(number).reason(e).write(),
        }
    }
    outcome
}

/// Why a look queued nothing.
fn why_not(repository: &db::RepositoryRow, pulls: &[crate::shared::types::PullRequest; 1], found: &poller::Found) -> Outcome {
    let number = pulls[0].number;
    if let Some(rules) = model::skipped_now(repository, pulls, &found.reviewed, &found.history).get(&number) {
        return Outcome::Skipped(rules.iter().map(|r| r.why()).collect::<Vec<_>>().join(", "));
    }
    if found.in_flight || found.history.iter().any(|h| h.pr_number as u64 == number && h.in_flight) {
        return Outcome::InFlight(None);
    }
    if !found.reviewed.iter().any(|n| *n as u64 == number) {
        return Outcome::NothingNew(Some("it was opened before automatic review was switched on"));
    }
    Outcome::NothingNew((!repository.review_new_commits).then_some("new commits are not reviewed automatically in this repository"))
}

/// Writes what came of the deliveries one look was for.
async fn settle(state: &ReviewerState, repository: Option<Uuid>, deliveries: &[Uuid], outcome: Outcome) {
    deliveries.iter().for_each(|_| state.counters.webhook(outcome.name()));
    let review = if let Outcome::Queued(id, _) = outcome { Some(id) } else { None };
    let written = sqlx::query("UPDATE webhook_deliveries SET outcome = $2, detail = $3, review_id = $4 WHERE id = ANY($1)")
        .bind(deliveries)
        .bind(outcome.name())
        .bind(outcome.detail())
        .bind(review)
        .execute(&state.pool)
        .await;
    if let Err(e) = written {
        log::error("webhook.write_failed", "what came of a delivery could not be written").word("result", outcome.name()).reason(e).write();
    }
    if let (Some(id), true) = (repository, outcome.look_again()) {
        if let Err(e) = sqlx::query("UPDATE repositories SET look_wanted_at = clock_timestamp() WHERE id = $1").bind(id).execute(&state.pool).await {
            log::error("webhook.write_failed", "asking for another look failed").id("repository_id", id).reason(e).write();
        }
    }
    state.events.publish("webhooks.changed", notify::webhooks(outcome.name()));
}

/// What is written of a delivery as it arrives.
fn first_outcome(asks: Asks) -> &'static str {
    match asks {
        Asks::Look | Asks::Reply(_) => "waiting",
        Asks::Ping => "ping",
        Asks::Nothing => "ignored",
    }
}

/// Writes a delivery down; false when it came before.
async fn record(pool: &PgPool, d: &Delivery) -> sqlx::Result<bool> {
    Ok(sqlx::query("INSERT INTO webhook_deliveries (id, event, action, repository, pr_number, outcome) VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (id) DO NOTHING")
        .bind(d.id)
        .bind(&d.event)
        .bind(&d.action)
        .bind(&d.repository)
        .bind(d.number)
        .bind(first_outcome(d.asks))
        .execute(pool)
        .await?
        .rows_affected()
        == 1)
}

/// Once an hour, while deliveries come.
async fn remove_old(state: &ReviewerState) {
    {
        let mut last = lock(&state.webhooks.removed_old);
        if last.is_some_and(|t| t.elapsed() < Duration::from_secs(3600)) {
            return;
        }
        *last = Some(Instant::now());
    }
    if let Err(e) = sqlx::query("DELETE FROM webhook_deliveries WHERE received_at < now() - make_interval(days => $1)").bind(KEPT_DAYS).execute(&state.pool).await {
        log::warn("webhook.sweep_failed", "removing old deliveries failed").reason(e).write();
    }
}

/// At start: what a stopped server had answered and not looked at is the
/// first poll's.
pub async fn left_over(state: &ReviewerState) -> sqlx::Result<()> {
    let n = sqlx::query("UPDATE webhook_deliveries SET outcome = 'left_to_poll' WHERE outcome = 'waiting'").execute(&state.pool).await?.rows_affected();
    // The poller reads every repository's comments once, too.
    sqlx::query("UPDATE repositories SET reply_webhook_at = NULL").execute(&state.pool).await?;
    if n > 0 {
        log::info("webhook.left_over", "deliveries were not looked at before the server stopped; the first poll does").count("deliveries", n).write();
    }
    match (state.webhooks.setup.secrets.any(), state.webhooks.setup.secrets.two()) {
        (true, two) => log::info("webhook.on", "webhooks are on").word("route", PATH).word("secrets", if two { "two" } else { "one" }).write(),
        _ => log::info("webhook.off", "webhooks are off (REVIEWER_WEBHOOK_SECRET is not set); new pull requests are found by polling").write(),
    }
    Ok(())
}

/// The repositories the poller leaves out this time: those whose webhook
/// works, looked at within `SAFETY_NET_MINS` with nothing found, with
/// nothing since that a webhook does not tell of (a setting changed, a
/// delivery not dealt with, a review that ran while commits arrived). None
/// without a secret, at the first look after a start, or when it cannot be
/// read.
pub async fn left_out(state: &ReviewerState) -> HashSet<Uuid> {
    let first = !state.webhooks.looked.swap(true, Ordering::Relaxed);
    if first || !state.webhooks.setup.secrets.any() {
        return HashSet::new();
    }
    left_out_of(&state.pool).await.map(HashSet::from_iter).unwrap_or_else(|e| {
        log::warn("poll.read_failed", "which repositories have a webhook could not be read, so all are looked at").reason(&e).write();
        HashSet::new()
    })
}

async fn left_out_of(pool: &PgPool) -> sqlx::Result<Vec<Uuid>> {
    sqlx::query_scalar(
        "SELECT r.id FROM repositories r
         WHERE r.webhook_at > now() - make_interval(hours => $1) AND r.looked_at > now() - make_interval(mins => $2)
           AND (r.look_wanted_at IS NULL OR r.look_wanted_at < r.looked_at)
           AND NOT EXISTS (SELECT 1 FROM reviews v WHERE v.repository_id = r.id AND (v.status IN ('queued', 'running') OR v.finished_at > r.looked_at))",
    )
    .bind(WORKS_HOURS)
    .bind(SAFETY_NET_MINS)
    .fetch_all(pool)
    .await
}

/// A look at a repository: while it lasts no other one of it is made, so
/// what GitHub answered is still what is judged when a review is queued.
pub struct Look {
    repository: Uuid,
    began: Option<DateTime<Utc>>,
    _alone: OwnedMutexGuard<()>,
}

pub async fn look_begins(state: &ReviewerState, repository: Uuid) -> Look {
    let alone = state.webhooks.looking_at(repository).lock_owned().await;
    // The database's clock, as every time it is compared with.
    let began = sqlx::query_scalar("SELECT clock_timestamp()").fetch_one(&state.pool).await.ok();
    Look { repository, began, _alone: alone }
}

impl Look {
    /// The poller's whole look is over. `clean`: it worked and found nothing.
    pub async fn ended(self, state: &ReviewerState, clean: bool) {
        let at = self.began.filter(|_| clean);
        if let Err(e) = sqlx::query("UPDATE repositories SET looked_at = $2 WHERE id = $1").bind(self.repository).bind(at).execute(&state.pool).await {
            log::warn("poll.write_failed", "noting a look failed").id("repository_id", self.repository).reason(e).write();
        }
    }
}

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    received_at: DateTime<Utc>,
    event: String,
    action: Option<String>,
    repository: Option<String>,
    pr_number: Option<i32>,
    outcome: String,
    detail: Option<String>,
    review_id: Option<Uuid>,
}

/// `GET /api/webhooks`: whether they are on, the address to give GitHub,
/// and the last deliveries. Never a secret.
pub async fn list(State(state): State<Arc<ReviewerState>>) -> Result<Json<serde_json::Value>, ApiError> {
    let rows: Vec<Row> = sqlx::query_as("SELECT * FROM webhook_deliveries ORDER BY received_at DESC, id LIMIT $1").bind(LISTED).fetch_all(&state.pool).await?;
    let setup = &state.webhooks.setup;
    let refused = {
        let r = lock(&state.webhooks.refusals);
        json!({ "count": r.count, "last_at": r.last_at })
    };
    let deliveries: Vec<serde_json::Value> = rows
        .into_iter()
        .map(|r| {
            json!({ "id": r.id, "received_at": r.received_at, "event": r.event, "action": r.action, "repository": r.repository, "number": r.pr_number,
                    "outcome": r.outcome, "says": says(&r.outcome, r.detail.as_deref()), "review_id": r.review_id })
        })
        .collect();
    Ok(Json(json!({
        "secret_set": setup.secrets.any(),
        "previous_secret_set": setup.secrets.two(),
        "path": PATH,
        "address": setup.public_origin.as_ref().map(|o| format!("{o}{PATH}")),
        "polled_every_mins": SAFETY_NET_MINS,
        "kept_days": KEPT_DAYS,
        "refused": refused,
        "deliveries": deliveries,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::code_reviewer::check::tests::module;
    use axum::extract::Path;
    use axum::routing::get;
    use serde_json::Value;
    use std::sync::atomic::AtomicUsize;
    use tower::ServiceExt;

    const KEY: &str = "a secret made up for these tests only";

    #[test]
    fn an_address_with_many_refusals_is_told_to_wait_and_forgotten_after_a_minute() {
        let (a, b): (IpAddr, IpAddr) = ("203.0.113.7".parse().unwrap(), "203.0.113.8".parse().unwrap());
        let t = Instant::now();
        let mut r = Refusals::default();
        for n in 1..=REFUSALS {
            assert!(!r.many(a, t));
            assert_eq!(r.add(a, t), (n, WINDOW));
        }
        assert!(r.many(a, t) && !r.many(b, t));
        assert!(!r.many(a, t + WINDOW));
        assert_eq!(r.add(a, t + WINDOW).0, 1);
        assert_eq!(r.count, u64::from(REFUSALS) + 1);
        // Bounded, whatever comes.
        for i in 0..(MAX_ADDRESSES as u32 + 10) {
            r.add(IpAddr::V4(i.into()), t + WINDOW);
        }
        assert!(r.by.len() <= MAX_ADDRESSES);
        // One IPv6 network is one sender.
        let of = |s: &str| sender(s.parse().unwrap());
        assert_eq!(of("2001:db8:1:2:3::4"), of("2001:db8:1:2:ffff::1"));
        assert_ne!(of("2001:db8:1:2::1"), of("2001:db8:1:3::1"));
    }

    #[test]
    fn deliveries_of_one_pull_request_wait_together_and_not_for_ever() {
        let hooks = Webhooks::default();
        let (repo, t) = (Uuid::new_v4(), Instant::now());
        let ids: Vec<Uuid> = (0..4).map(|_| Uuid::new_v4()).collect();
        let s = Duration::from_secs;
        assert!(hooks.note((repo, 1), ids[0], t) && hooks.note((repo, 2), ids[3], t));
        assert_eq!(hooks.due(&(repo, 1)), Some(t + STILL));
        assert!(!hooks.note((repo, 1), ids[1], t + s(2)));
        assert_eq!(hooks.due(&(repo, 1)), Some(t + s(2) + STILL));
        assert!(!hooks.note((repo, 1), ids[2], t + s(9)));
        assert_eq!(hooks.due(&(repo, 1)), Some(t + AT_MOST));
        assert_eq!(hooks.take(&(repo, 1)), ids[..3]);
        assert!(hooks.due(&(repo, 1)).is_none() && hooks.note((repo, 1), ids[0], t));
    }

    /// GitHub's answers: every pull request here has this one's head.
    struct Hub {
        pull: Mutex<Value>,
        asked: AtomicUsize,
        listed: AtomicUsize,
    }

    impl Hub {
        fn set(&self, key: &str, value: Value) {
            self.pull.lock().unwrap()[key] = value;
        }
        fn head(&self, c: char) {
            self.set("head", json!({"sha": c.to_string().repeat(40), "ref": "f"}));
        }
    }

    async fn serve(hub: Arc<Hub>) -> String {
        let (one, all) = (hub.clone(), hub);
        let app = axum::Router::new()
            .route("/repos/{o}/{r}/pulls/{n}", get(move |Path((_, _, n)): Path<(String, String, u64)>| async move {
                one.asked.fetch_add(1, Ordering::Relaxed);
                let mut v = one.pull.lock().unwrap().clone();
                v["number"] = n.into();
                Json(v)
            }))
            .route("/repos/{o}/{r}/pulls", get(move || async move {
                all.listed.fetch_add(1, Ordering::Relaxed);
                Json(json!([all.pull.lock().unwrap().clone()]))
            }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        url
    }

    /// The module with webhooks on, automatic review of `o/r` on, and tables
    /// of its own, only when `REVIEWER_TEST_DATABASE_URL` names a database.
    fn with_hooks<F: std::future::Future<Output = ()> + Send + 'static>(body: impl FnOnce(Arc<ReviewerState>, Arc<Hub>, Uuid) -> F) {
        let Ok(url) = std::env::var("REVIEWER_TEST_DATABASE_URL") else { return };
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let schema = format!("hooks_{}", Uuid::new_v4().simple());
            let mut state = Arc::try_unwrap(module(&url, &schema, Default::default()).await).ok().unwrap();
            let pull = json!({"number": 1, "title": "t", "state": "open", "user": {"login": "ann"}, "draft": false, "html_url": "https://github.com/o/r/pull/1", "head": {"sha": "a".repeat(40), "ref": "f"},
                "base": {"ref": "main"}, "created_at": "2099-12-22T00:00:00Z", "updated_at": "2099-12-22T00:00:00Z"});
            let hub = Arc::new(Hub { pull: Mutex::new(pull), asked: AtomicUsize::new(0), listed: AtomicUsize::new(0) });
            state.config.github_api_url = serve(hub.clone()).await;
            state.webhooks = Webhooks::new(Setup { secrets: Secrets::of(KEY, None), public_origin: Some("https://reviews.example".into()) });
            let pool = state.pool.clone();
            let repo = Uuid::new_v4();
            db::insert_repository(&pool, repo, "o/r").await.unwrap().unwrap();
            let on = model::RepositorySettings { auto_review: Some(true), review_new_commits: Some(true), ..Default::default() };
            db::update_settings(&pool, repo, &on, None).await.unwrap();
            let ran = tokio::spawn(body(Arc::new(state), hub, repo)).await;
            sqlx::query(sqlx::AssertSqlSafe(format!("DROP SCHEMA {schema} CASCADE"))).execute(&pool).await.unwrap();
            ran.unwrap();
        });
    }

    fn opened(repository: &str, number: i32) -> String {
        json!({"action": "synchronize", "number": number, "repository": {"full_name": repository}}).to_string()
    }

    async fn send(state: &Arc<ReviewerState>, id: Uuid, signature: Option<&str>, body: String) -> (u16, Value) {
        send_as(state, "pull_request", id, signature, body).await
    }

    async fn send_as(state: &Arc<ReviewerState>, event: &str, id: Uuid, signature: Option<&str>, body: String) -> (u16, Value) {
        let mut req = axum::http::Request::post("/webhooks/github").header("content-type", "application/json").header("x-github-event", event).header("x-github-delivery", id.to_string());
        if let Some(s) = signature {
            req = req.header("x-hub-signature-256", s);
        }
        let from: IpAddr = "203.0.113.7".parse().unwrap();
        let res = super::super::router(state.clone()).layer(axum::Extension(ClientAddress(from))).oneshot(req.body(axum::body::Body::from(body)).unwrap()).await.unwrap();
        let status = res.status().as_u16();
        (status, serde_json::from_slice(&axum::body::to_bytes(res.into_body(), 1 << 20).await.unwrap()).unwrap())
    }

    async fn deliver(state: &Arc<ReviewerState>, repository: &str, number: i32) -> Uuid {
        let (id, body) = (Uuid::new_v4(), opened(repository, number));
        assert_eq!(send(state, id, Some(&signed::sign(KEY, body.as_bytes())), body).await, (202, json!({"status": "accepted"})));
        id
    }

    /// What came of it, once it is known.
    async fn came_of(state: &ReviewerState, id: Uuid) -> (String, Option<String>) {
        for _ in 0..300 {
            let got: (String, Option<String>) = sqlx::query_as("SELECT outcome, detail FROM webhook_deliveries WHERE id = $1").bind(id).fetch_one(&state.pool).await.unwrap();
            if got.0 != "waiting" {
                return got;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("never dealt with");
    }

    async fn count(state: &ReviewerState, what: &'static str) -> i64 {
        sqlx::query_scalar(what).fetch_one(&state.pool).await.unwrap()
    }

    const REVIEWS: &str = "SELECT count(*) FROM reviews";
    const DELIVERIES: &str = "SELECT count(*) FROM webhook_deliveries";

    #[test]
    fn only_a_right_signature_does_anything_and_every_right_one_is_answered_alike() {
        with_hooks(|state, hub, _| async move {
            let body = opened("o/r", 1);
            let right = signed::sign(KEY, body.as_bytes());
            let changed = opened("o/r", 2);
            for (signature, body) in [(None, &body), (Some("sha256=00"), &body), (Some(signed::sign("another secret", body.as_bytes()).as_str()), &body), (Some(right.as_str()), &changed)] {
                assert_eq!(send(&state, Uuid::new_v4(), signature, body.clone()).await.0, 401);
            }
            // As many wrong ones as anyone likes, from the same address: the
            // right one after them is taken.
            for _ in 0..REFUSALS {
                send(&state, Uuid::new_v4(), None, body.clone()).await;
            }
            assert_eq!(send(&state, Uuid::new_v4(), None, body.clone()).await.0, 429);
            assert_eq!(count(&state, DELIVERIES).await, 0);
            // Too large, signed or not.
            let large = "x".repeat(MAX_BODY_BYTES + 1);
            assert_eq!(send(&state, Uuid::new_v4(), Some(&signed::sign(KEY, large.as_bytes())), large).await.0, 413);
            let known = deliver(&state, "O/R", 1).await;
            let unknown = deliver(&state, "nobody/nothing", 1).await;
            assert_eq!(came_of(&state, unknown).await.0, "not_connected");
            assert_eq!(came_of(&state, known).await.0, "queued");
            // The same delivery again: the same answer, nothing done.
            assert_eq!(send(&state, known, Some(&right), body.clone()).await.0, 202);
            tokio::time::sleep(STILL + Duration::from_millis(500)).await;
            assert_eq!((count(&state, REVIEWS).await, count(&state, DELIVERIES).await, hub.asked.load(Ordering::Relaxed)), (1, 2, 1));
            // Off: nothing is done, whatever the signature.
            let mut off = Arc::try_unwrap(state).ok().unwrap();
            off.webhooks = Webhooks::default();
            let off = Arc::new(off);
            assert_eq!(send(&off, Uuid::new_v4(), Some(&right), body).await.0, 404);
            assert_eq!(count(&off, DELIVERIES).await, 2);
        });
    }

    #[test]
    fn a_burst_and_a_poll_at_the_same_moment_make_one_review_of_the_last_head() {
        with_hooks(|state, hub, _| async move {
            let mut ids = vec![];
            for c in ['a', 'b', 'c'] {
                hub.head(c);
                ids.push(deliver(&state, "o/r", 1).await);
            }
            // Polls all the while the look is made.
            for _ in 0..40 {
                tokio::join!(poller::poll_once(&state), tokio::time::sleep(Duration::from_millis(100)));
            }
            for id in ids {
                let (outcome, _) = came_of(&state, id).await;
                assert!(outcome == "queued" || outcome == "in_flight", "{outcome}");
            }
            assert_eq!(count(&state, REVIEWS).await, 1);
            assert_eq!(sqlx::query_scalar::<_, String>("SELECT head_sha FROM reviews").fetch_one(&state.pool).await.unwrap(), "c".repeat(40));
            assert_eq!(hub.asked.load(Ordering::Relaxed), 1);
        });
    }

    /// Both decided on what was true before the other's review was done.
    #[test]
    fn a_head_reviewed_meanwhile_is_not_queued_again() {
        with_hooks(|state, _, repo| async move {
            let stored = model::StoredRequest { repo: None, base: None, head: None, diff_file: None, guidelines: None, checks: false, pull_repo: Some("o/r".into()), pull_number: Some(1), pull_url: None };
            let q = |c: char, follow: bool, trigger: model::Trigger| model::QueuedPull { stored: stored.clone(), repository_id: repo, number: 1, head_sha: c.to_string().repeat(40), trigger, post: false, follow, rest_of: None, over_held: false };
            let insert = |q: model::QueuedPull| { let pool = state.pool.clone(); async move { db::insert_pull(&pool, Uuid::new_v4(), &q).await.unwrap() } };
            assert!(matches!(insert(q('a', false, model::Trigger::Auto)).await, db::Queued::Inserted(_)));
            sqlx::query("UPDATE reviews SET status = 'failed', finished_at = now()").execute(&state.pool).await.unwrap();
            assert!(matches!(insert(q('a', false, model::Trigger::Auto)).await, db::Queued::NothingNew(_)));
            assert!(matches!(insert(q('b', false, model::Trigger::Auto)).await, db::Queued::NothingNew(_)));
            assert!(matches!(insert(q('a', true, model::Trigger::Auto)).await, db::Queued::NothingNew(_)));
            // By hand, as ever.
            assert!(matches!(insert(q('a', false, model::Trigger::Manual)).await, db::Queued::Inserted(_)));
        });
    }

    /// The state with reviews on Claude Code, whose 5-hour limit was said to
    /// be reached and resets in an hour.
    async fn at_a_limit(state: Arc<ReviewerState>) -> Arc<ReviewerState> {
        let mut state = Arc::try_unwrap(state).ok().unwrap();
        state.config.jobs.globals.provider = Some(crate::platform::provider::Provider::ClaudeCli);
        let now = Utc::now();
        let line = json!({"type": "rate_limit_event", "rate_limit_info": {"status": "rejected", "rateLimitType": "five_hour", "resetsAt": now.timestamp() + 3600}}).to_string();
        let reading = crate::platform::limits::read_events(&line, now).unwrap();
        db::save_limits(&state.pool, "claude-cli", reading, now, crate::platform::limits::merge).await.unwrap();
        Arc::new(state)
    }

    fn is_held(detail: &Option<String>) -> bool {
        detail.as_deref().is_some_and(|d| d.starts_with("held until ") && d.ends_with(" UTC. The Claude subscription's 5-hour limit is reached."))
    }

    #[test]
    fn near_a_limit_a_delivery_is_held_as_a_poll_is_and_says_so() {
        with_hooks(|state, hub, repo| async move {
            let state = at_a_limit(state).await;
            // Another one waiting before it, so the place in the queue tells.
            let before = "INSERT INTO reviews (id, request, status, trigger, repository_id, pr_number, head_sha) SELECT gen_random_uuid(), '{}', 'queued', 'auto', id, 9, 'x' FROM repositories";
            let mut events = state.events.subscribe();
            let mut told = vec![];
            for by_webhook in [false, true] {
                sqlx::query("DELETE FROM reviews").execute(&state.pool).await.unwrap();
                sqlx::query(before).execute(&state.pool).await.unwrap();
                if by_webhook {
                    let (outcome, detail) = came_of(&state, deliver(&state, "o/r", 1).await).await;
                    assert!(outcome == "queued" && is_held(&detail), "{outcome} {detail:?}");
                } else {
                    poller::poll_once(&state).await;
                }
                assert!(db::claim(&state.pool, true).await.unwrap().is_none());
                let mut event = loop {
                    if let crate::server::events::Received::Event(e) = events.next().await {
                        if e.kind == "review.queued" {
                            break e.data;
                        }
                    }
                };
                event.as_object_mut().unwrap().remove("id");
                told.push(event);
            }
            assert_eq!(told[0], told[1]);
            // New commits while it waits: no second review, and the reason.
            hub.head('b');
            let (outcome, detail) = came_of(&state, deliver(&state, "o/r", 1).await).await;
            assert!(outcome == "in_flight" && is_held(&detail), "{outcome} {detail:?}");
            assert_eq!(count(&state, "SELECT count(*) FROM reviews WHERE pr_number = 1").await, 1);
            let Json(v) = list(State(state.clone())).await.unwrap();
            let says: Vec<&str> = v["deliveries"].as_array().unwrap().iter().map(|d| d["says"].as_str().unwrap()).collect();
            assert!(says[1].starts_with("Review queued: held until ") && says[0].contains("reviewed after it: held until "), "{says:?}");
            // A person's review in flight is not held, so nothing says it is.
            sqlx::query("UPDATE reviews SET trigger = 'manual' WHERE pr_number = 1").execute(&state.pool).await.unwrap();
            assert_eq!(came_of(&state, deliver(&state, "o/r", 1).await).await, ("in_flight".into(), None));
            assert!(!db::auto_queued(&state.pool, repo, 1).await.unwrap() && db::auto_queued(&state.pool, repo, 9).await.unwrap());
        });
    }

    #[test]
    fn a_review_put_back_on_a_limit_is_still_to_run_and_never_queued_twice() {
        with_hooks(|state, _, repo| async move {
            let state = at_a_limit(state).await;
            // Claimed before the limit was known, refused, put back.
            assert_eq!(came_of(&state, deliver(&state, "o/r", 1).await).await.0, "queued");
            let id = db::claim(&state.pool, false).await.unwrap().unwrap().id;
            assert!(db::requeue_auto(&state.pool, id).await.unwrap());
            let (outcome, detail) = came_of(&state, deliver(&state, "o/r", 1).await).await;
            assert!(outcome == "in_flight" && is_held(&detail), "{outcome} {detail:?}");
            poller::poll_once(&state).await;
            // What a look decided a moment before is told the same.
            let stored = model::StoredRequest { repo: None, base: None, head: None, diff_file: None, guidelines: None, checks: false, pull_repo: Some("o/r".into()), pull_number: Some(1), pull_url: None };
            for (c, follow) in [('a', false), ('a', true), ('b', true)] {
                let q = model::QueuedPull { stored: stored.clone(), repository_id: repo, number: 1, head_sha: c.to_string().repeat(40), trigger: model::Trigger::Auto, post: false, follow, rest_of: None, over_held: false };
                assert!(matches!(db::insert_pull(&state.pool, Uuid::new_v4(), &q).await.unwrap(), db::Queued::InFlight));
            }
            assert_eq!(count(&state, REVIEWS).await, 1);
            // Held, then run once: the same review, and its head is done.
            assert!(db::claim(&state.pool, true).await.unwrap().is_none());
            assert_eq!(db::claim(&state.pool, false).await.unwrap().map(|r| r.id), Some(id));
            sqlx::query("UPDATE reviews SET status = 'done', finished_at = clock_timestamp()").execute(&state.pool).await.unwrap();
            assert_eq!(came_of(&state, deliver(&state, "o/r", 1).await).await, ("nothing_new".into(), None));
            assert_eq!(count(&state, REVIEWS).await, 1);
        });
    }

    #[test]
    fn a_webhook_is_held_to_the_pollers_rules() {
        with_hooks(|state, hub, repo| async move {
            hub.set("draft", true.into());
            let draft = deliver(&state, "o/r", 1).await;
            assert_eq!(came_of(&state, draft).await, ("skipped".into(), Some("draft".into())));
            hub.set("draft", false.into());
            hub.set("state", "closed".into());
            let closed = deliver(&state, "o/r", 1).await;
            assert_eq!(came_of(&state, closed).await.0, "not_open");
            hub.set("state", "open".into());
            hub.set("created_at", "2020-01-01T00:00:00Z".into());
            let old = deliver(&state, "o/r", 1).await;
            assert_eq!(came_of(&state, old).await.0, "nothing_new");
            assert_eq!(count(&state, REVIEWS).await, 0);
            let off = model::RepositorySettings { auto_review: Some(false), ..Default::default() };
            db::update_settings(&state.pool, repo, &off, None).await.unwrap();
            let off = deliver(&state, "o/r", 1).await;
            assert_eq!(came_of(&state, off).await.0, "auto_off");
        });
    }

    /// Off, a repository costs GitHub nothing: no poll, and no delivery for
    /// it, asks anything, whichever way it was switched off.
    #[test]
    fn a_repository_with_automatic_review_off_is_never_asked_about() {
        with_hooks(|state, hub, repo| async move {
            let asked = || (hub.listed.load(Ordering::Relaxed), hub.asked.load(Ordering::Relaxed));
            let on = db::get_repository(&state.pool, repo).await.unwrap().unwrap();
            let switch = |on: bool| model::RepositorySettings { auto_review: Some(on), ..Default::default() };
            db::update_settings(&state.pool, repo, &switch(false), None).await.unwrap();
            db::insert_repository(&state.pool, Uuid::new_v4(), "o/never").await.unwrap().unwrap();
            for _ in 0..3 {
                poller::poll_once(&state).await;
            }
            let off = db::get_repository(&state.pool, repo).await.unwrap().unwrap();
            assert!(on.auto_since.is_some() && off.auto_since.is_none());
            assert_eq!(poller::one(&state, &off).await.unwrap().queued.len(), 0);
            for name in ["o/r", "o/never"] {
                let id = deliver(&state, name, 1).await;
                assert_eq!(came_of(&state, id).await.0, "auto_off");
            }
            assert_eq!(asked(), (0, 0));
            assert!(sqlx::query_scalar::<_, bool>("SELECT bool_and(looked_at IS NULL AND last_polled_at IS NULL) FROM repositories").fetch_one(&state.pool).await.unwrap());
            // On again, one poll is one request.
            db::update_settings(&state.pool, repo, &switch(true), None).await.unwrap();
            poller::poll_once(&state).await;
            assert_eq!(asked(), (1, 0));
        });
    }

    #[test]
    fn a_repository_whose_webhook_works_is_polled_less_often_and_never_when_something_is_open() {
        with_hooks(|state, hub, repo| async move {
            let listed = || hub.listed.load(Ordering::Relaxed);
            let set = |sql: &'static str| sqlx::query(sql).execute(&state.pool);
            hub.set("created_at", "2020-01-01T00:00:00Z".into());
            // No webhook: every poll looks.
            poller::poll_once(&state).await;
            poller::poll_once(&state).await;
            assert_eq!(listed(), 2);
            set("UPDATE repositories SET webhook_at = now()").await.unwrap();
            poller::poll_once(&state).await;
            assert_eq!(listed(), 2);
            // The safety net.
            set("UPDATE repositories SET looked_at = now() - interval '16 minutes'").await.unwrap();
            poller::poll_once(&state).await;
            poller::poll_once(&state).await;
            assert_eq!(listed(), 3);
            // A setting changed.
            db::update_settings(&state.pool, repo, &Default::default(), None).await.unwrap();
            poller::poll_once(&state).await;
            poller::poll_once(&state).await;
            assert_eq!(listed(), 4);
            // A review that ran, during which commits may have come.
            set("INSERT INTO reviews (id, request, status, repository_id, pr_number, head_sha) SELECT gen_random_uuid(), '{}', 'running', id, 9, 'x' FROM repositories").await.unwrap();
            poller::poll_once(&state).await;
            assert_eq!(listed(), 5);
            set("UPDATE reviews SET status = 'failed', finished_at = clock_timestamp()").await.unwrap();
            poller::poll_once(&state).await;
            poller::poll_once(&state).await;
            assert_eq!(listed(), 6);
            // No delivery for a day.
            set("UPDATE repositories SET webhook_at = now() - interval '25 hours'").await.unwrap();
            poller::poll_once(&state).await;
            assert_eq!(listed(), 7);
            // A new start leaves none out.
            set("UPDATE repositories SET webhook_at = now()").await.unwrap();
            state.webhooks.looked.store(false, Ordering::Relaxed);
            poller::poll_once(&state).await;
            poller::poll_once(&state).await;
            assert_eq!(listed(), 8);
        });
    }

    #[test]
    fn what_a_stopped_server_left_is_said_and_old_deliveries_go() {
        with_hooks(|state, _, _| async move {
            sqlx::query("INSERT INTO webhook_deliveries (id, event, outcome, received_at) VALUES (gen_random_uuid(), 'pull_request', 'waiting', now()), (gen_random_uuid(), 'push', 'ignored', now() - interval '8 days')").execute(&state.pool).await.unwrap();
            left_over(&state).await.unwrap();
            remove_old(&state).await;
            let Json(v) = list(State(state.clone())).await.unwrap();
            assert_eq!(v["deliveries"].as_array().unwrap().len(), 1, "{v}");
            assert_eq!((v["deliveries"][0]["outcome"].as_str(), v["address"].as_str(), v["secret_set"].as_bool()), (Some("left_to_poll"), Some("https://reviews.example/api/webhooks/github"), Some(true)));
            assert!(!v.to_string().contains(KEY));
        });
    }

    /// What the metrics say of webhooks and polls: one for each delivery,
    /// and one for each repository in a round, the paused ones too.
    #[test]
    fn each_delivery_and_each_look_is_counted_once_by_what_came_of_it() {
        with_hooks(|state, _, _| async move {
            let hooks = |state: &ReviewerState| state.counters.snapshot().webhooks.into_iter().filter(|(_, n)| *n > 0).collect::<std::collections::BTreeMap<_, _>>();
            let polls = |state: &ReviewerState| state.counters.snapshot().polls.into_iter().filter(|(_, n)| *n > 0).collect::<std::collections::BTreeMap<_, _>>();
            // Three of one pull request wait together: one look, three counts.
            let burst = futures_util::future::join_all((0..3).map(|_| deliver(&state, "o/r", 1))).await;
            for id in &burst {
                assert_eq!(came_of(&state, *id).await.0, "queued");
            }
            assert_eq!(hooks(&state), [("queued", 3)].into());
            // The same one again, a wrong signature, one of a repository not connected.
            let body = opened("o/r", 1);
            assert_eq!(send(&state, burst[0], Some(&signed::sign(KEY, body.as_bytes())), body.clone()).await.0, 202);
            assert_eq!(send(&state, Uuid::new_v4(), Some("sha256=00"), body.clone()).await.0, 401);
            let elsewhere = deliver(&state, "o/elsewhere", 1).await;
            assert_eq!(came_of(&state, elsewhere).await.0, "not_connected");
            tokio::time::sleep(Duration::from_millis(100)).await;
            assert_eq!(hooks(&state), [("not_connected", 1), ("queued", 3), ("refused", 1), ("repeated", 1)].into());
            // One the database does not take: GitHub is told, and it is counted.
            sqlx::query("ALTER TABLE webhook_deliveries RENAME TO webhook_deliveries_away").execute(&state.pool).await.unwrap();
            assert_eq!(send(&state, Uuid::new_v4(), Some(&signed::sign(KEY, body.as_bytes())), body.clone()).await.0, 500);
            sqlx::query("ALTER TABLE webhook_deliveries_away RENAME TO webhook_deliveries").execute(&state.pool).await.unwrap();
            assert_eq!(hooks(&state).get("not_written"), Some(&1));
            assert!(polls(&state).is_empty(), "a webhook's look is no poll");
            // A comment's delivery is counted by what came of it, never as one that waits.
            let named = json!({"action": "created", "comment": {"id": 9, "in_reply_to_id": 5}, "pull_request": {"number": 1}, "repository": {"full_name": "o/r"}}).to_string();
            let sent = Uuid::new_v4();
            assert_eq!(send_as(&state, "pull_request_review_comment", sent, Some(&signed::sign(KEY, named.as_bytes())), named).await.0, 202);
            assert_eq!(came_of(&state, sent).await.0, "replies_off");
            tokio::time::sleep(Duration::from_millis(100)).await;
            assert_eq!((hooks(&state).get("replies_off"), hooks(&state).get("waiting"), hooks(&state).values().sum::<u64>()), (Some(&1), None, 8));
        });
    }

    #[test]
    fn a_paused_round_is_counted_for_each_repository_as_a_look_is() {
        with_hooks(|state, _, _| async move {
            let other = Uuid::new_v4();
            db::insert_repository(&state.pool, other, "o/second").await.unwrap().unwrap();
            let on = model::RepositorySettings { auto_review: Some(true), ..Default::default() };
            db::update_settings(&state.pool, other, &on, None).await.unwrap();
            poller::poll_once(&state).await;
            let looked: u64 = state.counters.snapshot().polls.values().sum();
            assert_eq!(looked, 2);
            let mut paused = Arc::try_unwrap(state).ok().unwrap();
            paused.auto_gate = Some(Arc::new(|| Box::pin(async { Some("over the budget".to_string()) })));
            let paused = Arc::new(paused);
            poller::poll_once(&paused).await;
            let polls = paused.counters.snapshot().polls;
            assert_eq!((polls["paused"], polls.values().sum::<u64>()), (2, 4));
        });
    }
}
