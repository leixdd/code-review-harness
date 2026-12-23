//! Layer 6, the server shell: startup, the pool, the modules switched on
//! (`MODULES`, `Enabled`) and their migrations, `GET /api/modules`, the
//! routers put together, the page routes. The shell sees every module; a
//! module sees no other. Where one module needs another's function, it
//! declares the plain function it wants and the shell hands it over here
//! when both are on: the insights module gets the code reviewer's records
//! and queue (`insights::Reviews`, built in `reviews_for_insights`); the
//! learnings module gets a review's finding and what its learnings did
//! (`reviews_for_learnings`); the
//! costs module gets the same records (`finished_since`), and the code
//! reviewer's poller gets the costs module's answer to "may automatic
//! reviews be queued now?" (`code_reviewer::AutoGate`, `auto_gate`).
//!
//! Every `/api` request passes the guard (`guard`, decision 0036): who it
//! comes from is the accounts module's answer, what it may do is each
//! route's own declaration. The accounts module is always on.
//!
//! `http`, `access`, `module` and `events` (layer 4) are below the modules: every
//! module's handlers answer with `http`, every module describes itself with
//! `module`, and a module publishes what its jobs do to the `events` bus it
//! is handed. `live` (here, layer 6) serves that bus as `GET /api/events`.

pub mod access;
pub mod counters;
pub mod events;
pub mod guard;
pub mod http;
pub mod live;
pub mod migrate;
pub mod module;
pub mod pages;

use crate::platform::log;
use crate::modules::{accounts, code_reviewer, costs, guidelines, insights, learnings, notifications};
use crate::pipeline::Config;
use access::{Automatic, Log, Role, Route};
use anyhow::{bail, Context, Result};
use axum::http::{header, HeaderValue};
use axum::middleware;
use axum::response::Response;
use axum::routing::get;
use axum::{Json, Router};
use guard::{Door, Front, Guard};
use http::ApiError;
use module::Module;
use sqlx::postgres::PgPoolOptions;
use std::path::PathBuf;
use std::sync::Arc;

/// Every module the server knows, in navigation order.
pub static MODULES: [&Module; 7] = [&code_reviewer::MODULE, &insights::MODULE, &costs::MODULE, &guidelines::MODULE, &learnings::MODULE, &notifications::MODULE, &accounts::MODULE];

/// The default `REVIEWER_MODULES`: all of them.
pub const DEFAULT_MODULES: &str = "code_reviewer,insights,costs,guidelines,learnings,notifications,accounts";

fn known() -> String {
    MODULES.iter().map(|m| m.id).collect::<Vec<_>>().join(", ")
}

/// The modules switched on, from `REVIEWER_MODULES` / `--modules`: a comma
/// list of ids (spaces and case ignored, repeats harmless). An unknown id
/// or an empty list is an error that names the known ones. The accounts
/// module is on whatever the list says: leaving it out must not take the
/// sign-in away.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Enabled(Vec<&'static str>);

impl Enabled {
    pub fn parse(list: &str) -> Result<Enabled> {
        let mut on = Vec::new();
        for raw in list.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            let id = raw.to_ascii_lowercase().replace('-', "_");
            let Some(m) = MODULES.iter().find(|m| m.id == id) else {
                bail!("unknown module \"{raw}\" in REVIEWER_MODULES / --modules; the modules are: {}", known());
            };
            if !on.contains(&m.id) {
                on.push(m.id);
            }
        }
        if on.is_empty() {
            bail!("no module is enabled: set REVIEWER_MODULES / --modules to one or more of {}", known());
        }
        Ok(Enabled(MODULES.iter().map(|m| m.id).filter(|id| on.contains(id) || *id == accounts::MODULE.id).collect()))
    }

    pub fn has(&self, id: &str) -> bool {
        self.0.contains(&id)
    }

    /// The modules on, in navigation order.
    pub fn modules(&self) -> impl Iterator<Item = &'static Module> + '_ {
        MODULES.iter().copied().filter(|m| self.has(m.id))
    }

    pub fn names(&self) -> String {
        self.0.join(", ")
    }
}

/// `GET /api/modules`: every module the server knows, whether it is on,
/// what it works on, its place in the navigation and its name, so any
/// front end builds its navigation without knowing the modules in advance.
async fn list_modules(axum::extract::State(enabled): axum::extract::State<Enabled>) -> Json<serde_json::Value> {
    let modules: Vec<serde_json::Value> = MODULES
        .iter()
        .map(|m| serde_json::json!({"id": m.id, "enabled": enabled.has(m.id), "category": m.material.name(), "order": m.order, "name": m.name}))
        .collect();
    Json(serde_json::json!({ "modules": modules }))
}

/// Server settings, apart from the provider `Config`.
#[derive(Debug, Clone)]
pub struct Settings {
    pub database_url: String,
    /// The server's own files (pasted diffs while their review waits).
    pub data_dir: PathBuf,
    /// The folder that holds the checkouts a review may name.
    pub repos_dir: PathBuf,
    pub bind: String,
    /// How others reach the server: its public address, a proxy in front.
    pub front: Front,
    /// Served at `/`. It need not exist. `None` (`REVIEWER_WEB_DIR=none`):
    /// only `/api` is served, for a front end deployed on its own.
    pub web_dir: Option<PathBuf>,
    /// Seconds between the code reviewer's looks at repositories with
    /// automatic review on.
    pub poll_secs: u64,
    /// Minutes between the insights module's reads of reactions on posted
    /// comments (0: never), and the days of posted reviews read.
    pub reactions_mins: u64,
    pub reactions_days: i64,
    /// Minutes between its reads of reviewed pull requests' states (0: never).
    pub pull_states_mins: u64,
    /// Where the GitHub token in `Config` came from (never the token).
    pub github_source: Option<crate::shared::github::TokenSource>,
    /// What GitHub signs its webhooks with; none: webhooks are off.
    pub webhook_secrets: code_reviewer::WebhookSecrets,
    /// Where notifications can go, and how often.
    pub channels: notifications::Channels,
    pub notify_pace: notifications::Pace,
    pub modules: Enabled,
    /// The folder that holds the modules' folders: each module's web files
    /// are in `<dir>/<id>/ui/web/`.
    pub modules_dir: PathBuf,
    /// The evaluation set a calibration run reviews (`REVIEWER_EVAL_DIR`).
    pub eval_dir: PathBuf,
    /// Repositories the metrics count by name (`REVIEWER_METRICS_REPOSITORIES`; 0: none).
    pub metrics_repositories: usize,
}

/// What the router is put together from.
pub struct Parts {
    pub enabled: Enabled,
    /// The bus the modules publish to; `GET /api/events` forwards it.
    pub events: events::Events,
    pub code_reviewer: Option<Arc<code_reviewer::ReviewerState>>,
    pub insights: Option<Arc<insights::InsightsState>>,
    pub costs: Option<Arc<costs::CostsState>>,
    pub guidelines: Option<Arc<guidelines::GuidelinesState>>,
    pub learnings: Option<Arc<learnings::LearningsState>>,
    pub notifications: Option<Arc<notifications::NotificationsState>>,
    pub accounts: Option<Arc<accounts::AccountsState>>,
    /// Who opens the door to every route.
    pub door: Door,
    pub front: Front,
    /// `None`: the API only.
    pub web_dir: Option<PathBuf>,
    pub modules_dir: PathBuf,
}

