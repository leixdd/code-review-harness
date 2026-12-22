//! The guidelines module: the review guidelines kept on the server, edited
//! in the page (decision 0031). For each default file (`general`, `owasp`,
//! one per stack) the owner can save an override that replaces that file's
//! text for reviews started afterwards, and go back to the file; for a
//! connected repository, guidelines used when it has no
//! `.reviewer/guidelines.md` of its own. A preview shows what the reviewer
//! will be told for chosen stacks (and repository), built by the run's own
//! code (`pipeline::preview`), with no model call.
//!
//! Routes (under `/api`): `GET /guidelines`,
//! `GET|PUT|DELETE /guidelines/defaults/{name}`,
//! `GET|PUT|DELETE /guidelines/repositories/{owner}/{name}`,
//! `GET /guidelines/preview?stacks=&repository=`. The whole API is in
//! docs/api.md. Tables: `guideline_defaults`, `guideline_repositories`
//! (migrations 4000-4999). Page: `/guidelines`.
//!
//! It offers the run its stored texts as a `config::guidelines::Store`
//! (`store`), which the shell puts in the pipeline's `Config`: a run reads
//! it once, when it starts, and records what it used. It imports no other
//! module; the connected repositories come from the shell (`Connected`).
//! A change is published as `guidelines.changed` `{scope, name,
//! overridden}`, never the text.

mod api;
mod db;
pub mod model;

use crate::config::guidelines::{Overrides, Store};
use crate::pipeline::Config;
use crate::server::access::{Log, Role, Route};
use crate::server::events::Events;
use crate::server::module::Module;
use crate::shared::types::Material;
use axum::routing::get;
use axum::Router;
use sqlx::migrate::Migrator;
use sqlx::PgPool;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use tokio::runtime::Handle;

/// What the shell needs to switch the module on.
pub static MODULE: Module = Module {
    id: "guidelines",
    material: Material::Code,
    order: 4,
    name: "Guidelines",
    pages: &["/guidelines", "/guidelines/{*rest}"],
    routes: ROUTES,
    migrations: &MIGRATIONS,
    bridges: &[],
};

/// What each route needs, and its name in the audit log.
const ROUTES: &[Route] = &[
    Route::get("/guidelines", Role::Viewer),
    Route::get("/guidelines/preview", Role::Viewer),
    Route::get("/guidelines/defaults/{name}", Role::Viewer),
    Route::put("/guidelines/defaults/{name}", Role::Admin, Log::As("guidelines.changed")),
    Route::delete("/guidelines/defaults/{name}", Role::Admin, Log::As("guidelines.removed")),
    Route::get("/guidelines/repositories/{owner}/{name}", Role::Viewer),
    Route::put("/guidelines/repositories/{owner}/{name}", Role::Admin, Log::As("guidelines.changed")),
    Route::delete("/guidelines/repositories/{owner}/{name}", Role::Admin, Log::As("guidelines.removed")),
];

/// Its tables: `migrations/*.sql`, versions 4000-4999.
static MIGRATIONS: Migrator = sqlx::migrate!("src/modules/guidelines/migrations");

/// A future the handed functions answer with.
pub type Answer<T> = Pin<Box<dyn Future<Output = anyhow::Result<T>> + Send>>;

/// A connected repository, as much of it as this module needs.
#[derive(Debug, Clone)]
pub struct Repository {
    /// `owner/name`.
    pub full_name: String,
    /// Its rule "Offer one-click fixes": with it, a request asks for them.
    pub one_click_fixes: bool,
}

/// The connected repositories, handed over by the shell when the module
/// that connects them is on.
pub type Connected = Arc<dyn Fn() -> Answer<Vec<Repository>> + Send + Sync>;

/// The module's own state.
pub struct GuidelinesState {
    pub pool: PgPool,
    pub events: Events,
    /// The server's settings with this module's store in them: the preview
    /// is built exactly as a review's requests are.
    pub config: Config,
    /// `None` when no module that connects repositories is on.
    pub connected: Option<Connected>,
}

/// The stored guidelines as a run reads them: from the run's own blocking
/// thread, through the runtime's handle (as the code reviewer's symbol
/// cache does). Never call it from an async task.
pub struct PgStore {
    pool: PgPool,
    handle: Handle,
}

impl std::fmt::Debug for PgStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PgStore")
    }
}

impl Store for PgStore {
    fn read(&self, repository: Option<&str>) -> anyhow::Result<Overrides> {
        self.handle.block_on(async {
            let defaults = db::defaults(&self.pool).await?.into_iter().map(|s| (s.key, s.text)).collect();
            let repository = match repository {
                Some(r) => db::repository_one(&self.pool, r).await?.map(|s| s.text),
                None => None,
            };
            Ok(Overrides { defaults, repository })
        })
    }
}

