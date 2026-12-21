//! The costs module: what the reviews cost (per review, per repository,
//! per calendar month in UTC; billed, split into the chat model and the
//! decision model; reviews on a login counted apart with the tool's own
//! figure, which is not a charge; reviews whose bill is not known counted
//! and said, never as 0) and one monthly budget that warns at a threshold
//! and when over, and can pause automatic review while over.
//!
//! Routes (under `/api`): `GET /costs?month=YYYY-MM`, `GET /costs/months`,
//! `GET|PUT /costs/budget`. The whole API is in docs/api.md. Table:
//! `cost_budget` (migrations 3000-3999). Page: `/costs`; it also puts a
//! small budget notice in the page header through the page's registry.
//!
//! It imports no other module. The reviews are the code reviewer's: the
//! shell hands over the plain function declared here (`FinishedSince`).
//! It offers the shell `auto_paused`: why automatic reviews may not be
//! queued now (`None`: they may), which the shell hands the code
//! reviewer's poller. It listens to the bus for finished reviews and
//! publishes `costs.budget` once per threshold crossing (warning, over)
//! and `costs.changed` when the budget's settings are saved.

mod api;
mod db;
pub mod model;

use crate::pipeline::record::ReviewRecord;
use crate::server::events::{Events, Received};
use crate::server::module::Module;
use crate::shared::types::Material;
use axum::routing::get;
use axum::Router;
use chrono::{DateTime, Utc};
use model::{Budget, Level, Month, Sums};
use serde_json::json;
use sqlx::migrate::Migrator;
use sqlx::PgPool;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What the shell needs to switch the module on.
pub static MODULE: Module = Module {
    id: "costs",
    material: Material::General,
    order: 3,
    name: "Costs",
    pages: &["/costs"],
    migrations: &MIGRATIONS,
    bridges: &[],
};

/// Its tables: `migrations/*.sql`, versions 3000-3999.
static MIGRATIONS: Migrator = sqlx::migrate!("src/modules/costs/migrations");

/// A future the handed function answers with.
pub type Answer<T> = Pin<Box<dyn Future<Output = anyhow::Result<T>> + Send>>;

/// The reviews finished at or after a time, oldest first, and whether
/// some were left out (too many to read at once).
pub type FinishedSince = Arc<dyn Fn(DateTime<Utc>) -> Answer<(Vec<ReviewRecord>, bool)> + Send + Sync>;

/// How long a "may automatic reviews be queued?" answer is reused.
const PAUSE_TTL: Duration = Duration::from_secs(10);
/// How often the month is checked without a review finishing (a new month,
/// a restart).
const CHECK_EVERY: Duration = Duration::from_secs(300);

/// The module's own state.
pub struct CostsState {
    pub pool: PgPool,
    pub events: Events,
    /// `None` when no module that runs reviews is on.
    pub reviews: Option<FinishedSince>,
    /// One check of the month at a time, so a crossing is published once.
    checking: tokio::sync::Mutex<()>,
    /// The last answer of `auto_paused`, and when.
    paused: Mutex<Option<(Instant, Option<String>)>>,
}

/// Starts the module and its watcher (a check of the month now, after
/// every finished review and every few minutes).
pub fn start(pool: PgPool, events: Events, reviews: Option<FinishedSince>) -> Arc<CostsState> {
    let state = Arc::new(CostsState { pool, events, reviews, checking: tokio::sync::Mutex::new(()), paused: Mutex::new(None) });
    tokio::spawn(watch(state.clone()));
    state
}

pub fn router(state: Arc<CostsState>) -> Router {
    Router::new()
        .route("/costs", get(api::month))
        .route("/costs/months", get(api::months))
        .route("/costs/budget", get(api::budget).put(api::update_budget))
        .with_state(state)
}

/// The current month as it stands: the budget, the highest level already
/// published, what it spent, and whether some reviews were left out.
pub(crate) struct Now {
    pub budget: Budget,
    pub alert: Option<(String, Level)>,
    pub spent: Sums,
    pub truncated: bool,
}

pub(crate) async fn this_month(state: &CostsState, now: DateTime<Utc>) -> anyhow::Result<Now> {
    let (budget, alert) = db::read(&state.pool).await?;
    let month = Month::of(now);
    let mut spent = Sums::default();
    let mut truncated = false;
    if let Some(finished_since) = &state.reviews {
        let (records, more) = finished_since(month.start()).await?;
        truncated = more;
        for r in records.iter().filter(|r| r.finished_at.is_some_and(|t| month.holds(t))) {
            spent.add(r);
        }
    }
    Ok(Now { budget, alert, spent, truncated })
}

/// Checks the month against the budget: publishes `costs.budget` when a
/// threshold was crossed upward since the last check (once per crossing,
/// kept in the table across restarts), and refreshes the pause answer.
pub(crate) async fn check(state: &CostsState) -> anyhow::Result<Now> {
    let _one = state.checking.lock().await;
    let now = Utc::now();
    let month = Month::of(now);
    let current = this_month(state, now).await?;
    let (level, percent) = model::level(&current.budget, current.spent.billed_usd);
    let stored = current.alert.as_ref().map(|(m, l)| (m.as_str(), *l));
    let (publish, store) = model::crossing(stored, month, level);
    if stored != Some((month.name().as_str(), store)) {
        db::set_alert(&state.pool, &month.name(), store).await?;
    }
    let reason = model::pause_reason(&current.budget, month, current.spent.billed_usd);
    *state.paused.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), reason.clone()));
    if let Some(level) = publish {
        state.events.publish(
            "costs.budget",
            json!({
                "month": month.name(),
                "state": level.name(),
                "percent_used": percent.map(|p| (p * 10.0).round() / 10.0),
                "warn_at_percent": current.budget.warn_at_percent,
                "auto_paused": reason.is_some(),
            }),
        );
    }
    Ok(current)
}

/// Why automatic reviews may not be queued now (`None`: they may). Handed
/// to the code reviewer's poller by the shell. When the budget cannot be
/// read, the answer is `None`: a broken budget never stops reviews.
pub async fn auto_paused(state: &CostsState) -> Option<String> {
    if let Some((at, reason)) = state.paused.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        if at.elapsed() < PAUSE_TTL {
            return reason.clone();
        }
    }
    match check(state).await {
        Ok(now) => model::pause_reason(&now.budget, Month::of(Utc::now()), now.spent.billed_usd),
        Err(e) => {
            eprintln!("costs: reading the budget failed, automatic review goes on: {e:#}");
            None
        }
    }
}

/// Forgets the last pause answer (the budget's settings changed).
pub(crate) fn forget_pause(state: &CostsState) {
    *state.paused.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// Checks the month at start, after each finished review and every few
/// minutes, until the bus closes.
async fn watch(state: Arc<CostsState>) {
    let mut heard = state.events.subscribe();
    let mut tick = tokio::time::interval(CHECK_EVERY);
    loop {
        tokio::select! {
            _ = tick.tick() => {}
            got = heard.next() => match got {
                Received::Event(e) if e.kind == "review.finished" || e.kind == "review.failed" => {}
                Received::Resync => {}
                Received::Event(_) => continue,
                Received::Closed => return,
            },
        }
        if let Err(e) = check(&state).await {
            eprintln!("costs: checking the month against the budget failed: {e:#}");
        }
    }
}