/// `/api` (`/api/modules`, then the routes of each module that is on; an
/// unknown path, a disabled module's included, is a 404 in the API's
/// shape), then the web UI: the page paths of the modules that are on get
/// `index.html`, every other path is a static file. With no web folder
/// only `/api` is served: the API never depends on the page.
pub fn router(parts: Parts) -> Router {
    let (web_dir, modules_dir, enabled) = (parts.web_dir.clone(), parts.modules_dir.clone(), parts.enabled.clone());
    let guard = Guard::new(parts.door.clone(), parts.front.clone(), declared(&enabled));
    let app = api(parts).layer(middleware::from_fn_with_state(guard, guard::check));
    let app = match web_dir {
        None => app,
        Some(web_dir) => {
            let page_paths: Vec<&str> = enabled.modules().flat_map(|m| m.pages.iter().copied()).collect();
            let module_webs: Vec<(&str, PathBuf)> = enabled.modules().map(|m| (m.id, pages::module_web_dir(&modules_dir, m.id))).collect();
            app.merge(pages::app_routes(&web_dir, &page_paths, &module_webs))
        }
    };
    app.layer(middleware::map_response(not_in_a_frame)).layer(middleware::from_fn(guard::told))
}

/// The shell's own routes. The events carry ids and names a viewer may read.
const ROUTES: &[Route] = &[
    Route::open("GET", "/health", Log::No("a read")),
    Route::get("/modules", Role::Viewer),
    Route::get("/events", Role::Viewer),
];

/// Every route of the shell and of the modules that are on, with what it
/// needs.
fn declared(enabled: &Enabled) -> impl Iterator<Item = Route> + '_ {
    ROUTES.iter().chain(enabled.modules().flat_map(|m| m.routes)).copied()
}

/// `GET /api/health`: the server answers; nothing about it is said.
async fn health() -> Json<serde_json::Value> {
    Json(serde_json::json!({ "status": "ok" }))
}

/// No other site may show the page in a frame and have a person's clicks
/// land on it. Beside a policy the answer has already, not instead of it: a
/// browser keeps to all of them.
async fn not_in_a_frame(mut res: Response) -> Response {
    let headers = res.headers_mut();
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.append(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static("frame-ancestors 'none'"));
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    res
}

/// Every `/api` route, before the guard: only `router` may serve it.
fn api(parts: Parts) -> Router {
    let Parts { enabled, events, code_reviewer, insights, costs, guidelines, learnings, notifications, accounts, .. } = parts;
    let mut api = Router::new().route("/health", get(health)).route("/modules", get(list_modules).with_state(enabled)).merge(live::router(events));
    if let Some(state) = code_reviewer {
        api = api.merge(code_reviewer::router(state));
    }
    if let Some(state) = insights {
        api = api.merge(insights::router(state));
    }
    if let Some(state) = costs {
        api = api.merge(costs::router(state));
    }
    if let Some(state) = guidelines {
        api = api.merge(guidelines::router(state));
    }
    if let Some(state) = accounts {
        api = api.merge(accounts::router(state));
    }
    if let Some(state) = learnings {
        api = api.merge(learnings::router(state));
    }
    if let Some(state) = notifications {
        api = api.merge(notifications::router(state));
    }
    let no_such_endpoint = || async { ApiError::new(axum::http::StatusCode::NOT_FOUND, "no such endpoint") };
    // `/api/` itself is not inside the nest: it gets the same answer.
    Router::new().nest("/api", api.fallback(no_such_endpoint)).route("/api/", axum::routing::any(no_such_endpoint))
}

async fn connect(database_url: &str) -> Result<sqlx::PgPool> {
    PgPoolOptions::new().max_connections(24).connect(database_url).await.context("connecting to the database")
}

/// `reviewer-server account ...`, on the server's machine.
pub async fn account_command(database_url: &str, command: accounts::command::Command) -> Result<()> {
    let pool = connect(database_url).await?;
    migrate::run(&pool, &[&accounts::MODULE]).await.context("running migrations")?;
    accounts::command::run(&pool, command).await
}

/// Starts the server's log (`platform/log`) with what it needs of the
/// layers above it: the secret scanner's redaction, and what may be said of
/// a git host's error (its status; not its words, which can quote a title).
pub fn start_log(level: log::Level, format: log::Format) {
    log::install(log_setup(level, format));
}

fn log_setup(level: log::Level, format: log::Format) -> log::Setup {
    log::Setup { level, format, redact: crate::tools::scan_secrets::redact_lines, describe: crate::shared::github::status_only }
}

/// What the server does by itself, for the audit log.
fn automatic(accounts: Arc<accounts::AccountsState>) -> Automatic {
    Arc::new(move |action, target, detail| {
        let accounts = accounts.clone();
        Box::pin(async move { accounts::record(&accounts, accounts::NewEntry { how: "automatic", action: action.into(), target, detail, ..Default::default() }).await })
    })
}

pub async fn serve(settings: Settings, config: Config) -> Result<()> {
    let pool = connect(&settings.database_url).await?;
    let enabled = settings.modules.clone();
    log::info("start.modules", "modules on").setting("modules", &enabled.names()).write();
    migrate::run(&pool, &enabled.modules().collect::<Vec<_>>()).await.context("running migrations")?;
    let front = settings.front.clone();
    let https = front.public_url.as_ref().is_some_and(|p| p.https);
    let accounts = accounts::start(pool.clone(), https);
    // Before anything is started: whether it may be reached at all.
    let any_account = accounts::sign_in_needed(&accounts).await.context("looking for accounts")?;
    let listener = tokio::net::TcpListener::bind(&settings.bind).await.with_context(|| format!("binding {}", settings.bind))?;
    let at = listener.local_addr()?;
    guard::may_listen(at, &front, any_account)?;
    say_how_reached(at, &front, any_account);
    let events = events::Events::new();
    // The guidelines the owner keeps on the server reach every run through
    // the pipeline's settings, read when each run starts.
    let mut config = config;
    if enabled.has(guidelines::MODULE.id) {
        config.guidelines = Some(guidelines::store(pool.clone()));
    }
    // So does what each repository's team dismissed, read for its pull requests.
    if enabled.has(learnings::MODULE.id) {
        config.learnings = Some(learnings::store(pool.clone()));
    }
    let guidelines_state = enabled.has(guidelines::MODULE.id).then(|| {
        let connected = enabled.has(code_reviewer::MODULE.id).then(|| connected_for_guidelines(pool.clone()));
        guidelines::start(pool.clone(), events.clone(), config.clone(), connected)
    });
    let reviews_on = enabled.has(code_reviewer::MODULE.id);
    let learnings_state = enabled.has(learnings::MODULE.id).then(|| learnings::start(pool.clone(), events.clone(), reviews_on.then(|| reviews_for_learnings(pool.clone()))));
    // The insights module reads reactions and pull request states from the
    // same GitHub, with the same token, as the code reviewer (made only
    // when the insights module is on).
    let reads = enabled.has(insights::MODULE.id).then(|| insights::GitHubReads {
        host: Arc::new(config.github()),
        reactions_mins: settings.reactions_mins,
        reactions_days: settings.reactions_days,
        states_mins: settings.pull_states_mins,
    });
    let costs = enabled.has(costs::MODULE.id).then(|| costs::start(pool.clone(), events.clone(), reviews_on.then(|| finished_between(pool.clone())), reviews_on.then(|| replies_between(pool.clone()))));
    let counters = counters::Counters::new(settings.metrics_repositories);
    let code_reviewer = if reviews_on {
        let gate = costs.clone().map(auto_gate);
        let webhooks = code_reviewer::WebhookSetup { secrets: settings.webhook_secrets, public_origin: front.public_url.as_ref().map(|p| p.origin.clone()) };
        let state = code_reviewer::start(pool.clone(), config, settings.github_source, &settings.data_dir, &settings.repos_dir, settings.poll_secs, events.clone(), &settings.eval_dir, gate, automatic(accounts.clone()), webhooks, counters.clone()).await?;
        Some(state)
    } else {
        None
    };
    let handed = insights::Handed {
        dismissed: enabled.has(learnings::MODULE.id).then(|| dismissed_for_insights(pool.clone())),
        counters: reviews_on.then(|| counters.clone()),
        subscription: code_reviewer.clone().map(subscription_for_insights),
    };
    let insights = enabled.has(insights::MODULE.id).then(|| insights::start(pool.clone(), events.clone(), code_reviewer.as_ref().map(|_| reviews_for_insights(pool.clone())), reads, handed));
    let notifications = if enabled.has(notifications::MODULE.id) {
        let sources = sources_for_notifications(&pool, code_reviewer.clone(), costs.is_some());
        let given = notifications::Given { channels: settings.channels, pace: settings.notify_pace, sources, origin: front.public_url.as_ref().map(|p| p.origin.clone()), counters, redact: crate::tools::scan_secrets::redact_lines };
        Some(notifications::start(pool.clone(), events.clone(), given).await.context("starting the notifications")?)
    } else {
        None
    };
    log::info("start.listening", "reviewer-server listening").setting("address", &format!("http://{at}")).setting("checkouts", &settings.repos_dir.display().to_string()).write();
    if settings.web_dir.is_none() {
        log::info("start.api_only", "serving the API only (REVIEWER_WEB_DIR=none): no page").write();
    }
    let door = Door::Accounts(accounts.clone());
    let app = router(Parts { enabled, events, code_reviewer, insights, costs, guidelines: guidelines_state, learnings: learnings_state, notifications, accounts: Some(accounts), door, front, web_dir: settings.web_dir, modules_dir: settings.modules_dir });
    axum::serve(listener, app.into_make_service_with_connect_info::<std::net::SocketAddr>())
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
            log::info("stop.asked", "shutting down; running reviews are requeued at the next start").write();
        })
        .await?;
    Ok(())
}

