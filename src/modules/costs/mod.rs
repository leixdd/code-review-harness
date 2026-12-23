//! The costs module: what the reviews cost (per review, per repository,
//! per calendar month in UTC; billed, split into the chat model and the
//! decision model; reviews on a login counted apart with the tool's own
//! figure, which is not a charge; reviews whose bill is not known counted
//! and said, never as 0), what answering replies to their comments cost, and one monthly budget that warns at a threshold
//! and when over, and can pause automatic review while over.
//!
//! Routes (under `/api`): `GET /costs?month=YYYY-MM`, `GET /costs/months`,
//! `GET|PUT /costs/budget`. The whole API is in docs/api.md. Table:
//! `cost_budget` (migrations 3000-3999). Page: `/costs`; it also puts a
//! small budget notice in the page header through the page's registry.
//!
//! It imports no other module. The reviews are the code reviewer's: the
//! shell hands over the plain function declared here (`FinishedBetween`,
//! built on the code reviewer's `finished_between`); a month is read page
//! by page, so the budget is checked against the whole month.
//! It offers the shell `auto_paused`: why automatic reviews may not be
//! queued now (`None`: they may), which the shell hands the code
//! reviewer's poller. It listens to the bus for finished reviews and
//! publishes `costs.budget` once per threshold crossing (warning, over)
//! and `costs.changed` when the budget's settings are saved.

mod api;
mod db;
pub mod model;

use crate::pipeline::record::ReviewRecord;
use crate::platform::log;
use crate::server::access::{Log, Role, Route};
use crate::server::events::{Events, Received};
use crate::server::module::Module;
use crate::shared::types::Material;
use axum::routing::get;
use axum::Router;
use chrono::{DateTime, Utc};
use model::{Budget, Level, Month, Spend, Sums};
use serde_json::json;
use sqlx::migrate::Migrator;
use sqlx::PgPool;
use std::future::Future;
use std::collections::HashSet;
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
    routes: ROUTES,
    migrations: &MIGRATIONS,
    bridges: &[],
};

/// What each route needs, and its name in the audit log.
const ROUTES: &[Route] = &[
    Route::get("/costs", Role::Viewer),
    Route::get("/costs/months", Role::Viewer),
    Route::get("/costs/budget", Role::Viewer),
    Route::put("/costs/budget", Role::Admin, Log::As("budget.changed")),
];

/// Its tables: `migrations/*.sql`, versions 3000-3999.
static MIGRATIONS: Migrator = sqlx::migrate!("src/modules/costs/migrations");

/// A future the handed function answers with.
pub type Answer<T> = Pin<Box<dyn Future<Output = anyhow::Result<T>> + Send>>;

/// The reviews finished at or after a time and, when given, at or before
/// another, oldest first; at most a page of the newest of them, and whether
/// more were left out (ask again with the second time at the oldest one).
pub type FinishedBetween = Arc<dyn Fn(DateTime<Utc>, Option<DateTime<Utc>>) -> Answer<(Vec<ReviewRecord>, bool)> + Send + Sync>;

/// The replies answered from a time until another, with what each was billed.
pub type RepliesBetween = Arc<dyn Fn(DateTime<Utc>, DateTime<Utc>) -> Answer<Vec<model::Reply>> + Send + Sync>;

/// How long a "may automatic reviews be queued?" answer is reused.
const PAUSE_TTL: Duration = Duration::from_secs(10);
/// How often the month is checked without a review finishing (a new month,
/// a restart).
const CHECK_EVERY: Duration = Duration::from_secs(300);
/// The most pages read for one month (a page is the code reviewer's
/// `MAX_RECORDS`, 10,000): beyond, the month is said to be not read whole.
const MAX_PAGES: usize = 50;

/// The module's own state.
pub struct CostsState {
    pub pool: PgPool,
    pub events: Events,
    /// `None` when no module that runs reviews is on.
    pub reviews: Option<FinishedBetween>,
    /// The same.
    pub replies: Option<RepliesBetween>,
    /// One check of the month, or one save of the budget with its check, at
    /// a time: a crossing is published once, and a check never stores an
    /// answer from settings that a save has replaced.
    checking: tokio::sync::Mutex<()>,
    /// The last answer of `auto_paused`, and when.
    paused: Mutex<Option<(Instant, Option<String>)>>,
}

