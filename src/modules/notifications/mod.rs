//! The notifications module: tells a channel (Slack, LINE, email, a signed
//! webhook) when a review finds something serious, fails or needs a person,
//! since nobody watches the page (backlog B-20, decision 0046). Off until an
//! admin ticks what goes where.
//!
//! Routes (under `/api`): `GET|PUT /notifications`,
//! `POST /notifications/channels/{channel}/test`,
//! `GET /notifications/repositories`,
//! `PUT /notifications/repositories/{owner}/{name}`. The whole API is in
//! docs/api.md; how to connect a channel in docs/notifications.md. Tables:
//! `notify_*` (migrations 7000-7999). Page: `/notifications`; it offers the
//! repository's page a card (`notifications.repository`).
//!
//! It imports no other module. What happened is worked out from what the
//! others have stored, through the plain functions the shell hands over
//! (`Sources`); the event bus only says when to look (`look.rs`), so an
//! event lost, or a stop between a review's end and its notice, loses
//! nothing. Each channel has a task of its own that sends (`sender.rs`), so
//! nothing it waits for is waited for by a review, or by another channel.

mod api;
pub mod channels;
mod db;
mod look;
mod model;
mod sender;
mod words;

pub use channels::Channels;
pub use model::Pace;

use crate::platform::log;
use crate::server::access::{Log, Role, Route};
use crate::server::counters::Counters;
use crate::server::events::Events;
use crate::server::module::Module;
use crate::shared::types::{Material, Severity};
use axum::routing::{get, post, put};
use axum::Router;
use channels::Setup;
use chrono::{DateTime, Utc};
use sqlx::migrate::Migrator;
use sqlx::PgPool;
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use tokio::sync::{Mutex, Notify};
use uuid::Uuid;

/// What the shell needs to switch the module on.
pub static MODULE: Module = Module {
    id: "notifications",
    material: Material::General,
    order: 6,
    name: "Notifications",
    pages: &["/notifications"],
    routes: ROUTES,
    migrations: &MIGRATIONS,
    bridges: &[],
};

/// What each route needs, and its name in the audit log. Reading is a
/// viewer's: nothing here names an address.
const ROUTES: &[Route] = &[
    Route::get("/notifications", Role::Viewer),
    Route::put("/notifications", Role::Admin, Log::As("notifications.changed")),
    Route::post("/notifications/channels/{channel}/test", Role::Admin, Log::As("notifications.tested")),
    Route::get("/notifications/repositories", Role::Viewer),
    Route::put("/notifications/repositories/{owner}/{name}", Role::Admin, Log::As("notifications.repository_changed")),
];

/// Its tables: `migrations/*.sql`, versions 7000-7999.
static MIGRATIONS: Migrator = sqlx::migrate!("src/modules/notifications/migrations");

/// A future the handed functions answer with.
pub type Answer<T> = Pin<Box<dyn Future<Output = anyhow::Result<T>> + Send>>;
type Ask<T> = Arc<dyn Fn() -> Answer<T> + Send + Sync>;
type AskSince<T> = Arc<dyn Fn(DateTime<Utc>) -> Answer<T> + Send + Sync>;

/// A review of a pull request that ended.
#[derive(Debug, Clone, PartialEq)]
pub struct Ended {
    pub id: Uuid,
    pub repository: String,
    pub number: i32,
    pub head: Option<String>,
    /// It is of the files a cut review left out, at the same commit.
    pub rest: bool,
    pub failed: bool,
    pub incomplete: bool,
    /// Incomplete only for its ceiling.
    pub only_cut: bool,
    /// Incomplete for the subscription's limit (decision 0039), and when
    /// that resets, if it was reported.
    pub limited: bool,
    pub limit_until: Option<DateTime<Utc>>,
    /// New findings by severity, without those the second look rejected or
    /// the team dismissed.
    pub counts: [u32; 5],
    /// Their titles, the worst first: a model's words.
    pub titles: Vec<(Severity, String)>,
    /// Its commit's merge check (`failure`, ...), when there is one.
    pub check: Option<String>,
    pub pull_url: Option<String>,
    pub finished_at: DateTime<Utc>,
}

