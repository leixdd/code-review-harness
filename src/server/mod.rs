//! Layer 6, the server shell: startup, the pool, the modules switched on
//! (`MODULES`, `Enabled`) and their migrations, `GET /api/modules`, the
//! routers put together, the page routes. The shell sees every module; a
//! module sees no other. Where one module needs another's function, it
//! declares the plain function it wants and the shell hands it over here
//! when both are on: the insights module gets the code reviewer's records
//! and queue (`insights::Reviews`, built in `reviews_for_insights`).
//!
//! `http`, `module` and `events` (layer 4) are below the modules: every
//! module's handlers answer with `http`, every module describes itself with
//! `module`, and a module publishes what its jobs do to the `events` bus it
//! is handed. `live` (here, layer 6) serves that bus as `GET /api/events`.

pub mod events;
pub mod http;
pub mod live;
pub mod migrate;
pub mod module;
pub mod pages;

use crate::modules::{code_reviewer, guidelines, insights};
use crate::pipeline::Config;
use anyhow::{bail, Context, Result};
use axum::routing::get;
use axum::{Json, Router};
use http::ApiError;
use module::Module;
use sqlx::postgres::PgPoolOptions;
use std::path::PathBuf;
use std::sync::Arc;

/// Every module the server knows, in navigation order.
pub static MODULES: [&Module; 3] = [&code_reviewer::MODULE, &insights::MODULE, &guidelines::MODULE];

/// The default `REVIEWER_MODULES`: all of them.
pub const DEFAULT_MODULES: &str = "code_reviewer,insights,guidelines";

fn known() -> String {
    MODULES.iter().map(|m| m.id).collect::<Vec<_>>().join(", ")
}

/// The modules switched on, from `REVIEWER_MODULES` / `--modules`: a comma
/// list of ids (spaces and case ignored, repeats harmless). An unknown id
/// or an empty list is an error that names the known ones.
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
        Ok(Enabled(MODULES.iter().map(|m| m.id).filter(|id| on.contains(id)).collect()))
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
    /// Served at `/`. It need not exist. `None` (`REVIEWER_WEB_DIR=none`):
    /// only `/api` is served, for a front end deployed on its own.
    pub web_dir: Option<PathBuf>,
    /// Seconds between the code reviewer's looks at repositories with
    /// automatic review on.
    pub poll_secs: u64,
    /// Where the GitHub token in `Config` came from (never the token).
    pub github_source: Option<crate::shared::github::TokenSource>,
    pub modules: Enabled,
    /// The folder that holds the modules' folders: each module's web files
    /// are in `<dir>/<id>/ui/web/`.
    pub modules_dir: PathBuf,
    /// The evaluation set a calibration run reviews (`REVIEWER_EVAL_DIR`).
    pub eval_dir: PathBuf,
}

/// What the router is put together from.
pub struct Parts {
    pub enabled: Enabled,
    /// The bus the modules publish to; `GET /api/events` forwards it.
    pub events: events::Events,
    pub code_reviewer: Option<Arc<code_reviewer::ReviewerState>>,
    pub insights: Option<Arc<insights::InsightsState>>,
    pub guidelines: Option<Arc<guidelines::GuidelinesState>>,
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
    let Parts { enabled, events, code_reviewer, insights, guidelines, web_dir, modules_dir } = parts;
    let mut api = Router::new().route("/modules", get(list_modules).with_state(enabled.clone())).merge(live::router(events));
    if let Some(state) = code_reviewer {
        api = api.merge(code_reviewer::router(state));
    }
    if let Some(state) = insights {
        api = api.merge(insights::router(state));
    }
    if let Some(state) = guidelines {
        api = api.merge(guidelines::router(state));
    }
    let no_such_endpoint = || async { ApiError::new(axum::http::StatusCode::NOT_FOUND, "no such endpoint") };
    // `/api/` itself is not inside the nest: it gets the same answer.
    let app = Router::new().nest("/api", api.fallback(no_such_endpoint)).route("/api/", axum::routing::any(no_such_endpoint));
    let Some(web_dir) = web_dir else { return app };
    let page_paths: Vec<&str> = enabled.modules().flat_map(|m| m.pages.iter().copied()).collect();
    let module_webs: Vec<(&str, PathBuf)> = enabled.modules().map(|m| (m.id, pages::module_web_dir(&modules_dir, m.id))).collect();
    app.merge(pages::app_routes(&web_dir, &page_paths, &module_webs))
}

