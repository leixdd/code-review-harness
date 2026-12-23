//! The code reviewer module: ask for a review of a change, watch it run,
//! read its findings.
//!
//! Routes (under `/api`): `GET /repos` (the checkouts a review may name),
//! `POST /estimates` (what a review would cost and which guidelines it
//! would use, without calling a model), `POST /reviews`, `GET /reviews`,
//! `GET /reviews/{id}`, `GET /reviews/{id}/report` (Markdown),
//! `GET /reviews/{id}/post-preview`, `POST /reviews/{id}/post`,
//! `POST /reviews/{id}/check` and `/check/pass` (the merge check: `check.rs`),
//! `GET /reviews/{id}/replies`, `PUT /replies/{id}`, `POST /replies/{id}/send`
//! and `/drop`, `POST /reviews/{id}/findings/{finding}/withdrawal/confirm`
//! (replies to the posted comments: `replies.rs`, `withdrawals.rs`),
//! `GET|PUT /settings` (reviews running at once, the sources of known
//! vulnerabilities, the models per job: `job_models.rs`, the subscription's
//! limits and what holds automatic reviews: `limits.rs`); GitHub:
//! `GET /github`, `POST|GET /repositories`, `GET|PUT|DELETE
//! /repositories/{id}`, `GET /repositories/{id}/pulls`,
//! `GET|POST /repositories/{id}/pulls/{number}/reviews` (a pull request's
//! reviews; a review, or a follow-up of the commits since the last); the decision model's
//! calibration (`calibration.rs`): `GET /calibration`,
//! `POST /calibration/runs`, `POST /calibration/runs/import`,
//! `PUT|DELETE /calibration/lines`,
//! `PUT /calibration/runs/{id}/points/{key}`; GitHub's webhooks
//! (`webhooks.rs`): `POST /webhooks/github`, `GET /webhooks`. The whole API is in
//! docs/api.md. Tables: `reviews`, `repositories`, `settings`,
//! `decision_profiles`, `calibration_runs`, `merge_checks`,
//! `subscription_limits`, `webhook_deliveries`, `posted_comments`, `replies`,
//! `withdrawals`, `symbols` (each source file's
//! names and definitions by content id, for the context beyond the diff)
//! (migrations 1000-1999).
//! Pages: `/reviews`, `/repositories`, `/settings`, `/calibration`. It
//! offers other modules, through the shell, each finished review as a
//! `pipeline::record::ReviewRecord` and the queue now (`records.rs`:
//! `finished_since`, `finished_between`, `finished_one`, `finished_of_pulls`, `queue_now`)
//! and what there is to notify of (`told.rs`), and uses none. It takes
//! from the shell one plain function, `AutoGate` ("may automatic reviews
//! be queued now?", the costs module's budget); without it, yes.
//!
//! The logic is the pipeline's; this module queues reviews in Postgres,
//! runs them on its workers, looks for new pull requests (the poller) and
//! answers the API. The page stays thin: anything it does, the API does.
//! What its jobs do is published to the event bus the shell hands it
//! (`notify`; the kinds are in docs/api.md, "Events").

mod api;
mod calibration;
mod check;
mod db;
mod job_models;
mod limits;
pub mod model;
mod notify;
mod observed;
mod poller;
mod records;
mod replies;
mod signed;
mod symbols;
mod told;
mod webhooks;
mod withdrawals;
mod worker;

pub use signed::Secrets as WebhookSecrets;
pub use webhooks::{Setup as WebhookSetup, Webhooks};

pub use replies::charged_between as replies_charged;
pub use told::{EndedReview, ended_since, held_until, waiting_since};
pub use records::{finding_of, finished_between, finished_of_pulls, finished_one, finished_since, learnings_applied, queue_now, MAX_RECORDS};

use crate::pipeline::Config;
use crate::platform::log;
use crate::server::access::{Automatic, Log, Role, Route};
use crate::server::counters::Counters;
use crate::server::events::Events;
use crate::server::module::Module;
use crate::shared::github::TokenSource;
use crate::shared::types::Material;
use anyhow::{Context, Result};
use axum::extract::DefaultBodyLimit;
use axum::routing::{get, post, put};
use std::collections::HashSet;
use std::sync::Mutex;
use std::time::Duration;
use axum::Router;
use sqlx::migrate::Migrator;
use sqlx::PgPool;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::Notify;