/// Says at startup who can use the server, and what is missing when others
/// reach it.
fn say_how_reached(at: std::net::SocketAddr, front: &Front, any_account: bool) {
    if !any_account {
        log::warn("start.no_sign_in", "no sign-in, there is no account: whoever uses this machine can do everything").word("next", accounts::FIRST_ADMIN).write();
        return;
    }
    log::info("start.sign_in", "sign-in is needed").write();
    let https = front.public_url.as_ref().is_some_and(|p| p.https);
    if !https && !at.ip().is_loopback() {
        log::warn("start.plain_http", "plain http, so passwords and sessions cross the network unencrypted: put a proxy with TLS in front and set REVIEWER_PUBLIC_URL to its https address (docs/deploying.md)").setting("address", &at.to_string()).write();
    }
    if https && !front.behind_proxy {
        log::warn("start.proxy_not_said", "REVIEWER_PUBLIC_URL is https, so a proxy is in front, but REVIEWER_BEHIND_PROXY is not set: failed sign-ins of everyone are counted under the proxy's address, and strangers can make everyone wait").write();
    }
}

/// The code reviewer's finished reviews since a time, as records, for the
/// insights module (handed over only while the code reviewer is on).
fn finished_since(pool: sqlx::PgPool) -> insights::FinishedSince {
    Arc::new(move |since| {
        let pool = pool.clone();
        Box::pin(async move { Ok(code_reviewer::finished_since(&pool, since).await?) })
    })
}

/// The same query with an upper bound, as the costs module asks for it to
/// read a whole month page by page.
fn finished_between(pool: sqlx::PgPool) -> costs::FinishedBetween {
    Arc::new(move |since, until| {
        let pool = pool.clone();
        Box::pin(async move { Ok(code_reviewer::finished_between(&pool, since, until).await?) })
    })
}

/// What answering replies to the reviews' comments was billed, for the costs
/// module.
fn replies_between(pool: sqlx::PgPool) -> costs::RepliesBetween {
    Arc::new(move |since, until| {
        let pool = pool.clone();
        Box::pin(async move { Ok(code_reviewer::replies_charged(&pool, since, until).await?.into_iter().map(|r| costs::model::Reply { at: r.at, repository: r.repository, charges: r.charges }).collect()) })
    })
}

/// The costs module's answer to "may automatic reviews be queued now?", as
/// the code reviewer's poller asks it.
fn auto_gate(costs: Arc<costs::CostsState>) -> code_reviewer::AutoGate {
    Arc::new(move || {
        let costs = costs.clone();
        Box::pin(async move { costs::auto_paused(&costs).await })
    })
}

/// The code reviewer's connected repositories, as the guidelines module
/// asks for them (handed over only while the code reviewer is on).
fn connected_for_guidelines(pool: sqlx::PgPool) -> guidelines::Connected {
    Arc::new(move || {
        let pool = pool.clone();
        Box::pin(async move {
            let list = code_reviewer::connected_fixes(&pool).await?;
            Ok(list.into_iter().map(|(full_name, one_click_fixes)| guidelines::Repository { full_name, one_click_fixes }).collect())
        })
    })
}

/// What the other modules that are on know, as the notifications module asks
/// for it.
fn sources_for_notifications(pool: &sqlx::PgPool, reviewer: Option<Arc<code_reviewer::ReviewerState>>, costs_on: bool) -> notifications::Sources {
    let mut sources = notifications::Sources::default();
    if costs_on {
        let pool = pool.clone();
        sources.budget = Some(Arc::new(move || {
            let pool = pool.clone();
            Box::pin(async move { Ok(costs::alert(&pool).await?.map(|a| notifications::BudgetNow { month: a.month, level: a.level, warn_at_percent: a.warn_at_percent, pauses: a.pauses })) })
        }));
    }
    let Some(state) = reviewer else { return sources };
    let (a, b, c) = (pool.clone(), pool.clone(), pool.clone());
    sources.ended = Some(Arc::new(move |since| {
        let pool = a.clone();
        Box::pin(async move { Ok(code_reviewer::ended_since(&pool, since).await?.into_iter().map(ended_for_notifications).collect()) })
    }));
    sources.waiting = Some(Arc::new(move |since| {
        let pool = b.clone();
        Box::pin(async move {
            let list = code_reviewer::waiting_since(&pool, since).await?;
            Ok(list.into_iter().map(|w| notifications::Waiting { reply: w.reply, withdrawal: w.withdrawal, review: w.review, repository: w.repository, number: w.number, at: w.at }).collect())
        })
    }));
    sources.connected = Some(Arc::new(move || {
        let pool = c.clone();
        Box::pin(async move { Ok(code_reviewer::connected_repositories(&pool).await?) })
    }));
    sources.held = Some(Arc::new(move || {
        let state = state.clone();
        Box::pin(async move { code_reviewer::held_until(&state).await })
    }));
    sources
}

fn ended_for_notifications(e: code_reviewer::EndedReview) -> notifications::Ended {
    let of = |s| e.findings.iter().filter(|(f, _)| *f == s).count() as u32;
    let counts = crate::shared::types::Severity::ALL.map(of);
    notifications::Ended { id: e.id, repository: e.repository, number: e.number, head: e.head, rest: e.rest, failed: e.failed, incomplete: e.incomplete, only_cut: e.only_cut, limited: e.limited, limit_until: e.limit_until, counts, titles: e.findings, check: e.check, pull_url: e.pull_url, finished_at: e.finished_at }
}

