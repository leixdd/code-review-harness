//! Layer 6, the server shell: startup, the pool, the modules switched on
//! (`MODULES`, `Enabled`) and their migrations, `GET /api/modules`, the
//! routers put together, the page routes. The shell sees every module; a
//! module sees no other. Where one module needs another's function, it
//! declares the plain function it wants and the shell hands it over here
//! when both are on (none yet: there is one module).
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

use crate::modules::code_reviewer;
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
pub static MODULES: [&Module; 1] = [&code_reviewer::MODULE];

/// The default `REVIEWER_MODULES`: all of them.
pub const DEFAULT_MODULES: &str = "code_reviewer";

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
    let Parts { enabled, events, code_reviewer, web_dir, modules_dir } = parts;
    let mut api = Router::new().route("/modules", get(list_modules).with_state(enabled.clone())).merge(live::router(events));
    if let Some(state) = code_reviewer {
        api = api.merge(code_reviewer::router(state));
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
    let code_reviewer = if enabled.has(code_reviewer::MODULE.id) {
        let state = code_reviewer::start(pool.clone(), config, settings.github_source, &settings.data_dir, &settings.repos_dir, settings.poll_secs, events.clone(), &settings.eval_dir).await?;
        Some(state)
    } else {
        None
    };
    let listener = tokio::net::TcpListener::bind(&settings.bind).await.with_context(|| format!("binding {}", settings.bind))?;
    eprintln!("reviewer-server listening on http://{}, checkouts in {}", listener.local_addr()?, settings.repos_dir.display());
    if settings.web_dir.is_none() {
        eprintln!("Serving the API only (REVIEWER_WEB_DIR=none): no page");
    }
    axum::serve(listener, router(Parts { enabled, events, code_reviewer, web_dir: settings.web_dir, modules_dir: settings.modules_dir }))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
            eprintln!("Shutting down; running reviews are requeued at the next start");
        })
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_module_list_is_parsed_plainly() {
        assert_eq!(Enabled::parse(" Code-Reviewer, code_reviewer ").unwrap().names(), "code_reviewer");
        assert!(Enabled::parse("code_reviewer,billing").unwrap_err().to_string().contains("the modules are: code_reviewer"));
        assert!(Enabled::parse(" , ").unwrap_err().to_string().contains("no module is enabled"));
    }

    #[tokio::test]
    async fn a_module_that_is_off_has_no_routes_and_the_list_says_so() {
        use tower::ServiceExt;
        let web = std::env::temp_dir().join(format!("reviewer-shell-{}", std::process::id()));
        // Only the shell's own route exists with no module state.
        let app = router(Parts { enabled: Enabled::parse("code_reviewer").unwrap(), events: events::Events::new(), code_reviewer: None, web_dir: Some(web.clone()), modules_dir: web });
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
        for path in ["/api/reviews", "/api/", "/api/nothing/here"] {
            assert_eq!(get(path).await, (404, r#"{"error":"no such endpoint"}"#.to_string()), "{path}");
        }
        // A plain GET of the WebSocket route says so in the API's shape.
        let (status, body) = get("/api/events").await;
        assert_eq!(status, 426);
        assert!(body.starts_with(r#"{"error":"This is a WebSocket"#), "{body}");
    }

    #[tokio::test]
    async fn with_no_web_folder_only_the_api_is_served() {
        use tower::ServiceExt;
        let web = std::env::temp_dir().join(format!("reviewer-apionly-{}", std::process::id()));
        std::fs::create_dir_all(&web).unwrap();
        std::fs::write(web.join("index.html"), "INDEX").unwrap();
        let app = router(Parts { enabled: Enabled::parse("code_reviewer").unwrap(), events: events::Events::new(), code_reviewer: None, web_dir: None, modules_dir: web.clone() });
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