/// The store the shell puts in the pipeline's `Config` (call it from the
/// runtime: it keeps the current handle).
pub fn store(pool: PgPool) -> Arc<dyn Store> {
    Arc::new(PgStore { pool, handle: Handle::current() })
}

/// `config` is the server's; the module reads the stored guidelines into
/// its own previews through `store`.
pub fn start(pool: PgPool, events: Events, config: Config, connected: Option<Connected>) -> Arc<GuidelinesState> {
    let mut config = config;
    config.guidelines = Some(store(pool.clone()));
    Arc::new(GuidelinesState { pool, events, config, connected })
}

pub fn router(state: Arc<GuidelinesState>) -> Router {
    Router::new()
        .route("/guidelines", get(api::list))
        .route("/guidelines/preview", get(api::preview))
        .route("/guidelines/defaults/{name}", get(api::default_one).put(api::save_default).delete(api::reset_default))
        .route("/guidelines/repositories/{owner}/{name}", get(api::repository_one).put(api::save_repository).delete(api::remove_repository))
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::access::Actor;
    use tower::ServiceExt;

    fn config() -> Config {
        use crate::pipeline::{ClassifierConfig, ContextSetting};
        use crate::platform::provider::{CliSettings, Provider};
        Config { provider: Provider::Api, cli: CliSettings::default(), llm_url: String::new(), api_key: String::new(), model: "test".into(), input_price: 1.0, output_price: 2.0, prompts_dir: "/nonexistent/prompts".into(), batch_chars: 24_000, github_api_url: "http://127.0.0.1:9".into(), github_token: None, classifier: ClassifierConfig::default(), vuln_sources: vec![], osv_url: "http://127.0.0.1:9".into(), kev_url: "http://127.0.0.1:9".into(), vuln_sources_unreadable: None, check_lines: None, context: ContextSetting::default(), guidelines: None, learnings: None, rules: None, summary: false, ceiling: Default::default(), jobs: Default::default() }
    }

    /// Against a real database only when `REVIEWER_TEST_DATABASE_URL`
    /// names one (a scratch database: this module's migrations are run on
    /// it, and its two tables are emptied before and after). Every route,
    /// the refusals, the event and the store a run reads.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_routes_store_reset_refuse_and_preview_against_a_real_database() {
        let Ok(url) = std::env::var("REVIEWER_TEST_DATABASE_URL") else { return };
        let pool = sqlx::postgres::PgPoolOptions::new().connect(&url).await.unwrap();
        let mut m = Migrator::with_migrations(MIGRATIONS.iter().cloned().collect());
        m.set_ignore_missing(true);
        m.run(&pool).await.unwrap();
        let empty = |pool: PgPool| async move {
            sqlx::query("DELETE FROM guideline_defaults").execute(&pool).await.unwrap();
            sqlx::query("DELETE FROM guideline_repositories").execute(&pool).await.unwrap();
        };
        empty(pool.clone()).await;
        let body = tokio::spawn({
            let pool = pool.clone();
            async move {
                let events = Events::new();
                let mut heard = events.subscribe();
                let connected: Connected = Arc::new(|| Box::pin(async { Ok(vec![Repository { full_name: "Ann/Shop".into(), one_click_fixes: false }]) }));
                let app = router(start(pool.clone(), events, config(), Some(connected))).layer(axum::Extension(Actor::local()));
                let call = |method: &'static str, path: &'static str, body: Option<String>| {
                    let app = app.clone();
                    async move {
                        let mut req = axum::http::Request::builder().method(method).uri(path);
                        if body.is_some() {
                            req = req.header("content-type", "application/json");
                        }
                        let res = app.oneshot(req.body(axum::body::Body::from(body.unwrap_or_default())).unwrap()).await.unwrap();
                        let status = res.status().as_u16();
                        let bytes = axum::body::to_bytes(res.into_body(), 1 << 22).await.unwrap();
                        (status, serde_json::from_slice::<serde_json::Value>(&bytes).unwrap_or(serde_json::Value::Null))
                    }
                };
                let text = |t: &str| Some(serde_json::json!({ "text": t }).to_string());
                let (status, list) = call("GET", "/guidelines", None).await;
                assert_eq!(status, 200);
                assert_eq!(list["defaults"].as_array().unwrap().len(), 7);
                assert_eq!((list["repositories"][0]["repository"].as_str(), list["repositories"][0]["connected"].as_bool(), list["repositories_known"].as_bool()), (Some("Ann/Shop"), Some(true), Some(true)));
                let (_, react) = call("GET", "/guidelines/defaults/react", None).await;
                assert_eq!((react["overridden"].as_bool(), react["differs"].as_bool()), (Some(false), Some(false)));
                assert!(react["built_in"].as_str().unwrap().contains("Hooks called conditionally"));
                // Saved, then read back; the event names the file and whether a stored text is in force, never the text.
                let (status, saved) = call("PUT", "/guidelines/defaults/react", text("- <b>Ours</b>.")).await;
                assert_eq!((status, saved["overridden"].as_bool(), saved["differs"].as_bool(), saved["text"].as_str()), (200, Some(true), Some(true), Some("- <b>Ours</b>.")));
                let crate::server::events::Received::Event(e) = heard.next().await else { panic!() };
                assert_eq!((e.kind.as_str(), e.data.clone()), ("guidelines.changed", serde_json::json!({"scope": "default", "name": "react", "overridden": true})));
                // Refusals, each a sentence.
                let (status, e) = call("PUT", "/guidelines/defaults/owasp", text("<!-- off -->")).await;
                assert_eq!(status, 400);
                assert!(e["error"].as_str().unwrap().starts_with("The OWASP Top 10 guidelines cannot be switched off"));
                let (status, e) = call("PUT", "/guidelines/defaults/rust", text(&"x".repeat(20_001))).await;
                assert_eq!((status, e["error"].as_str()), (400, Some("The text is 20,001 characters long; guidelines may be at most 20,000 characters per file. Shorten it and save again.")));
                assert_eq!(call("PUT", "/guidelines/defaults/cobol", text("x")).await.0, 404);
                // A repository: connected only, spelled as connected.
                let (status, e) = call("PUT", "/guidelines/repositories/eve/other", text("x")).await;
                assert_eq!(status, 404);
                assert!(e["error"].as_str().unwrap().contains("not a connected repository"));
                let (status, r) = call("PUT", "/guidelines/repositories/ann/shop", text("Stored rule.")).await;
                assert_eq!((status, r["repository"].as_str(), r["stored"].as_bool()), (200, Some("Ann/Shop"), Some(true)));
                // What a run reads: the store, from a blocking thread.
                let s = store(pool.clone());
                let read = tokio::task::spawn_blocking(move || (s.read(Some("ann/shop")).unwrap(), s.read(None).unwrap())).await.unwrap();
                assert_eq!(read.0.repository.as_deref(), Some("Stored rule."));
                assert_eq!((read.0.defaults.get("react").map(String::as_str), read.1.repository.clone()), (Some("- <b>Ours</b>."), None));
                // The preview: the override in place, the stored repository text when asked.
                let (status, p) = call("GET", "/guidelines/preview?stacks=react", None).await;
                assert_eq!(status, 200, "{p}");
                assert!(p["user"].as_str().unwrap().contains("React:\n- <b>Ours</b>.") && p["guidelines"]["overridden"] == serde_json::json!(["react"]));
                let (_, p) = call("GET", "/guidelines/preview?stacks=&repository=ann/shop", None).await;
                assert_eq!(p["guidelines"]["source"].as_str(), Some("repository_override"));
                assert!(p["note"].as_str().unwrap().contains(".reviewer/guidelines.md"));
                // As its own rules have it: this one's one-click fixes are off.
                assert!(!p["user"].as_str().unwrap().contains("exact_fix") && p["one_click_fixes"] == false);
                let (_, p) = call("GET", "/guidelines/preview?stacks=", None).await;
                assert!(p["user"].as_str().unwrap().contains("exact_fix") && p["one_click_fixes"] == true);
                assert_eq!(call("GET", "/guidelines/preview?stacks=cobol", None).await.0, 400);
                // The same text as the file's is no override; reset goes back.
                let built = react["built_in"].as_str().unwrap().to_string();
                let (_, same) = call("PUT", "/guidelines/defaults/react", text(&format!("\n{built}\n"))).await;
                assert_eq!(same["overridden"].as_bool(), Some(false));
                call("PUT", "/guidelines/defaults/react", text("- Again.")).await;
                let (status, reset) = call("DELETE", "/guidelines/defaults/react", None).await;
                assert_eq!((status, reset["overridden"].as_bool(), reset["text"].clone()), (200, Some(false), serde_json::Value::Null));
                let (_, gone) = call("DELETE", "/guidelines/repositories/ann/shop", None).await;
                assert_eq!(gone["stored"].as_bool(), Some(false));
                assert_eq!(call("GET", "/guidelines/repositories/ann/..", None).await.0, 404);
                // Which repositories are connected not known: nothing is stored for any.
                let blind = router(start(pool.clone(), Events::new(), config(), None)).layer(axum::Extension(Actor::local()));
                let req = axum::http::Request::put("/guidelines/repositories/ann/shop").header("content-type", "application/json").body(axum::body::Body::from(r#"{"text":"x"}"#)).unwrap();
                assert_eq!(blind.oneshot(req).await.unwrap().status().as_u16(), 409);
                assert!(db::repository_one(&pool, "ann/shop").await.unwrap().is_none());
            }
        });
        let outcome = body.await;
        empty(pool.clone()).await;
        if let Err(e) = outcome {
            std::panic::resume_unwind(e.into_panic());
        }
    }
}