/// What the shell needs to switch the module on.
pub static MODULE: Module = Module {
    id: "code_reviewer",
    material: Material::Code,
    order: 1,
    name: "Code reviewer",
    pages: &["/reviews", "/reviews/{*rest}", "/repositories", "/repositories/{*rest}", "/settings", "/calibration"],
    routes: ROUTES,
    migrations: &MIGRATIONS,
    bridges: &[],
};

/// What each route needs, and its name in the audit log.
const ROUTES: &[Route] = &[
    Route::get("/repos", Role::Viewer),
    Route::post("/estimates", Role::Reviewer, Log::No("nothing is stored or sent")),
    Route::get("/reviews", Role::Viewer),
    Route::post("/reviews", Role::Reviewer, Log::As("review.started")),
    Route::get("/reviews/{id}", Role::Viewer),
    Route::get("/reviews/{id}/report", Role::Viewer),
    Route::get("/reviews/{id}/post-preview", Role::Viewer),
    Route::post("/reviews/{id}/post", Role::Reviewer, Log::As("review.posted")),
    Route::post("/reviews/{id}/rest", Role::Reviewer, Log::As("review.started")),
    Route::post("/reviews/{id}/check", Role::Reviewer, Log::As("check.sent_again")),
    // It opens a merge the check holds back.
    Route::post("/reviews/{id}/check/pass", Role::Admin, Log::As("check.passed")),
    Route::get("/reviews/{id}/replies", Role::Viewer),
    // It too opens a merge the check holds back.
    Route::post("/reviews/{id}/findings/{finding}/withdrawal/confirm", Role::Admin, Log::As("withdrawal.confirmed")),
    Route::put("/replies/{id}", Role::Reviewer, Log::As("reply.edited")),
    Route::post("/replies/{id}/send", Role::Reviewer, Log::As("reply.sent")),
    Route::post("/replies/{id}/drop", Role::Reviewer, Log::As("reply.dropped")),
    Route::get("/settings", Role::Viewer),
    Route::put("/settings", Role::Admin, Log::As("settings.changed")),
    Route::get("/github", Role::Viewer),
    Route::get("/repositories", Role::Viewer),
    Route::post("/repositories", Role::Admin, Log::As("repository.connected")),
    Route::get("/repositories/{id}", Role::Viewer),
    Route::put("/repositories/{id}", Role::Admin, Log::As("repository.changed")),
    Route::delete("/repositories/{id}", Role::Admin, Log::As("repository.removed")),
    Route::get("/repositories/{id}/pulls", Role::Viewer),
    Route::get("/repositories/{id}/pulls/{number}/reviews", Role::Viewer),
    Route::post("/repositories/{id}/pulls/{number}/reviews", Role::Reviewer, Log::As("review.started")),
    // GitHub's, by its signature: the only write open without sign-in.
    Route::signed("/webhooks/github", "each delivery is listed by GET /webhooks, and GitHub sends many"),
    Route::get("/webhooks", Role::Viewer),
    Route::get("/calibration", Role::Viewer),
    Route::post("/calibration/runs", Role::Admin, Log::As("calibration.run_started")),
    Route::post("/calibration/runs/import", Role::Admin, Log::As("calibration.run_imported")),
    Route::put("/calibration/lines", Role::Admin, Log::As("calibration.lines_changed")),
    Route::delete("/calibration/lines", Role::Admin, Log::As("calibration.lines_reset")),
    Route::put("/calibration/runs/{id}/points/{key}", Role::Admin, Log::As("calibration.labelled")),
];

/// Its tables: `migrations/*.sql`, versions 1000-1999.
static MIGRATIONS: Migrator = sqlx::migrate!("src/modules/code_reviewer/migrations");

/// Whether automatic reviews and follow-ups may be queued now: `None`
/// yes; `Some(why)` no, with the sentence the repository page shows. A
/// pull request not queued for it is not marked in any way: the next look
/// once the answer is yes queues it. Handed over by the shell.
pub type AutoGate = Arc<dyn Fn() -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<String>> + Send>> + Send + Sync>;