/// The code reviewer's findings, repositories and what the learnings did in
/// its reviews, as the learnings module asks for them.
fn reviews_for_learnings(pool: sqlx::PgPool) -> learnings::Reviews {
    let (b, c) = (pool.clone(), pool.clone());
    learnings::Reviews {
        finding: Arc::new(move |review, finding| {
            let pool = pool.clone();
            Box::pin(async move { Ok(code_reviewer::finding_of(&pool, review, &finding).await?.map(|(repository, finding)| learnings::Found { repository, finding })) })
        }),
        connected: Arc::new(move || {
            let pool = b.clone();
            Box::pin(async move { Ok(code_reviewer::connected_repositories(&pool).await?) })
        }),
        applied: Arc::new(move |repositories| {
            let pool = c.clone();
            Box::pin(async move {
                let did = code_reviewer::learnings_applied(&pool, &repositories).await?;
                Ok(did.into_iter().map(|a| learnings::Applied { learning: a.learning, held_back: a.held_back, labelled: a.labelled, last_at: a.last_at, last_review: a.last_review }).collect())
            })
        }),
    }
}

/// The findings people turned down, from the learnings module, as the
/// insights module asks for them (an outcome of their own).
fn dismissed_for_insights(pool: sqlx::PgPool) -> insights::AskDismissed {
    Arc::new(move |reviews| {
        let pool = pool.clone();
        Box::pin(async move {
            let list = learnings::dismissals(&pool, &reviews).await?;
            Ok(list.into_iter().map(|(review_id, finding_id, learning, by, at)| insights::Dismissal { review_id, finding_id, what: insights::Dismissed { learning, by, at } }).collect())
        })
    })
}

/// The subscription's limits and what holds automatic reviews, for the metrics.
fn subscription_for_insights(state: Arc<code_reviewer::ReviewerState>) -> insights::AskSubscription {
    Arc::new(move || {
        let state = state.clone();
        Box::pin(async move {
            let (windows, held, paused) = code_reviewer::held_now(&state).await;
            Ok(insights::Subscription { windows, held, paused })
        })
    })
}

/// The code reviewer's records and queue, as the insights module asks for
/// them (handed over only while the code reviewer is on).
fn reviews_for_insights(pool: sqlx::PgPool) -> insights::Reviews {
    let (b, c, d) = (pool.clone(), pool.clone(), pool.clone());
    insights::Reviews {
        finished_since: finished_since(pool),
        finished_one: Arc::new(move |id| {
            let pool = b.clone();
            Box::pin(async move { Ok(code_reviewer::finished_one(&pool, id).await?) })
        }),
        of_pulls: Arc::new(move |pulls| {
            let pool = d.clone();
            Box::pin(async move { Ok(code_reviewer::finished_of_pulls(&pool, &pulls).await?) })
        }),
        queue_now: Arc::new(move || {
            let pool = c.clone();
            Box::pin(async move {
                let (queued, running, limit, oldest_wait_secs) = code_reviewer::queue_now(&pool).await?;
                Ok(insights::QueueNow { queued, running, limit, oldest_wait_secs })
            })
        }),
    }
}

#[cfg(test)]
mod sign_in_tests;

#[cfg(test)]
mod tests {
    use super::*;

    /// The tests that write this month's reviews to the scratch database
    /// take turns, so one's sums never see the other's rows.
    static THIS_MONTH: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    #[test]
    fn the_module_list_is_parsed_plainly() {
        assert_eq!(Enabled::parse(" Code-Reviewer, code_reviewer ").unwrap().names(), "code_reviewer, accounts");
        assert!(Enabled::parse("code_reviewer,billing").unwrap_err().to_string().contains("the modules are: code_reviewer, insights, costs, guidelines, learnings, notifications, accounts"));
        assert_eq!(Enabled::parse(DEFAULT_MODULES).unwrap().names(), "code_reviewer, insights, costs, guidelines, learnings, notifications, accounts");
        // Always there: a list cannot switch the sign-in off.
        assert_eq!(Enabled::parse("insights").unwrap().names(), "insights, accounts");
        assert!(Enabled::parse(" , ").unwrap_err().to_string().contains("no module is enabled"));
    }