/// Something about a reply that a person has to do.
#[derive(Debug, Clone, PartialEq)]
pub struct Waiting {
    pub reply: Uuid,
    /// A withdrawn finding to confirm; else a draft to send.
    pub withdrawal: bool,
    pub review: Uuid,
    pub repository: String,
    pub number: i32,
    pub at: DateTime<Utc>,
}

/// The month against the budget, as last published.
#[derive(Debug, Clone, PartialEq)]
pub struct BudgetNow {
    pub month: String,
    /// `ok`, `warning` or `over`.
    pub level: &'static str,
    pub warn_at_percent: i32,
    pub pauses: bool,
}

/// What the other modules know, handed over by the shell; each is `None`
/// when its module is off.
#[derive(Clone, Default)]
pub struct Sources {
    /// Reviews that ended at or after a time.
    pub ended: Option<AskSince<Vec<Ended>>>,
    pub waiting: Option<AskSince<Vec<Waiting>>>,
    /// Until when automatic reviews wait for the subscription's limit;
    /// `None`: they do not. An error: it cannot be said now.
    pub held: Option<Ask<Option<DateTime<Utc>>>>,
    /// `None`: no budget is set, or nothing was checked yet.
    pub budget: Option<Ask<Option<BudgetNow>>>,
    /// The connected repositories' full names.
    pub connected: Option<Ask<Vec<String>>>,
}

/// What the shell starts the module with.
pub struct Given {
    pub channels: Channels,
    pub pace: Pace,
    pub sources: Sources,
    /// The server's public address (`REVIEWER_PUBLIC_URL`), for links.
    pub origin: Option<String>,
    pub counters: Counters,
    /// The secret scanner's, for finding titles.
    pub redact: fn(&mut [String]) -> usize,
}

/// The module's own state.
pub struct NotificationsState {
    pub pool: PgPool,
    pub events: Events,
    given: Given,
    /// One look, or one change of what is told, at a time.
    looking: Mutex<()>,
    /// By channel: wakes its sender, and one test at a time.
    wake: HashMap<&'static str, Notify>,
    testing: HashMap<&'static str, Arc<Mutex<()>>>,
}

pub fn state(pool: PgPool, events: Events, given: Given) -> Arc<NotificationsState> {
    let names: Vec<&'static str> = given.channels.0.iter().map(|c| c.name()).collect();
    Arc::new(NotificationsState {
        pool,
        events,
        looking: Mutex::new(()),
        wake: names.iter().map(|n| (*n, Notify::new())).collect(),
        testing: names.iter().map(|n| (*n, Arc::default())).collect(),
        given,
    })
}

/// The state with its tasks: one that looks, and one for each channel that
/// is set up (call it inside the runtime).
pub async fn start(pool: PgPool, events: Events, given: Given) -> anyhow::Result<Arc<NotificationsState>> {
    let state = state(pool, events, given);
    for c in &state.given.channels.0 {
        let setup = c.setup();
        if let Setup::Wrong(variable, why) = setup {
            log::warn("notify.wrong_setting", "a notification channel is off: its setting cannot be used").word("channel", c.name()).word("variable", variable).word("why", why).write();
        }
        db::set_up(&state.pool, c.name(), setup == Setup::Ready).await?;
    }
    tokio::spawn(look::run(state.clone()));
    for c in state.given.channels.ready() {
        log::info("notify.channel", "a notification channel is set up").word("channel", c.name()).write();
        tokio::spawn(sender::run(state.clone(), c.clone()));
    }
    Ok(state)
}

pub fn router(state: Arc<NotificationsState>) -> Router {
    Router::new()
        .route("/notifications", get(api::all).put(api::change))
        .route("/notifications/channels/{channel}/test", post(api::test))
        .route("/notifications/repositories", get(api::repositories))
        .route("/notifications/repositories/{owner}/{name}", put(api::change_repository))
        .with_state(state)
}

#[cfg(test)]
mod tests;