/// The module's own state.
pub struct ReviewerState {
    pub pool: PgPool,
    pub config: Config,
    /// Checkouts a review may name: the folders directly in here.
    pub repos_dir: PathBuf,
    /// Pasted diffs wait here until their review ends.
    pub diffs_dir: PathBuf,
    /// Wakes the one that answers replies when one is seen.
    pub replies: Notify,
    /// Wakes a worker when a review is queued.
    pub queued: Notify,
    /// Where the GitHub token in `config` came from.
    pub github_source: Option<TokenSource>,
    /// Reviews being posted by hand right now.
    pub posting: api::Posting,
    /// Where what its jobs do is published (the shell's bus).
    pub events: Events,
    /// The evaluation set a calibration run reviews (`REVIEWER_EVAL_DIR`).
    pub eval_dir: PathBuf,
    /// The calibration run this process is running, if any.
    pub calibrating: calibration::Calibrating,
    /// "May automatic reviews be queued now?"; `None`: always yes.
    pub auto_gate: Option<AutoGate>,
    /// The poller's last answer from `auto_gate`, so a change is published.
    pub auto_paused: Mutex<Option<String>>,
    /// Enters in the audit log what the server posts by itself.
    pub automatic: Automatic,
    /// One commit's status is sent by one task at a time.
    pub check_locks: check::Locks,
    /// What of the subscription's limits cannot be read now.
    pub limits_outages: limits::Outages,
    /// GitHub's webhooks: the secrets, and the looks they asked for.
    pub webhooks: webhooks::Webhooks,
    /// What the server counts since it started (the shell's).
    pub counters: Counters,
}

impl ReviewerState {
    /// Why automatic review is paused now; `None` when it is not.
    pub async fn auto_paused_now(&self) -> Option<String> {
        match &self.auto_gate {
            Some(gate) => gate().await,
            None => None,
        }
    }
}

pub fn router(state: Arc<ReviewerState>) -> Router {
    let routes = Router::new()
        .route("/repos", get(api::list_repos))
        .route("/estimates", post(api::estimate))
        .route("/reviews", post(api::create).get(api::list))
        .route("/reviews/{id}", get(api::one))
        .route("/reviews/{id}/report", get(api::report))
        .route("/reviews/{id}/post-preview", get(api::post_preview))
        .route("/reviews/{id}/post", post(api::post))
        .route("/reviews/{id}/rest", post(api::review_rest))
        .route("/reviews/{id}/check", post(check::set_again))
        .route("/reviews/{id}/check/pass", post(check::pass))
        .route("/reviews/{id}/replies", get(replies::list))
        .route("/reviews/{id}/findings/{finding}/withdrawal/confirm", post(withdrawals::confirm))
        .route("/replies/{id}", put(replies::edit))
        .route("/replies/{id}/send", post(replies::send_draft))
        .route("/replies/{id}/drop", post(replies::drop_draft))
        .route("/settings", get(api::settings).put(api::update_settings))
        .route("/github", get(api::github))
        .route("/repositories", post(api::connect).get(api::repositories))
        .route("/repositories/{id}", get(api::repository).put(api::update_repository).delete(api::remove_repository))
        .route("/repositories/{id}/pulls", get(api::pulls))
        .route("/repositories/{id}/pulls/{number}/reviews", post(api::review_pull).get(api::pull_reviews))
        .route("/webhooks", get(webhooks::list))
        .route("/webhooks/github", post(webhooks::receive).layer(DefaultBodyLimit::max(webhooks::MAX_BODY_BYTES)))
        .route("/calibration", get(calibration::get))
        .route("/calibration/runs", post(calibration::start_run))
        .route("/calibration/runs/import", post(calibration::import))
        .route("/calibration/lines", put(calibration::put_lines).delete(calibration::delete_lines))
        .route("/calibration/runs/{id}/points/{key}", put(calibration::label_point));
    crate::server::http::with_body_limit(routes, model::MAX_BODY_BYTES).with_state(state)
}