/// Starts the module and its watcher (a check of the month now, after
/// every finished review and every few minutes).
pub fn start(pool: PgPool, events: Events, reviews: Option<FinishedBetween>, replies: Option<RepliesBetween>) -> Arc<CostsState> {
    let state = Arc::new(CostsState { pool, events, reviews, replies, checking: tokio::sync::Mutex::new(()), paused: Mutex::new(None) });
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

/// The budget's last crossing, for whoever tells people of it.
#[derive(Debug, Clone, PartialEq)]
pub struct Alert {
    pub month: String,
    /// `warning` or `over`.
    pub level: &'static str,
    pub warn_at_percent: i32,
    /// Over it, automatic reviews are paused.
    pub pauses: bool,
}

/// The highest level published (`costs.budget`) and its month; `None` with
/// no budget, or while nothing was crossed.
pub async fn alert(pool: &PgPool) -> sqlx::Result<Option<Alert>> {
    let (budget, published) = db::read(pool).await?;
    let published = published.filter(|_| budget.monthly_usd.is_some());
    Ok(published.map(|(month, level)| Alert { month, level: level.name(), warn_at_percent: budget.warn_at_percent, pauses: budget.on_exceed == model::OnExceed::PauseAuto }))
}

/// Every review that finished in a month, oldest first, read page by page,
/// and whether the month was read whole. `None` with no module that runs
/// reviews.
pub(crate) async fn read_month(state: &CostsState, month: Month) -> anyhow::Result<Option<(Vec<ReviewRecord>, bool)>> {
    let Some(finished_between) = &state.reviews else { return Ok(None) };
    let (start, end) = (month.start(), month.next().start());
    // Inclusive upper bound: the last microsecond of the month.
    let mut until = end - chrono::Duration::microseconds(1);
    let mut seen = HashSet::new();
    let mut all = Vec::new();
    let mut whole = true;
    for _ in 0..MAX_PAGES {
        let (page, more) = finished_between(start, Some(until)).await?;
        for r in &page {
            if r.finished_at.is_some_and(|t| t >= start && t < end) && seen.insert(r.id) {
                all.push(r.clone());
            }
        }
        if !more {
            all.sort_by_key(|r| (r.finished_at, r.id));
            return Ok(Some((all, whole)));
        }
        // The next page ends at the oldest moment of this one (its rows come
        // again and are skipped by id). A page that is all of one moment
        // makes no progress: some rows of that moment may be unseen, so the
        // month is not read whole; the read goes on before that moment.
        match page.first().and_then(|r| r.finished_at) {
            Some(oldest) if oldest < until => until = oldest,
            Some(oldest) => {
                whole = false;
                until = oldest - chrono::Duration::microseconds(1);
            }
            None => break,
        }
        if until < start {
            break;
        }
    }
    all.sort_by_key(|r| (r.finished_at, r.id));
    Ok(Some((all, false)))
}

/// The replies a model was asked about in these months, `first` to `last`.
pub(crate) async fn read_replies(state: &CostsState, first: Month, last: Month) -> anyhow::Result<Vec<model::Reply>> {
    match &state.replies {
        Some(between) => between(first.start(), last.next().start()).await,
        None => Ok(Vec::new()),
    }
}

async fn read_both(state: &CostsState, month: Month) -> anyhow::Result<Option<(Vec<ReviewRecord>, bool, Vec<model::Reply>)>> {
    let Some((records, whole)) = read_month(state, month).await? else { return Ok(None) };
    Ok(Some((records, whole, read_replies(state, month, month).await?)))
}

/// The current month as it stands: the budget, the highest level already
/// published, and what it spent as read.
pub(crate) struct Now {
    pub budget: Budget,
    pub alert: Option<(String, Level)>,
    pub spend: Spend,
    /// After a check: why automatic review is paused, if it is.
    pub paused: Option<String>,
}

/// The spend of a month: its sums and whether it was read whole, or why it
/// could not be read (said, never taken as $0).
pub(crate) async fn spend(state: &CostsState, month: Month) -> Spend {
    match read_both(state, month).await {
        Ok(Some((records, complete, replies))) => {
            let mut sums = Sums::default();
            records.iter().for_each(|r| sums.add(r));
            replies.iter().for_each(|r| sums.add_reply(r));
            Spend::Read { sums, complete }
        }
        Ok(None) => Spend::Read { sums: Sums::default(), complete: true },
        Err(e) => {
            log::error("costs.read_failed", "this month's reviews could not be read").reason(e).write();
            Spend::Failed("This month's spend could not be read, so the budget could not be checked: automatic review is not held back for it. See the server's log.".into())
        }
    }
}

async fn this_month(state: &CostsState, now: DateTime<Utc>) -> sqlx::Result<Now> {
    let (budget, alert) = db::read(&state.pool).await?;
    Ok(Now { budget, alert, spend: spend(state, Month::of(now)).await, paused: None })
}

/// Checks the month against the budget; the caller holds `checking`.
/// Publishes `costs.budget` when a threshold was crossed upward since the
/// last check (once per crossing, kept in the table across restarts) and
/// refreshes the pause answer. A spend not read whole is a lower bound: a
/// crossing it shows is real. A spend not read at all changes nothing
/// stored, and the pause answer is "may queue".
async fn check_held(state: &CostsState) -> anyhow::Result<Now> {
    let now = Utc::now();
    let month = Month::of(now);
    let mut current = this_month(state, now).await?;
    let mut reason = None;
    if let Spend::Read { sums, .. } = &current.spend {
        let (level, percent) = model::level(&current.budget, sums.billed_usd);
        let stored = current.alert.as_ref().map(|(m, l)| (m.as_str(), *l));
        let (publish, store) = model::crossing(stored, month, level);
        if stored != Some((month.name().as_str(), store)) {
            db::set_alert(&state.pool, &month.name(), store).await?;
        }
        reason = model::pause_reason(&current.budget, month, sums.billed_usd);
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
    }
    *state.paused.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), reason.clone()));
    current.paused = reason;
    Ok(current)
}

