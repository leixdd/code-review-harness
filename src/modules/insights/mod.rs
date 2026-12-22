//! The insights module: how the reviewer is doing on real reviews, so the
//! owner knows what to improve. It adds up each finished review's record
//! (cost, time per stage, requests without an answer, the second look's
//! verdicts, the instructions, model and provider used, ...) over a period
//! and per repository, stack, severity, tool, model and instructions; keeps
//! a person's mark on a finding (useful or wrong); and answers the
//! server's health.
//!
//! It also says what happened to each finding of a pull request review
//! afterwards (addressed, still there, left as is, unknown; `outcomes.rs`,
//! worked out on demand from the records, decision 0033), and reads the
//! `+1`/`-1` reactions on the posted line comments as marks of their own
//! (source `github`, apart from the page's), with the pull requests'
//! states, in bounded jobs (`jobs.rs`).
//!
//! Routes (under `/api`): `GET /insights?days=` (the dashboard),
//! `GET /insights/reviews?days=` and `GET /insights/reviews/{id}` (the
//! records, with their marks, reactions and outcomes),
//! `GET /insights/reviews/{id}/feedback`, `GET /insights/reviews/{id}/outcomes`,
//! `PUT|DELETE /insights/reviews/{id}/findings/{finding}/feedback`,
//! `GET /insights/findings?days=` (each finding's chance, verdict, mark,
//! reactions and outcome), `GET /metrics` and `GET /metrics/prometheus`
//! (the same figures in two formats, `metrics.rs`). The whole API is in
//! docs/api.md. Tables: `finding_feedback`, `pull_states`,
//! `finding_reactions`, `github_reads` (migrations 2000-2999). Page:
//! `/insights`; it also offers the code reviewer's finding cards their mark
//! buttons and outcome badges, through the page's registry
//! (`insights.feedback`).
//!
//! It imports no other module. The reviews are the code reviewer's: the
//! shell hands over the plain functions declared here (`Reviews`), built
//! on the code reviewer's `finished_since`, `finished_one`,
//! `finished_of_pulls` and `queue_now`, when both are on, and the git host
//! to read (`GitHubReads`). With the code reviewer off it still answers,
//! with no reviews (`reviews_available: false`). A mark is published to
//! the event bus as `insights.feedback`, changed reactions as
//! `insights.reactions` and a pull request's changed state as
//! `insights.outcomes` (ids, counts and the state only).

mod api;
mod db;
pub mod jobs;
mod metrics;
pub mod model;
pub mod outcomes;

pub use jobs::GitHubReads;
pub use outcomes::{Dismissal, Dismissed};

use crate::pipeline::record::ReviewRecord;
use crate::server::access::{Log, Role, Route};
use crate::server::counters::Counters;
use crate::server::events::Events;
use crate::server::module::Module;
use crate::shared::types::Material;
use axum::routing::{get, put};
use axum::Router;
use chrono::{DateTime, Utc};
use sqlx::migrate::Migrator;
use sqlx::PgPool;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use uuid::Uuid;

/// What the shell needs to switch the module on.
pub static MODULE: Module = Module {
    id: "insights",
    material: Material::General,
    order: 2,
    name: "Insights",
    pages: &["/insights"],
    routes: ROUTES,
    migrations: &MIGRATIONS,
    bridges: &[],
};

/// What each route needs, and its name in the audit log.
const ROUTES: &[Route] = &[
    Route::get("/insights", Role::Viewer),
    Route::get("/insights/reviews", Role::Viewer),
    Route::get("/insights/reviews/{id}", Role::Viewer),
    Route::get("/insights/reviews/{id}/feedback", Role::Viewer),
    Route::get("/insights/reviews/{id}/outcomes", Role::Viewer),
    Route::get("/insights/findings", Role::Viewer),
    Route::put("/insights/reviews/{id}/findings/{finding}/feedback", Role::Reviewer, Log::As("finding.marked")),
    Route::delete("/insights/reviews/{id}/findings/{finding}/feedback", Role::Reviewer, Log::As("finding.mark_removed")),
    Route::get("/metrics", Role::Viewer),
    Route::get("/metrics/prometheus", Role::Viewer),
];

/// Its tables: `migrations/*.sql`, versions 2000-2999.
static MIGRATIONS: Migrator = sqlx::migrate!("src/modules/insights/migrations");