/// Makes the module's folders, requeues what a previous process left
/// running, and starts the workers and, when GitHub is connected, the
/// poller for automatic review (every `poll_secs`, at least 15).
///
/// There are always `model::MAX_CONCURRENT` workers; how many reviews run
/// at once is the `settings` table's limit, checked where a review is
/// claimed (`db::claim`), so it can change while the server runs.
#[allow(clippy::too_many_arguments)]
pub async fn start(pool: PgPool, config: Config, github_source: Option<TokenSource>, data_dir: &Path, repos_dir: &Path, poll_secs: u64, events: Events, eval_dir: &Path, auto_gate: Option<AutoGate>, automatic: Automatic, webhooks: WebhookSetup, counters: Counters) -> Result<Arc<ReviewerState>> {
    let diffs_dir = data_dir.join("diffs");
    tokio::fs::create_dir_all(&diffs_dir).await.with_context(|| format!("creating {}", diffs_dir.display()))?;
    tokio::fs::create_dir_all(repos_dir).await.with_context(|| format!("creating {}", repos_dir.display()))?;
    let requeued = db::requeue_running(&pool).await?;
    if requeued > 0 {
        log::info("start.requeued", "reviews left running by a previous process were requeued").count("reviews", requeued).write();
    }
    let stopped = db::fail_unfinished_calibration_runs(&pool, "The server stopped while this calibration run was going: start it again.").await?;
    if stopped > 0 {
        log::info("start.calibration_failed", "calibration runs left unfinished by a previous process were marked failed").count("runs", stopped).write();
    }
    let github = config.github_token.is_some();
    // Each file's names and definitions are kept by content id, shared by
    // every review (a local checkout's are kept in memory: the pipeline's rule).
    let mut config = config;
    config.context.cache = Some(Arc::new(symbols::PgSymbols::new(pool.clone(), tokio::runtime::Handle::current())));
    let state = Arc::new(ReviewerState { pool, config, repos_dir: repos_dir.to_path_buf(), diffs_dir, queued: Notify::new(), github_source, posting: Arc::new(Mutex::new(HashSet::new())), events, eval_dir: eval_dir.to_path_buf(), calibrating: Arc::default(), auto_gate, auto_paused: Mutex::new(None), automatic, check_locks: Default::default(), limits_outages: Default::default(), replies: Notify::new(), webhooks: webhooks::Webhooks::new(webhooks), counters });
    webhooks::left_over(&state).await?;
    tokio::spawn(check::sweep(state.clone()));
    tokio::spawn(limits::watch(state.clone()));
    for _ in 0..model::MAX_CONCURRENT {
        tokio::spawn(worker::run(state.clone()));
    }
    if github {
        tokio::spawn(replies::run(state.clone()));
        tokio::spawn(poller::run(state.clone(), Duration::from_secs(poll_secs.max(15))));
    } else {
        log::info("start.no_polling", "automatic review is off: GitHub is not connected").write();
    }
    Ok(state)
}

/// For the metrics, through the shell: the subscription's shares by window,
/// whether automatic reviews wait for its limit, and whether the last poll
/// found them paused (the budget).
pub async fn held_now(state: &ReviewerState) -> (Vec<(&'static str, f64)>, bool, bool) {
    let (windows, held) = limits::shares(state).await;
    let paused = state.auto_paused.lock().unwrap_or_else(|e| e.into_inner()).is_some();
    (windows, held, paused)
}

/// The full names (`owner/name`) of the connected GitHub repositories, as
/// another module asks for them through the shell (the guidelines module's
/// page lists them).
pub async fn connected_repositories(pool: &PgPool) -> sqlx::Result<Vec<String>> {
    Ok(db::repositories(pool).await?.into_iter().map(|r| r.full_name).collect())
}

/// The same, each with whether its reviews offer one-click fixes: what a
/// request to the reviewer says depends on it, and the guidelines module's
/// preview shows that request.
pub async fn connected_fixes(pool: &PgPool) -> sqlx::Result<Vec<(String, bool)>> {
    Ok(db::repositories(pool).await?.into_iter().map(|r| (r.full_name, r.rules.0.one_click_fixes)).collect())
}