    #[tokio::test]
    async fn a_module_that_is_off_has_no_routes_and_the_list_says_so() {
        use tower::ServiceExt;
        let web = std::env::temp_dir().join(format!("reviewer-shell-{}", std::process::id()));
        // Only the shell's own route exists with no module state.
        let app = router(Parts { enabled: Enabled::parse("code_reviewer").unwrap(), events: events::Events::new(), code_reviewer: None, insights: None, costs: None, guidelines: None, learnings: None, notifications: None, accounts: None, door: Door::As(Some(Role::Admin)), front: Front::default(), web_dir: Some(web.clone()), modules_dir: web });
        let get = |path: &'static str| {
            let app = app.clone();
            async move {
                let res = app.oneshot(axum::http::Request::get(path).body(axum::body::Body::empty()).unwrap()).await.unwrap();
                let status = res.status().as_u16();
                (status, String::from_utf8(axum::body::to_bytes(res.into_body(), 1 << 20).await.unwrap().to_vec()).unwrap())
            }
        };
        let (status, body) = get("/api/modules").await;
        assert_eq!(status, 200);
        assert!(body.contains(r#""id":"code_reviewer""#) && body.contains(r#""category":"code""#), "{body}");
        for path in ["/api/reviews", "/api/guidelines", "/api/guidelines/defaults/react", "/api/learnings", "/api/", "/api/nothing/here"] {
            assert_eq!(get(path).await, (404, r#"{"error":"no such endpoint"}"#.to_string()), "{path}");
        }
        // A plain GET of the WebSocket route says so in the API's shape.
        let (status, body) = get("/api/events").await;
        assert_eq!(status, 426);
        assert!(body.starts_with(r#"{"error":"This is a WebSocket"#), "{body}");
    }

    #[tokio::test]
    async fn insights_answers_with_the_code_reviewer_off_and_in_api_only_mode() {
        use tower::ServiceExt;
        // No query runs without the code reviewer: the pool is never connected.
        let pool = sqlx::postgres::PgPoolOptions::new().connect_lazy("postgres://nobody@127.0.0.1:1/none").unwrap();
        let state = insights::start(pool, events::Events::new(), None, None, Default::default());
        let dir = std::env::temp_dir().join(format!("reviewer-insights-{}", std::process::id()));
        let app = router(Parts { enabled: Enabled::parse("insights").unwrap(), events: events::Events::new(), code_reviewer: None, insights: Some(state), costs: None, guidelines: None, learnings: None, notifications: None, accounts: None, door: Door::As(Some(Role::Admin)), front: Front::default(), web_dir: None, modules_dir: dir });
        let get = |path: &'static str| {
            let app = app.clone();
            async move {
                let res = app.oneshot(axum::http::Request::get(path).body(axum::body::Body::empty()).unwrap()).await.unwrap();
                let status = res.status().as_u16();
                (status, serde_json::from_slice::<serde_json::Value>(&axum::body::to_bytes(res.into_body(), 1 << 20).await.unwrap()).unwrap())
            }
        };
        let (status, m) = get("/api/metrics").await;
        assert_eq!(status, 200);
        assert_eq!((m["reviews_available"].clone(), m["queue"].clone()), (serde_json::json!(false), serde_json::Value::Null));
        assert!(m["github"].as_object().unwrap().contains_key("rate_limit"), "{m}");
        let (status, d) = get("/api/insights?days=7").await;
        assert_eq!(status, 200);
        assert_eq!((d["days"].as_i64(), d["totals"]["reviews"].as_i64(), d["daily"].as_array().map(Vec::len)), (Some(7), Some(0), Some(7)));
        assert_eq!(get("/api/insights?days=0").await.0, 400);
        assert_eq!(get("/api/insights/reviews/not-a-uuid").await.0, 404);
        assert_eq!(get("/api/insights/reviews/00000000-0000-0000-0000-000000000000").await.0, 404);
        // The code reviewer's routes are not there.
        assert_eq!(get("/api/reviews").await.0, 404);
    }

    /// The log with what the server really hands it: the secret scanner and
    /// the git host's errors.
    #[test]
    fn no_secret_title_or_forged_line_reaches_the_log_in_either_format() {
        let key = format!("ghp_{}", "aB3dE6gH9".repeat(4));
        let said = format!("Validation Failed: PLANTED-TITLE x\n2026-12-22T00:00:00.000Z ERROR forged.line oh Authorization: Bearer {key}");
        let host = || anyhow::Error::new(crate::shared::github::HostError { status: 422, message: said.clone(), rate_limited: false, retry_after: None });
        for format in [log::Format::Text, log::Format::Json] {
            let setup = log_setup(log::Level::Debug, format);
            let lines = [
                log::warn("a.b", "m").reason(host()),
                log::warn("a.b", "m").reason(host().context(said.clone())),
                log::warn("a.b", "m").reason(said.clone()),
                log::warn("a.b", "m").reason(anyhow::anyhow!("{said}")),
                log::warn("a.b", "m").repository(&said).route(&said).commit(&said),
            ];
            for line in lines {
                let text = line.as_written(&setup);
                assert_eq!(text.matches('\n').count(), 1, "{text}");
                assert!(!text.contains("PLANTED") && !text.contains(&key) && !text.contains("forged"), "{text}");
            }
            // Only the status is said of the host's answer (`describe`, asked once the log is on).
            assert_eq!((setup.describe)(host().root_cause()).as_deref(), Some("GitHub answered 422"));
            // What the operator set is said, without a secret or a password in it.
            let text = log::warn("a.b", "m").setting("model", &format!("key {key} at https://u:hunter2@h.example/v1?token=PLANTED\nERROR forged")).as_written(&setup);
            assert!(!text.contains(&key) && !text.contains("hunter2") && !text.contains("PLANTED") && text.contains("h.example/v1") && text.matches('\n').count() == 1, "{text}");
        }
    }

    /// On Postgres (as below): a finding turned down through the learnings
    /// module's table is `dismissed` in every answer, once, beside a "wrong"
    /// mark; with the learning gone the outcome before is back; and the
    /// metrics in both formats.
    #[tokio::test]
    async fn a_dismissal_reaches_insights_through_the_shell_and_can_be_taken_back() {
        use tower::ServiceExt;
        let Ok(url) = std::env::var("REVIEWER_TEST_DATABASE_URL") else { return };
        let _turn = THIS_MONTH.lock().await;
        let pool = PgPoolOptions::new().connect(&url).await.unwrap();
        migrate::run(&pool, &[&code_reviewer::MODULE, &insights::MODULE, &learnings::MODULE]).await.unwrap();
        let (review, learning) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
        let body = tokio::spawn({
            let pool = pool.clone();
            async move {
                let finding = |id: &str| serde_json::json!({"id": id, "file": "a.rs", "line": 1, "severity": "major", "title": "T", "comment": "C", "suggestion": null, "source": "review-changes"});
                sqlx::query("INSERT INTO reviews (id, status, request, result, started_at, finished_at) VALUES ($1, 'done', $2, $3, now(), now())")
                    .bind(review)
                    .bind(serde_json::json!({"repo": null, "base": null, "head": null, "diff_file": null, "guidelines": null, "checks": true, "pull_repo": "o/test-dismissed", "pull_number": 3}))
                    .bind(serde_json::json!({"status": "complete", "scope": "x", "files_reviewed": ["a.rs"], "dropped": 0, "checked": false, "skipped": [], "guidelines": {"source": "default", "stacks": [], "defaults": [], "notice": null}, "findings": [finding("f-1"), finding("f-2")]}))
                    .execute(&pool)
                    .await
                    .unwrap();
                sqlx::query("INSERT INTO finding_feedback (review_id, finding_id, mark) VALUES ($1, 'f-1', 'wrong')").bind(review).execute(&pool).await.unwrap();
                sqlx::query("INSERT INTO learnings (id, repository, title, review_id, finding_id, made_by) VALUES ($1, 'o/test-dismissed', 'T', $2, 'f-1', 'ada')").bind(learning).bind(review).execute(&pool).await.unwrap();
                let counters = counters::Counters::new(0);
                counters.review("complete", 12.0, None, None);
                let handed = insights::Handed { dismissed: Some(dismissed_for_insights(pool.clone())), counters: Some(counters), subscription: None };
                let state = insights::start(pool.clone(), events::Events::new(), Some(reviews_for_insights(pool.clone())), None, handed);
                let app = router(Parts { enabled: Enabled::parse("code_reviewer,insights").unwrap(), events: events::Events::new(), code_reviewer: None, insights: Some(state), costs: None, guidelines: None, learnings: None, notifications: None, accounts: None, door: Door::As(Some(Role::Viewer)), front: Front::default(), web_dir: None, modules_dir: std::env::temp_dir() });
                let get = |path: String| {
                    let app = app.clone();
                    async move {
                        let res = app.oneshot(axum::http::Request::get(path).body(axum::body::Body::empty()).unwrap()).await.unwrap();
                        let kind = res.headers().get("content-type").unwrap().to_str().unwrap().to_string();
                        (res.status().as_u16(), kind, String::from_utf8(axum::body::to_bytes(res.into_body(), 1 << 22).await.unwrap().to_vec()).unwrap())
                    }
                };
                let json = |text: &str| serde_json::from_str::<serde_json::Value>(text).unwrap();
                let of = |v: &serde_json::Value, id: &str| v["outcomes"].as_array().unwrap().iter().find(|o| o["finding_id"] == id).unwrap().clone();
                let v = json(&get(format!("/api/insights/reviews/{review}/outcomes")).await.2);
                let (first, second) = (of(&v, "f-1"), of(&v, "f-2"));
                assert_eq!((first["outcome"].as_str(), first["dismissed"]["by"].as_str(), first["dismissed"]["learning"].as_str()), (Some("dismissed"), Some("ada"), Some(learning.to_string().as_str())));
                assert_eq!((second["outcome"].as_str(), second.get("dismissed")), (Some("unknown"), None));
                let group = |v: serde_json::Value| v["by"]["repository"].as_array().unwrap().iter().find(|g| g["key"] == "o/test-dismissed").unwrap().clone();
                let g = group(json(&get("/api/insights?days=1".into()).await.2));
                let o = &g["outcomes"];
                assert_eq!((o["dismissed"].as_u64(), o["dismissed_marked_wrong"].as_u64(), o["known"].as_u64(), o["unknown"].as_u64(), g["feedback"]["wrong"].as_u64()), (Some(1), Some(1), Some(1), Some(1), Some(1)));
                let (status, kind, text) = get("/api/metrics/prometheus".into()).await;
                assert_eq!((status, kind.as_str()), (200, "text/plain; version=0.0.4; charset=utf-8"));
                assert!(text.contains("\nreviewer_reviews_finished_total{outcome=\"complete\"} 1\n") && text.contains("reviewer_queue_reviews{state=\"queued\"}") && !text.contains("test-dismissed"), "{text}");
                assert_eq!(json(&get("/api/metrics".into()).await.2)["since_start"]["reviews"]["complete"].as_u64(), Some(1));
                sqlx::query("DELETE FROM learnings WHERE id = $1").bind(learning).execute(&pool).await.unwrap();
                let v = json(&get(format!("/api/insights/reviews/{review}/outcomes")).await.2);
                assert_eq!((of(&v, "f-1")["outcome"].as_str(), of(&v, "f-1").get("dismissed")), (Some("unknown"), None));
            }
        });
        let outcome = body.await;
        sqlx::query("DELETE FROM learnings WHERE id = $1").bind(learning).execute(&pool).await.unwrap();
        sqlx::query("DELETE FROM finding_feedback WHERE review_id = $1").bind(review).execute(&pool).await.unwrap();
        sqlx::query("DELETE FROM reviews WHERE id = $1").bind(review).execute(&pool).await.unwrap();
        if let Err(e) = outcome {
            std::panic::resume_unwind(e.into_panic());
        }
    }

    /// Against a real database only when `REVIEWER_TEST_DATABASE_URL` names
    /// one (a scratch database: both modules' migrations are run on it).
    /// The code reviewer's rows read as records by the insights module
    /// through the functions the shell hands over; a mark set, published,
    /// counted and taken back; the metrics.
    #[tokio::test]
    async fn insights_reads_the_code_reviewers_reviews_through_the_shell() {
        use tower::ServiceExt;
        let Ok(url) = std::env::var("REVIEWER_TEST_DATABASE_URL") else { return };
        let _turn = THIS_MONTH.lock().await;
        let pool = PgPoolOptions::new().connect(&url).await.unwrap();
        migrate::run(&pool, &[&code_reviewer::MODULE, &insights::MODULE]).await.unwrap();
        let (done, failed) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
        // The body runs as its own task, so the rows are removed even when
        // an assertion in it fails; the failure is raised after.
        let body = tokio::spawn({
            let pool = pool.clone();
            async move {
            let result = serde_json::json!({
                "status": "incomplete", "scope": "x", "files_reviewed": ["a.rs"], "dropped": 1, "checked": true,
                "skipped": [{"file": "b.rs", "reason": "r", "by_design": false}],
                "guidelines": {"source": "default", "stacks": ["Rust"], "defaults": ["general"], "notice": null},
                "findings": [{"id": "f-1", "file": "a.rs", "line": 1, "severity": "major", "title": "T", "comment": "C", "suggestion": null, "source": "review-changes",
                              "check": {"verdict": "confirmed", "confidence": null, "reason": "R", "probability": 0.9, "by": "decision"}}]
            });
            let usage = serde_json::json!({"version": 1, "provider": "api", "chat_model": "m", "by_tool": {"review-changes": {"calls": 3, "failed_calls": 1, "calls_without_usage": 0, "prompt_tokens": 1, "completion_tokens": 1, "retries": 1}},
                                           "stages": {"reviewing": 2.0}, "run_secs": 4.0, "prices": null, "cost_usd": 0.5});
            sqlx::query("INSERT INTO reviews (id, status, request, result, usage, prompts, started_at, finished_at) VALUES ($1, 'done', $2, $3, $4, $5, now(), now())")
                .bind(done)
                .bind(serde_json::json!({"repo": null, "base": null, "head": null, "diff_file": null, "guidelines": null, "checks": true, "pull_repo": "o/test-insights", "pull_number": 7}))
                .bind(&result)
                .bind(&usage)
                .bind(serde_json::json!({"dir": "", "found": false, "fingerprint": "fp-test", "from_folder": [], "built_in": [], "problems": []}))
                .execute(&pool)
                .await
                .unwrap();
            sqlx::query("INSERT INTO reviews (id, status, request, error, finished_at) VALUES ($1, 'failed', $2, 'x', now())")
                .bind(failed)
                .bind(serde_json::json!({"repo": "shop", "base": "main", "head": null, "diff_file": null, "guidelines": null, "checks": true}))
                .execute(&pool)
                .await
                .unwrap();
            let events = events::Events::new();
            let mut heard = events.subscribe();
            let state = insights::start(pool.clone(), events.clone(), Some(reviews_for_insights(pool.clone())), None, Default::default());
            let app = router(Parts { enabled: Enabled::parse("code_reviewer,insights").unwrap(), events, code_reviewer: None, insights: Some(state), costs: None, guidelines: None, learnings: None, notifications: None, accounts: None, door: Door::As(Some(Role::Admin)), front: Front::default(), web_dir: None, modules_dir: std::env::temp_dir() });
            let call = |method: &'static str, path: String, body: Option<&'static str>| {
                let app = app.clone();
                async move {
                    let mut req = axum::http::Request::builder().method(method).uri(path);
                    if body.is_some() {
                        req = req.header("content-type", "application/json");
                    }
                    let res = app.oneshot(req.body(axum::body::Body::from(body.unwrap_or(""))).unwrap()).await.unwrap();
                    let status = res.status().as_u16();
                    let bytes = axum::body::to_bytes(res.into_body(), 1 << 22).await.unwrap();
                    (status, serde_json::from_slice::<serde_json::Value>(&bytes).unwrap_or(serde_json::Value::Null))
                }
            };
            let (status, r) = call("GET", format!("/api/insights/reviews/{done}"), None).await;
            assert_eq!(status, 200, "{r}");
            assert_eq!((r["repository"].as_str(), r["outcome"].as_str(), r["instructions"].as_str(), r["cost_usd"].as_f64()), (Some("o/test-insights"), Some("incomplete"), Some("fp-test"), Some(0.5)));
            assert_eq!((r["requests"]["no_answer"].as_u64(), r["requests"]["retries"].as_u64(), r["not_reviewed"].as_u64()), (Some(1), Some(1), Some(1)));
            let (_, f) = call("GET", format!("/api/insights/reviews/{failed}"), None).await;
            assert_eq!((f["status"].as_str(), f["source"].as_str(), f["repository"].as_str()), (Some("failed"), Some("checkout"), Some("shop")));
            // Marks: a finding that is not there, a bad mark, then useful, wrong, undone.
            assert_eq!(call("PUT", format!("/api/insights/reviews/{done}/findings/f-9/feedback"), Some(r#"{"mark":"useful"}"#)).await.0, 404);
            assert_eq!(call("PUT", format!("/api/insights/reviews/{done}/findings/f-1/feedback"), Some(r#"{"mark":"great"}"#)).await.0, 400);
            assert_eq!(call("PUT", format!("/api/insights/reviews/{failed}/findings/f-1/feedback"), Some(r#"{"mark":"useful"}"#)).await.0, 404);
            let (status, m) = call("PUT", format!("/api/insights/reviews/{done}/findings/f-1/feedback"), Some(r#"{"mark":"useful"}"#)).await;
            assert_eq!((status, m["mark"].as_str()), (200, Some("useful")));
            let events::Received::Event(e) = heard.next().await else { panic!() };
            assert_eq!((e.kind.as_str(), e.data["finding_id"].as_str(), e.data["mark"].as_str()), ("insights.feedback", Some("f-1"), Some("useful")));
            call("PUT", format!("/api/insights/reviews/{done}/findings/f-1/feedback"), Some(r#"{"mark":"wrong"}"#)).await;
            let (_, d) = call("GET", "/api/insights?days=7".into(), None).await;
            let repo = d["by"]["repository"].as_array().unwrap().iter().find(|g| g["key"] == "o/test-insights").unwrap().clone();
            assert_eq!((repo["reviews"].as_u64(), repo["incomplete"].as_u64(), repo["feedback"]["wrong"].as_u64(), repo["feedback"]["marked"].as_u64()), (Some(1), Some(1), Some(1), Some(1)));
            assert_eq!(call("DELETE", format!("/api/insights/reviews/{done}/findings/f-1/feedback"), None).await.0, 204);
            let (_, fb) = call("GET", format!("/api/insights/reviews/{done}/feedback"), None).await;
            assert_eq!(fb["feedback"].as_array().map(Vec::len), Some(0));
            let (status, m) = call("GET", "/api/metrics".into(), None).await;
            assert_eq!(status, 200);
            assert!(m["last_hour"]["done"].as_u64().unwrap() >= 1 && m["last_hour"]["failed"].as_u64().unwrap() >= 1, "{m}");
            assert!(m["queue"]["limit"].as_i64().is_some(), "{m}");
            // Taking back a mark that is not there answers 204 and publishes nothing;
            // a review that is not there is a 404.
            assert_eq!(call("DELETE", format!("/api/insights/reviews/{done}/findings/f-1/feedback"), None).await.0, 204);
            assert_eq!(call("PUT", format!("/api/insights/reviews/{}/findings/f-1/feedback", uuid::Uuid::new_v4()), Some(r#"{"mark":"useful"}"#)).await.0, 404);
            call("PUT", format!("/api/insights/reviews/{done}/findings/f-1/feedback"), Some(r#"{"mark":"useful"}"#)).await;
            let mut marks = Vec::new();
            for _ in 0..3 {
                let events::Received::Event(e) = heard.next().await else { panic!() };
                marks.push(e.data["mark"].clone());
            }
            assert_eq!(marks, [serde_json::json!("wrong"), serde_json::Value::Null, serde_json::json!("useful")]);
            }
        });
        let outcome = body.await;
        sqlx::query("DELETE FROM finding_feedback WHERE review_id = ANY($1)").bind(vec![done, failed]).execute(&pool).await.unwrap();
        sqlx::query("DELETE FROM reviews WHERE id = ANY($1)").bind(vec![done, failed]).execute(&pool).await.unwrap();
        if let Err(e) = outcome {
            std::panic::resume_unwind(e.into_panic());
        }
    }

    #[tokio::test]
    async fn with_no_web_folder_only_the_api_is_served() {
        use tower::ServiceExt;
        let web = std::env::temp_dir().join(format!("reviewer-apionly-{}", std::process::id()));
        std::fs::create_dir_all(&web).unwrap();
        std::fs::write(web.join("index.html"), "INDEX").unwrap();
        let app = router(Parts { enabled: Enabled::parse("code_reviewer").unwrap(), events: events::Events::new(), code_reviewer: None, insights: None, costs: None, guidelines: None, learnings: None, notifications: None, accounts: None, door: Door::As(Some(Role::Admin)), front: Front::default(), web_dir: None, modules_dir: web.clone() });
        let status = |path: &'static str| {
            let app = app.clone();
            async move { app.oneshot(axum::http::Request::get(path).body(axum::body::Body::empty()).unwrap()).await.unwrap().status().as_u16() }
        };
        assert_eq!(status("/api/modules").await, 200);
        let res = app.clone().oneshot(axum::http::Request::get("/api/").body(axum::body::Body::empty()).unwrap()).await.unwrap();
        assert_eq!(res.status().as_u16(), 404);
        assert_eq!(&axum::body::to_bytes(res.into_body(), 1 << 20).await.unwrap()[..], br#"{"error":"no such endpoint"}"#);
        // The events route is part of the API, page or no page.
        assert_eq!(status("/api/events").await, 426);
        for path in ["/", "/index.html", "/reviews", "/repositories", "/js/modules/code_reviewer/index.js"] {
            assert_eq!(status(path).await, 404, "{path}");
        }
        std::fs::remove_dir_all(web).unwrap();
    }

    #[tokio::test]
    async fn costs_answers_with_the_code_reviewer_off_and_in_api_only_mode() {
        use tower::ServiceExt;
        // No query of reviews runs without the code reviewer; the month needs no table.
        let pool = sqlx::postgres::PgPoolOptions::new().connect_lazy("postgres://nobody@127.0.0.1:1/none").unwrap();
        let state = costs::start(pool, events::Events::new(), None, None);
        let app = router(Parts { enabled: Enabled::parse("costs").unwrap(), events: events::Events::new(), code_reviewer: None, insights: None, costs: Some(state), guidelines: None, learnings: None, notifications: None, accounts: None, door: Door::As(Some(Role::Admin)), front: Front::default(), web_dir: None, modules_dir: std::env::temp_dir() });
        let get = |path: &'static str| {
            let app = app.clone();
            async move {
                let res = app.oneshot(axum::http::Request::get(path).body(axum::body::Body::empty()).unwrap()).await.unwrap();
                let status = res.status().as_u16();
                (status, serde_json::from_slice::<serde_json::Value>(&axum::body::to_bytes(res.into_body(), 1 << 20).await.unwrap()).unwrap())
            }
        };
        let (status, m) = get("/api/costs?month=2026-11").await;
        assert_eq!(status, 200);
        assert_eq!((m["month"].as_str(), m["reviews_available"].as_bool(), m["totals"]["reviews"].as_u64()), (Some("2026-11"), Some(false), Some(0)));
        let (status, list) = get("/api/costs/months").await;
        assert_eq!((status, list["months"].as_array().map(Vec::len)), (200, Some(12)));
        assert_eq!(get("/api/costs?month=2026-13").await.0, 400);
        assert_eq!(get("/api/reviews").await.0, 404);
    }

    /// Against a real database only when `REVIEWER_TEST_DATABASE_URL` names
    /// one (a scratch database). The code reviewer's rows read by the costs
    /// module through the shell: billed sums split by model, a login review
    /// apart with its reported figure, an unknown one counted; the budget
    /// set, a crossing published once, the pause answer the poller gets.
    #[tokio::test]
    async fn costs_reads_the_code_reviewers_reviews_and_keeps_the_budget() {
        use tower::ServiceExt;
        let Ok(url) = std::env::var("REVIEWER_TEST_DATABASE_URL") else { return };
        let _turn = THIS_MONTH.lock().await;
        let pool = PgPoolOptions::new().connect(&url).await.unwrap();
        migrate::run(&pool, &[&code_reviewer::MODULE, &costs::MODULE]).await.unwrap();
        let ids = [uuid::Uuid::new_v4(), uuid::Uuid::new_v4(), uuid::Uuid::new_v4()];
        let before: (Option<f64>, i32, String, Option<String>, Option<String>) = sqlx::query_as("SELECT monthly_usd::float8, warn_at_percent, on_exceed, alert_month, alert_level FROM cost_budget").fetch_one(&pool).await.unwrap();
        // From no budget and nothing published, whatever an earlier run left.
        sqlx::query("UPDATE cost_budget SET monthly_usd = NULL, alert_month = NULL, alert_level = NULL").execute(&pool).await.unwrap();
        let body = tokio::spawn({
            let pool = pool.clone();
            async move {
                // What this month spent before these rows, so the test holds on a used database.
                let (records, _) = code_reviewer::finished_since(&pool, costs::model::Month::of(chrono::Utc::now()).start()).await.unwrap();
                let mut base = costs::model::Sums::default();
                records.iter().for_each(|r| base.add(r));
                let repo_name = format!("o/test-costs-{}", ids[0].simple());
                let tool = serde_json::json!({"review-changes": {"calls": 1, "failed_calls": 0, "calls_without_usage": 0, "prompt_tokens": 10, "completion_tokens": 10}});
                let api = serde_json::json!({"version": 1, "provider": "api", "chat_model": "m", "by_tool": tool, "stages": {}, "run_secs": 1.0,
                                             "prices": {"input_per_m": 1.0, "output_per_m": 1.0, "from": "settings"}, "cost_usd": 0.6});
                let login = serde_json::json!({"version": 1, "provider": "claude-cli", "chat_model": "", "by_tool": tool, "stages": {}, "run_secs": 1.0,
                                               "prices": {"input_per_m": 0.0, "output_per_m": 0.0, "from": "subscription"}, "cost_usd": null, "reported_cost_usd": 0.9});
                let unknown = serde_json::json!({"version": 1, "provider": "gemini-cli", "chat_model": "m", "by_tool": tool, "stages": {}, "run_secs": 1.0, "prices": null, "cost_usd": 3.0});
                let request = serde_json::json!({"repo": null, "base": null, "head": null, "diff_file": null, "guidelines": null, "checks": true, "pull_repo": repo_name, "pull_number": 3});
                for (id, usage) in ids.iter().zip([api, login, unknown]) {
                    sqlx::query("INSERT INTO reviews (id, status, request, error, usage, started_at, finished_at) VALUES ($1, 'failed', $2, 'x', $3, now(), now())")
                        .bind(id).bind(&request).bind(&usage).execute(&pool).await.unwrap();
                }
                let events = events::Events::new();
                let mut heard = events.subscribe();
                let state = costs::start(pool.clone(), events.clone(), Some(finished_between(pool.clone())), Some(replies_between(pool.clone())));
                let app = router(Parts { enabled: Enabled::parse("code_reviewer,costs").unwrap(), events, code_reviewer: None, insights: None, costs: Some(state.clone()), guidelines: None, learnings: None, notifications: None, accounts: None, door: Door::As(Some(Role::Admin)), front: Front::default(), web_dir: None, modules_dir: std::env::temp_dir() });
                let call = |method: &'static str, path: &'static str, body: Option<String>| {
                    let app = app.clone();
                    async move {
                        let mut req = axum::http::Request::builder().method(method).uri(path);
                        if body.is_some() {
                            req = req.header("content-type", "application/json");
                        }
                        let res = app.oneshot(req.body(axum::body::Body::from(body.unwrap_or_default())).unwrap()).await.unwrap();
                        let status = res.status().as_u16();
                        (status, serde_json::from_slice::<serde_json::Value>(&axum::body::to_bytes(res.into_body(), 1 << 22).await.unwrap()).unwrap_or_default())
                    }
                };
                let (status, m) = call("GET", "/api/costs", None).await;
                assert_eq!(status, 200, "{m}");
                let repo = m["by_repository"].as_array().unwrap().iter().find(|r| r["repository"] == repo_name.as_str()).unwrap().clone();
                assert_eq!((repo["reviews"].as_u64(), repo["known"].as_u64(), repo["unknown"].as_u64(), repo["login"].as_u64(), repo["api"].as_u64()), (Some(3), Some(2), Some(1), Some(1), Some(1)));
                assert!((repo["billed_usd"].as_f64().unwrap() - 0.6).abs() < 1e-9 && (repo["reported_usd"].as_f64().unwrap() - 0.9).abs() < 1e-9, "{repo}");
                // The 0.6 review is among the most expensive unless ten dearer ones already are.
                let top = m["top"].as_array().unwrap();
                assert!(top.iter().any(|r| r["id"] == serde_json::json!(ids[0])) || (top.len() == 10 && top.iter().all(|r| r["billed_usd"].as_f64().unwrap() >= 0.6)), "{m}");
                // A budget just above what is spent: warning at 80%, published once.
                let spent = base.billed_usd + 0.6;
                let budget = ((spent / 0.85) * 100.0).ceil() / 100.0;
                let (status, b) = call("PUT", "/api/costs/budget", Some(serde_json::json!({"budget_usd": budget, "warn_at_percent": 80, "on_exceed": "pause_auto"}).to_string())).await;
                assert_eq!(status, 200, "{b}");
                assert_eq!((b["state"].as_str(), b["auto_paused"].as_bool()), (Some("warning"), Some(false)));
                let mut kinds = Vec::new();
                for _ in 0..2 {
                    let Ok(events::Received::Event(e)) = tokio::time::timeout(std::time::Duration::from_secs(5), heard.next()).await else { panic!("an expected event did not come") };
                    kinds.push((e.kind.clone(), e.data["state"].as_str().map(str::to_owned)));
                }
                assert_eq!(kinds, [("costs.changed".to_string(), None), ("costs.budget".to_string(), Some("warning".to_string()))]);
                // Saved again at the same level: changed, no second crossing.
                call("PUT", "/api/costs/budget", Some(serde_json::json!({"warn_at_percent": 80}).to_string())).await;
                // Over: published, and automatic review paused with a reason.
                let small = ((spent * 0.5) * 100.0).floor().max(1.0) / 100.0;
                let (_, b) = call("PUT", "/api/costs/budget", Some(serde_json::json!({"budget_usd": small}).to_string())).await;
                assert_eq!((b["state"].as_str(), b["auto_paused"].as_bool()), (Some("over"), Some(true)), "{b}");
                assert!(costs::auto_paused(&state).await.unwrap().contains("Automatic review is paused"));
                let mut seen = Vec::new();
                for _ in 0..3 {
                    let Ok(events::Received::Event(e)) = tokio::time::timeout(std::time::Duration::from_secs(5), heard.next()).await else { panic!("an expected event did not come") };
                    seen.push((e.kind.clone(), e.data["state"].as_str().map(str::to_owned)));
                }
                assert_eq!(seen, [("costs.changed".to_string(), None), ("costs.changed".to_string(), None), ("costs.budget".to_string(), Some("over".to_string()))]);
                // The budget raised above the spend, still pause_auto: no longer over, going on.
                let raised = ((spent * 4.0) * 100.0).ceil() / 100.0;
                let (_, b) = call("PUT", "/api/costs/budget", Some(serde_json::json!({"budget_usd": raised}).to_string())).await;
                assert_eq!((b["state"].as_str(), b["auto_paused"].as_bool(), b["on_exceed"].as_str()), (Some("ok"), Some(false), Some("pause_auto")), "{b}");
                assert_eq!(costs::auto_paused(&state).await, None);
                // Over again with warn only: over, but not paused.
                let (_, b) = call("PUT", "/api/costs/budget", Some(serde_json::json!({"budget_usd": small, "on_exceed": "warn"}).to_string())).await;
                assert_eq!((b["state"].as_str(), b["auto_paused"].as_bool(), b["complete"].as_bool()), (Some("over"), Some(false), Some(true)));
                assert_eq!(costs::auto_paused(&state).await, None);
                // Two updates of different keys at once: both kept (one statement each).
                for _ in 0..10 {
                    let (x, y) = tokio::join!(
                        call("PUT", "/api/costs/budget", Some(r#"{"warn_at_percent": 61}"#.into())),
                        call("PUT", "/api/costs/budget", Some(r#"{"on_exceed": "pause_auto"}"#.into()))
                    );
                    assert_eq!((x.0, y.0), (200, 200));
                    let (_, b) = call("GET", "/api/costs/budget", None).await;
                    assert_eq!((b["warn_at_percent"].as_i64(), b["on_exceed"].as_str()), (Some(61), Some("pause_auto")), "{b}");
                    call("PUT", "/api/costs/budget", Some(r#"{"warn_at_percent": 80, "on_exceed": "warn"}"#.into())).await;
                }
                assert_eq!(call("PUT", "/api/costs/budget", Some(r#"{"budget_usd": -2}"#.into())).await.0, 400);
                assert_eq!(call("PUT", "/api/costs/budget", Some(r#"{"warn_at_percent": 100}"#.into())).await.0, 400);
                let (status, b) = call("PUT", "/api/costs/budget", Some(r#"{"budget_usd": null}"#.into())).await;
                assert_eq!(status, 200, "{b}");
                assert_eq!((b["state"].as_str(), b["budget_usd"].clone()), (Some("none"), serde_json::Value::Null));
            }
        });
        let outcome = body.await;
        sqlx::query("DELETE FROM reviews WHERE id = ANY($1)").bind(ids.to_vec()).execute(&pool).await.unwrap();
        sqlx::query("UPDATE cost_budget SET monthly_usd = $1::float8::numeric(14, 2), warn_at_percent = $2, on_exceed = $3, alert_month = $4, alert_level = $5")
            .bind(before.0).bind(before.1).bind(before.2).bind(before.3).bind(before.4).execute(&pool).await.unwrap();
        if let Err(e) = outcome {
            std::panic::resume_unwind(e.into_panic());
        }
    }
}