/// One check of the month (see `check_held`).
pub(crate) async fn check(state: &CostsState) -> anyhow::Result<Now> {
    let _one = state.checking.lock().await;
    check_held(state).await
}

/// Saves an update of the budget and checks the month with it, holding
/// `checking` throughout, so no check that read the old settings stores
/// its answer after this one. The saved budget is answered whatever the
/// check does.
pub(crate) async fn save_and_check(state: &CostsState, update: &model::BudgetUpdate) -> sqlx::Result<(Budget, anyhow::Result<Now>)> {
    let _one = state.checking.lock().await;
    let saved = db::update(&state.pool, update).await?;
    *state.paused.lock().unwrap_or_else(|e| e.into_inner()) = None;
    state.events.publish("costs.changed", json!({"month": Month::of(Utc::now()).name()}));
    Ok((saved, check_held(state).await))
}

/// Why automatic reviews may not be queued now (`None`: they may). Handed
/// to the code reviewer's poller by the shell. When the budget or the
/// month's spend cannot be read, the answer is `None` (a broken budget
/// never stops reviews); it is logged, and the Costs page and the header
/// say the budget could not be checked.
pub async fn auto_paused(state: &CostsState) -> Option<String> {
    if let Some((at, reason)) = state.paused.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        if at.elapsed() < PAUSE_TTL {
            return reason.clone();
        }
    }
    match check(state).await {
        Ok(now) => {
            if let Spend::Failed(_) = now.spend {
                log::warn("costs.not_checked", "the budget could not be checked, automatic review goes on").write();
            }
            now.paused
        }
        Err(e) => {
            log::error("costs.read_failed", "the budget could not be read, automatic review goes on").reason(e).write();
            None
        }
    }
}