/// A future the handed functions answer with.
pub type Answer<T> = Pin<Box<dyn Future<Output = anyhow::Result<T>> + Send>>;

/// The queue as it is now.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct QueueNow {
    pub queued: i64,
    pub running: i64,
    /// Reviews that may run at once.
    pub limit: i32,
    /// Seconds the oldest queued review has waited; `null` with none queued.
    pub oldest_wait_secs: Option<f64>,
}

/// The reviews finished at or after a time, oldest first, and whether
/// some were left out.
pub type FinishedSince = Arc<dyn Fn(DateTime<Utc>) -> Answer<(Vec<ReviewRecord>, bool)> + Send + Sync>;

/// The finished reviews of these pull requests (`owner/name`, number),
/// oldest first, and whether some were left out.
pub type OfPulls = Arc<dyn Fn(Vec<(String, u64)>) -> Answer<(Vec<ReviewRecord>, bool)> + Send + Sync>;

/// What the module wants from the module that runs reviews, handed over
/// by the shell when that module is on.
#[derive(Clone)]
pub struct Reviews {
    /// The reviews finished at or after a time, oldest first, and whether
    /// some were left out (too many to read at once).
    pub finished_since: FinishedSince,
    /// One finished review's record.
    pub finished_one: Arc<dyn Fn(Uuid) -> Answer<Option<ReviewRecord>> + Send + Sync>,
    /// The finished reviews of these pull requests (`owner/name`, number),
    /// oldest first, in one read, and whether some were left out.
    pub of_pulls: OfPulls,
    pub queue_now: Arc<dyn Fn() -> Answer<QueueNow> + Send + Sync>,
}

/// The subscription's limits as last reported, and whether automatic
/// reviews wait now.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Subscription {
    /// The share used, 0 to 1, by window; not one that has reset since.
    pub windows: Vec<(&'static str, f64)>,
    /// They wait for the subscription's limit.
    pub held: bool,
    /// None are queued: the monthly budget is used up.
    pub paused: bool,
}

/// Asks which findings of these reviews people turned down.
pub type AskDismissed = Arc<dyn Fn(Vec<Uuid>) -> Answer<Vec<Dismissal>> + Send + Sync>;
pub type AskSubscription = Arc<dyn Fn() -> Answer<Subscription> + Send + Sync>;

/// What else other modules and the server know, handed over by the shell;
/// each is left out when its module is off.
#[derive(Clone, Default)]
pub struct Handed {
    pub dismissed: Option<AskDismissed>,
    /// What the server counted since it started.
    pub counters: Option<Counters>,
    pub subscription: Option<AskSubscription>,
}

/// The module's own state.
pub struct InsightsState {
    pub pool: PgPool,
    pub events: Events,
    /// `None` when no module that runs reviews is on.
    pub reviews: Option<Reviews>,
    /// What to read from the git host, and how often; `None`: nothing.
    pub reads: Option<GitHubReads>,
    pub handed: Handed,
    /// When the module started, and what was last read for the metrics.
    pub started: DateTime<Utc>,
    pub readings: metrics::Readings,
}

/// The module's state; starts the reading jobs when there are reviews and
/// a git host (call it inside the runtime).
pub fn start(pool: PgPool, events: Events, reviews: Option<Reviews>, reads: Option<GitHubReads>, handed: Handed) -> Arc<InsightsState> {
    let state = Arc::new(InsightsState { pool, events, reviews, reads, handed, started: Utc::now(), readings: Default::default() });
    jobs::spawn(state.clone());
    state
}

pub fn router(state: Arc<InsightsState>) -> Router {
    Router::new()
        .route("/insights", get(api::dashboard))
        .route("/insights/reviews", get(api::records))
        .route("/insights/reviews/{id}", get(api::record))
        .route("/insights/reviews/{id}/feedback", get(api::feedback))
        .route("/insights/reviews/{id}/outcomes", get(api::review_outcomes))
        .route("/insights/findings", get(api::findings))
        .route("/insights/reviews/{id}/findings/{finding}/feedback", put(api::mark).delete(api::unmark))
        .route("/metrics", get(api::metrics))
        .route("/metrics/prometheus", get(api::prometheus))
        .with_state(state)
}