pub async fn serve(settings: Settings, config: Config) -> Result<()> {
    let pool = PgPoolOptions::new()
        .max_connections(24)
        .connect(&settings.database_url)
        .await
        .context("connecting to the database")?;
    let enabled = settings.modules.clone();
    eprintln!("Modules on: {}", enabled.names());
    migrate::run(&pool, &enabled.modules().collect::<Vec<_>>()).await.context("running migrations")?;
    let events = events::Events::new();
    // The guidelines the owner keeps on the server reach every run through
    // the pipeline's settings, read when each run starts.
    let mut config = config;
    if enabled.has(guidelines::MODULE.id) {
        config.guidelines = Some(guidelines::store(pool.clone()));
    }
    let guidelines_state = enabled.has(guidelines::MODULE.id).then(|| {
        let connected = enabled.has(code_reviewer::MODULE.id).then(|| connected_for_guidelines(pool.clone()));
        guidelines::start(pool.clone(), events.clone(), config.clone(), connected)
    });
    let code_reviewer = if enabled.has(code_reviewer::MODULE.id) {
        let state = code_reviewer::start(pool.clone(), config, settings.github_source, &settings.data_dir, &settings.repos_dir, settings.poll_secs, events.clone(), &settings.eval_dir).await?;
        Some(state)
    } else {
        None
    };
    let insights = enabled.has(insights::MODULE.id).then(|| insights::start(pool.clone(), events.clone(), code_reviewer.as_ref().map(|_| reviews_for_insights(pool.clone()))));
    let listener = tokio::net::TcpListener::bind(&settings.bind).await.with_context(|| format!("binding {}", settings.bind))?;
    eprintln!("reviewer-server listening on http://{}, checkouts in {}", listener.local_addr()?, settings.repos_dir.display());
    if settings.web_dir.is_none() {
        eprintln!("Serving the API only (REVIEWER_WEB_DIR=none): no page");
    }
    axum::serve(listener, router(Parts { enabled, events, code_reviewer, insights, guidelines: guidelines_state, web_dir: settings.web_dir, modules_dir: settings.modules_dir }))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
            eprintln!("Shutting down; running reviews are requeued at the next start");
        })
        .await?;
    Ok(())
}

/// The code reviewer's connected repositories, as the guidelines module
/// asks for them (handed over only while the code reviewer is on).
fn connected_for_guidelines(pool: sqlx::PgPool) -> guidelines::Connected {
    Arc::new(move || {
        let pool = pool.clone();
        Box::pin(async move { Ok(code_reviewer::connected_repositories(&pool).await?) })
    })
}

/// The code reviewer's records and queue, as the insights module asks for
/// them (handed over only while the code reviewer is on).
fn reviews_for_insights(pool: sqlx::PgPool) -> insights::Reviews {
    let (a, b, c) = (pool.clone(), pool.clone(), pool);
    insights::Reviews {
        finished_since: Arc::new(move |since| {
            let pool = a.clone();
            Box::pin(async move { Ok(code_reviewer::finished_since(&pool, since).await?) })
        }),
        finished_one: Arc::new(move |id| {
            let pool = b.clone();
            Box::pin(async move { Ok(code_reviewer::finished_one(&pool, id).await?) })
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
mod tests {
    use super::*;

    #[test]
    fn the_module_list_is_parsed_plainly() {
        assert_eq!(Enabled::parse(" Code-Reviewer, code_reviewer ").unwrap().names(), "code_reviewer");
        assert!(Enabled::parse("code_reviewer,billing").unwrap_err().to_string().contains("the modules are: code_reviewer, insights, guidelines"));
        assert_eq!(Enabled::parse(DEFAULT_MODULES).unwrap().names(), "code_reviewer, insights, guidelines");
        assert_eq!(Enabled::parse("insights").unwrap().names(), "insights");
        assert!(Enabled::parse(" , ").unwrap_err().to_string().contains("no module is enabled"));
    }

    #[tokio::test]
    async fn a_module_that_is_off_has_no_routes_and_the_list_says_so() {
        use tower::ServiceExt;
        let web = std::env::temp_dir().join(format!("reviewer-shell-{}", std::process::id()));
        // Only the shell's own route exists with no module state.
        let app = router(Parts { enabled: Enabled::parse("code_reviewer").unwrap(), events: events::Events::new(), code_reviewer: None, insights: None, guidelines: None, web_dir: Some(web.clone()), modules_dir: web });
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
        for path in ["/api/reviews", "/api/guidelines", "/api/guidelines/defaults/react", "/api/", "/api/nothing/here"] {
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
        let state = insights::start(pool, events::Events::new(), None);
        let dir = std::env::temp_dir().join(format!("reviewer-insights-{}", std::process::id()));
        let app = router(Parts { enabled: Enabled::parse("insights").unwrap(), events: events::Events::new(), code_reviewer: None, insights: Some(state), guidelines: None, web_dir: None, modules_dir: dir });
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

    /// Against a real database only when `REVIEWER_TEST_DATABASE_URL` names
    /// one (a scratch database: both modules' migrations are run on it).
    /// The code reviewer's rows read as records by the insights module
    /// through the functions the shell hands over; a mark set, published,
    /// counted and taken back; the metrics.
    #[tokio::test]
    async fn insights_reads_the_code_reviewers_reviews_through_the_shell() {
        use tower::ServiceExt;
        let Ok(url) = std::env::var("REVIEWER_TEST_DATABASE_URL") else { return };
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
            let state = insights::start(pool.clone(), events.clone(), Some(reviews_for_insights(pool.clone())));
            let app = router(Parts { enabled: Enabled::parse("code_reviewer,insights").unwrap(), events, code_reviewer: None, insights: Some(state), guidelines: None, web_dir: None, modules_dir: std::env::temp_dir() });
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
        let app = router(Parts { enabled: Enabled::parse("code_reviewer").unwrap(), events: events::Events::new(), code_reviewer: None, insights: None, guidelines: None, web_dir: None, modules_dir: web.clone() });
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
}