/// Checks the month at start, after each finished review or answered reply
/// and every few
/// minutes, until the bus closes.
async fn watch(state: Arc<CostsState>) {
    let mut heard = state.events.subscribe();
    let mut tick = tokio::time::interval(CHECK_EVERY);
    loop {
        tokio::select! {
            _ = tick.tick() => {}
            got = heard.next() => match got {
                Received::Event(e) if matches!(e.kind.as_str(), "review.finished" | "review.failed" | "reply.changed") => {}
                Received::Resync => {}
                Received::Event(_) => continue,
                Received::Closed => return,
            },
        }
        if let Err(e) = check(&state).await {
            log::error("costs.not_checked", "the month could not be checked against the budget").reason(e).write();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::record::{record, Row};

    fn rec(n: u128, at: DateTime<Utc>) -> ReviewRecord {
        record(Row { id: uuid::Uuid::from_u128(n), status: "failed".into(), created_at: at, started_at: None, finished_at: Some(at), source: "pasted".into(), repository: None, pull_number: None, trigger: "auto".into(), cost_usd: None, follows: None, head_sha: None, posted_at: None, posted_url: None }, None, None, None)
    }

    /// A stand-in for the code reviewer's `finished_between` that answers
    /// pages of at most `page` records, the newest kept.
    fn state(all: Vec<ReviewRecord>, page: usize) -> CostsState {
        let all = Arc::new(all);
        let f: FinishedBetween = Arc::new(move |since, until| {
            let all = all.clone();
            Box::pin(async move {
                let mut hit: Vec<ReviewRecord> = all.iter().filter(|r| r.finished_at.unwrap() >= since && until.is_none_or(|u| r.finished_at.unwrap() <= u)).cloned().collect();
                hit.sort_by_key(|r| (std::cmp::Reverse(r.finished_at), r.id));
                let more = hit.len() > page;
                hit.truncate(page);
                hit.reverse();
                Ok((hit, more))
            })
        });
        let pool = sqlx::postgres::PgPoolOptions::new().connect_lazy("postgres://nobody@127.0.0.1:1/none").unwrap();
        CostsState { pool, events: Events::new(), reviews: Some(f), replies: None, checking: tokio::sync::Mutex::new(()), paused: Mutex::new(None) }
    }

    #[tokio::test]
    async fn a_month_is_read_whole_page_by_page_or_said_not_to_be() {
        let dec = Month { year: 2026, month: 12 };
        let t = |d: u32, h: u32| chrono::TimeZone::with_ymd_and_hms(&Utc, 2026, 12, d, h, 0, 0).unwrap();
        // Seven in the month (two at the same moment), one before, one after.
        let mut all: Vec<ReviewRecord> = (1..=5).map(|n| rec(n, t(n as u32 + 1, 0))).collect();
        all.push(rec(6, t(3, 0)));
        all.push(rec(7, t(31, 23)));
        all.push(rec(8, chrono::TimeZone::with_ymd_and_hms(&Utc, 2026, 11, 30, 23, 0, 0).unwrap()));
        all.push(rec(9, chrono::TimeZone::with_ymd_and_hms(&Utc, 2027, 1, 1, 0, 0, 0).unwrap()));
        let ids = |got: &[ReviewRecord]| {
            let mut v: Vec<u128> = got.iter().map(|r| r.id.as_u128()).collect();
            v.sort();
            v
        };
        let (got, complete) = read_month(&state(all.clone(), 3), dec).await.unwrap().unwrap();
        assert_eq!((ids(&got), complete), (vec![1, 2, 3, 4, 5, 6, 7], true));
        // A page of one moment (the two at the 3rd fill a page of 2): the read
        // goes on past it, but the month is said not to be read whole.
        let (got, complete) = read_month(&state(all.clone(), 2), dec).await.unwrap().unwrap();
        assert_eq!((ids(&got), complete), (vec![1, 2, 3, 4, 5, 6, 7], false));
        // More reviews at one moment than a page holds: some unseen, and said.
        let mut same: Vec<ReviewRecord> = (1..=3).map(|n| rec(n, t(10, 0))).collect();
        same.push(rec(4, t(9, 0)));
        let (got, complete) = read_month(&state(same, 2), dec).await.unwrap().unwrap();
        assert_eq!((ids(&got), complete), (vec![1, 2, 4], false));
        // The spend of a month not read whole is a lower bound, said so.
        assert!(matches!(spend(&state(all, 100), dec).await, Spend::Read { complete: true, .. }));
    }
}
