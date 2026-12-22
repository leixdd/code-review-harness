//! The learnings module: what each repository's team turned down ("we do
//! not flag this here"), so its next reviews hold the same kind of finding
//! back (decision 0035). A learning is made only by a person's explicit
//! act: from a finding of a pull request's review, or typed by hand. It can
//! be limited to some paths, given a reason, switched off, removed; the
//! page shows how often each one held something back and when last.
//!
//! Routes (under `/api`): `GET|POST /learnings`,
//! `GET|PUT|DELETE /learnings/{id}`. The whole API is in docs/api.md.
//! Table: `learnings` (migrations 5000-5999). Pages: `/learnings`,
//! `/learnings/{id}`.
//!
//! It offers the run its table as a `shared::learnings::Store` (`store`),
//! which the shell puts in the pipeline's `Config`; the comparing is the
//! `match_learnings` tool's. It imports no other module: the finding turned
//! down, the connected repositories and what the reviews held back come
//! from the shell (`Reviews`). A change is published as `learnings.changed`
//! `{id, repository, change}`, never a text.

mod api;
mod db;
pub mod model;

use crate::server::access::{Log, Role, Route};
use crate::server::events::Events;
use crate::server::module::Module;
use crate::shared::learnings::{Learning, Store};
use crate::shared::types::{Finding, Material};
use axum::routing::get;
use axum::Router;
use chrono::{DateTime, Utc};
use sqlx::migrate::Migrator;
use sqlx::PgPool;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use tokio::runtime::Handle;
use uuid::Uuid;

/// What the shell needs to switch the module on.
pub static MODULE: Module = Module {
    id: "learnings",
    material: Material::Code,
    order: 5,
    name: "Learnings",
    pages: &["/learnings", "/learnings/{*rest}"],
    routes: ROUTES,
    migrations: &MIGRATIONS,
    bridges: &[],
};

/// Who may call what. Turning a finding down is a reviewer's; typing one by
/// hand, on the same route, is an admin's (`api::add`), as managing them is.
const ROUTES: &[Route] = &[
    Route::get("/learnings", Role::Viewer),
    Route::post("/learnings", Role::Reviewer, Log::As("learning.added")),
    Route::get("/learnings/{id}", Role::Viewer),
    Route::put("/learnings/{id}", Role::Admin, Log::As("learning.changed")),
    Route::delete("/learnings/{id}", Role::Admin, Log::As("learning.removed")),
];

/// Its table: `migrations/*.sql`, versions 5000-5999.
static MIGRATIONS: Migrator = sqlx::migrate!("src/modules/learnings/migrations");

/// A future the handed functions answer with.
pub type Answer<T> = Pin<Box<dyn Future<Output = anyhow::Result<T>> + Send>>;

/// A finding of a finished review, and the pull request's repository.
#[derive(Debug, Clone)]
pub struct Found {
    /// `None`: the review was not of a pull request.
    pub repository: Option<String>,
    /// `None`: the review has no such finding.
    pub finding: Option<Finding>,
}

/// What a learning did in the finished reviews.
#[derive(Debug, Clone, PartialEq)]
pub struct Applied {
    /// The learning's id.
    pub learning: String,
    /// Findings it held back, and critical ones it only labelled.
    pub held_back: i64,
    pub labelled: i64,
    /// When last, and in which review.
    pub last_at: DateTime<Utc>,
    pub last_review: Uuid,
}

/// The code reviewer's facts, as plain functions the shell hands over while
/// it is on.
#[derive(Clone)]
pub struct Reviews {
    /// A finished review's finding by ids; `None`: no such finished review.
    pub finding: Arc<dyn Fn(Uuid, String) -> Answer<Option<Found>> + Send + Sync>,
    /// The connected repositories' full names.
    pub connected: Arc<dyn Fn() -> Answer<Vec<String>> + Send + Sync>,
    /// What the learnings did in the reviews of these repositories.
    pub applied: Arc<dyn Fn(Vec<String>) -> Answer<Vec<Applied>> + Send + Sync>,
}

/// The module's own state.
pub struct LearningsState {
    pub pool: PgPool,
    pub events: Events,
    /// `None` while the code reviewer is off.
    pub reviews: Option<Reviews>,
}

/// A repository's learnings as a run reads them: from the run's own
/// blocking thread, through the runtime's handle. Never call it from an
/// async task.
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
    fn read(&self, repository: &str) -> anyhow::Result<Vec<Learning>> {
        Ok(self.handle.block_on(db::in_force(&self.pool, repository))?.into_iter().map(model::learning).collect())
    }
}

/// The findings of these reviews that people turned down (review, finding,
/// learning, who, when), for the insights module, through the shell.
pub async fn dismissals(pool: &PgPool, reviews: &[Uuid]) -> sqlx::Result<Vec<(Uuid, String, Uuid, Option<String>, DateTime<Utc>)>> {
    db::dismissals(pool, reviews).await
}

/// The store the shell puts in the pipeline's `Config` (call it from the
/// runtime: it keeps the current handle).
pub fn store(pool: PgPool) -> Arc<dyn Store> {
    Arc::new(PgStore { pool, handle: Handle::current() })
}

pub fn start(pool: PgPool, events: Events, reviews: Option<Reviews>) -> Arc<LearningsState> {
    Arc::new(LearningsState { pool, events, reviews })
}

pub fn router(state: Arc<LearningsState>) -> Router {
    Router::new()
        .route("/learnings", get(api::list).post(api::add))
        .route("/learnings/{id}", get(api::one).put(api::change).delete(api::remove))
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::access::Actor;
    use crate::shared::types::Severity;
    use serde_json::{json, Value};
    use tower::ServiceExt;

    fn finding(id: &str, source: &str) -> Finding {
        Finding { id: id.into(), file: "src/a.ts".into(), line: 3, severity: Severity::Minor, title: "Magic <b>number</b>".into(), comment: "Name it.".into(), suggestion: None, source: source.into(), check: None, owasp: None, cwe: Some("CWE-547".into()) }
    }

    /// Against a real database only when `REVIEWER_TEST_DATABASE_URL` names
    /// one (a scratch database: this module's migrations are run on it, and
    /// only the rows made here are removed). Every route, the refusals, the
    /// event and the store a run reads.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_finding_is_dismissed_edited_switched_off_and_removed_against_a_real_database() {
        let Ok(url) = std::env::var("REVIEWER_TEST_DATABASE_URL") else { return };
        let pool = sqlx::postgres::PgPoolOptions::new().connect(&url).await.unwrap();
        let mut m = Migrator::with_migrations(MIGRATIONS.iter().cloned().collect());
        m.set_ignore_missing(true);
        m.run(&pool).await.unwrap();
        let repo = format!("Ann/shop-{}", Uuid::new_v4().simple());
        let (pull, pasted) = (Uuid::new_v4(), Uuid::new_v4());
        let body = tokio::spawn({
            let (pool, repo) = (pool.clone(), repo.clone());
            async move {
                let events = Events::new();
                let mut heard = events.subscribe();
                let (r1, r2) = (repo.clone(), repo.clone());
                let reviews = Reviews {
                    finding: Arc::new(move |id, f| {
                        let repository = (id == pull).then(|| r1.clone());
                        Box::pin(async move {
                            let finding = match f.as_str() {
                                "f-1" => Some(finding("f-1", "review-changes")),
                                "f-2" => Some(finding("f-2", "scan-secrets")),
                                _ => None,
                            };
                            Ok((id == pull || id == pasted).then_some(Found { repository, finding }))
                        })
                    }),
                    connected: Arc::new(move || {
                        let r = r2.clone();
                        Box::pin(async move { Ok(vec![r]) })
                    }),
                    applied: Arc::new(|_| Box::pin(async { Ok(vec![]) })),
                };
                let failing = Reviews { applied: Arc::new(|_| Box::pin(async { anyhow::bail!("no counts") })), ..reviews.clone() };
                let ada = Actor { id: Some(Uuid::nil()), name: "ada".into(), role: Role::Admin };
                let open = router(start(pool.clone(), events, Some(reviews)));
                let app = open.clone().layer(axum::Extension(ada.clone()));
                let call = |method: &'static str, path: String, body: Option<Value>| {
                    let app = app.clone();
                    async move {
                        let mut req = axum::http::Request::builder().method(method).uri(path);
                        if body.is_some() {
                            req = req.header("content-type", "application/json");
                        }
                        let res = app.oneshot(req.body(axum::body::Body::from(body.map(|b| b.to_string()).unwrap_or_default())).unwrap()).await.unwrap();
                        let status = res.status().as_u16();
                        let bytes = axum::body::to_bytes(res.into_body(), 1 << 22).await.unwrap();
                        (status, serde_json::from_slice::<Value>(&bytes).unwrap_or(Value::Null))
                    }
                };
                let add = |b: Value| call("POST", "/learnings".into(), Some(b));
                // From a finding: its text is read on the server, never the request's.
                let (status, l) = add(json!({"review_id": pull, "finding_id": "f-1", "reason": " Fine here. ", "scope": "src/", "title": "ignored"})).await;
                assert_eq!(status, 201, "{l}");
                assert_eq!((l["repository"].as_str(), l["title"].as_str(), l["reason"].as_str(), l["scope"].as_str(), l["cwe"].as_str(), l["enabled"].as_bool()), (Some(repo.as_str()), Some("Magic <b>number</b>"), Some("Fine here."), Some("src/**"), Some("CWE-547"), Some(true)));
                assert_eq!((l["held_back"].as_i64(), l["last_applied_at"].clone(), l["made_by"].as_str()), (Some(0), Value::Null, Some("ada")));
                let id = l["id"].as_str().unwrap().to_string();
                let crate::server::events::Received::Event(e) = heard.next().await else { panic!() };
                assert_eq!((e.kind.as_str(), e.data.clone()), ("learnings.changed", json!({"id": id, "repository": repo, "change": "added"})));
                // Refusals, each a sentence.
                for (body, want, says) in [
                    (json!({"review_id": pull, "finding_id": "f-1"}), 409, "already"),
                    (json!({"review_id": pull, "finding_id": "f-2"}), 400, "never held back"),
                    (json!({"review_id": pull, "finding_id": "f-9"}), 404, "finding"),
                    (json!({"review_id": Uuid::new_v4(), "finding_id": "f-1"}), 404, "review"),
                    (json!({"review_id": pasted, "finding_id": "f-1"}), 400, "pull request"),
                    (json!({"review_id": pull}), 400, "both"),
                    (json!({"repository": repo, "title": " "}), 400, "title"),
                    (json!({"repository": repo, "title": "x", "reason": "r".repeat(501)}), 400, "500"),
                    (json!({"repository": repo, "title": "x", "scope": "../etc"}), 400, "holds a . or .. part"),
                    (json!({"repository": "eve/other", "title": "x"}), 404, "not a connected repository"),
                    (json!({"repository": "nonsense", "title": "x"}), 400, "owner/name"),
                    (json!({"repository": repo, "title": "x", "cwe": "89; drop"}), 400, "CWE"),
                ] {
                    let (status, e) = add(body.clone()).await;
                    assert_eq!(status, want, "{body} {e}");
                    assert!(e["error"].as_str().unwrap().contains(says), "{e}");
                }
                // Another site can send a form's content type without the
                // browser asking first: refused, and nothing is stored.
                for kind in ["text/plain", "application/x-www-form-urlencoded", "multipart/form-data; boundary=x", ""] {
                    let mut req = axum::http::Request::post("/learnings");
                    if !kind.is_empty() {
                        req = req.header("content-type", kind);
                    }
                    let res = app.clone().oneshot(req.body(axum::body::Body::from(json!({"repository": repo, "title": "From elsewhere"}).to_string())).unwrap()).await.unwrap();
                    assert_eq!(res.status().as_u16(), 400, "{kind}");
                }
                // A reviewer turns a finding down but types none.
                let rex = open.layer(axum::Extension(Actor { role: Role::Reviewer, name: "rex".into(), ..ada.clone() }));
                let res = rex.oneshot(axum::http::Request::post("/learnings").header("content-type", "application/json").body(axum::body::Body::from(json!({"repository": repo, "title": "Mine"}).to_string())).unwrap()).await.unwrap();
                assert_eq!(res.status().as_u16(), 403);
                // By hand, in the repository's own spelling.
                let (status, hand) = add(json!({"repository": repo.to_lowercase(), "title": "Missing docs", "cwe": "cwe-1059", "owasp": "A05"})).await;
                assert_eq!((status, hand["repository"].as_str(), hand["cwe"].as_str(), hand["owasp"].as_str(), hand["review_id"].clone()), (201, Some(repo.as_str()), Some("CWE-1059"), Some("A05:2025"), Value::Null));
                // What a run reads: those switched on, whatever the name's case.
                let read = |r: String| {
                    let s = store(pool.clone());
                    tokio::task::spawn_blocking(move || s.read(&r).unwrap())
                };
                let got = read(repo.to_uppercase()).await.unwrap();
                assert_eq!(got.iter().map(|l| l.title.as_str()).collect::<Vec<_>>(), ["Missing docs", "Magic <b>number</b>"]);
                assert_eq!((got[1].id.as_str(), got[1].reason.as_str(), got[1].scope.as_str()), (id.as_str(), "Fine here.", "src/**"));
                assert!(read("eve/other".into()).await.unwrap().is_empty());
                // Changed: only what is given; switched off, a run does not read it.
                let path = format!("/learnings/{id}");
                let (status, c) = call("PUT", path.clone(), Some(json!({"enabled": false}))).await;
                assert_eq!((status, c["enabled"].as_bool(), c["reason"].as_str()), (200, Some(false), Some("Fine here.")));
                assert_eq!(read(repo.clone()).await.unwrap().len(), 1);
                let (_, c) = call("PUT", path.clone(), Some(json!({"enabled": true, "scope": "", "reason": ""}))).await;
                assert_eq!((c["enabled"].as_bool(), c["reason"].as_str(), c["scope"].as_str()), (Some(true), Some(""), Some("")));
                assert_eq!(call("PUT", path.clone(), Some(json!({"scope": "abs//x"}))).await.0, 400);
                assert_eq!(call("PUT", path.clone(), Some(json!({}))).await.0, 400);
                // Listed, by repository and by review.
                let (_, all) = call("GET", format!("/learnings?repository={}", repo.to_lowercase()), None).await;
                assert_eq!((all["learnings"].as_array().map(Vec::len), all["repositories_known"].as_bool()), (Some(2), Some(true)));
                let (_, of) = call("GET", format!("/learnings?review_id={pull}"), None).await;
                assert_eq!(of["learnings"].as_array().unwrap().iter().map(|l| l["finding_id"].as_str().unwrap()).collect::<Vec<_>>(), ["f-1"]);
                assert_eq!(call("GET", "/learnings?review_id=x".into(), None).await.0, 400);
                // Removed; a second time it is a 404.
                assert_eq!(call("DELETE", path.clone(), None).await.0, 204);
                assert_eq!((call("DELETE", path.clone(), None).await.0, call("GET", path, None).await.0, call("GET", "/learnings/x".into(), None).await.0), (404, 404, 404));
                // A change that is written is answered as written, also when
                // the counts cannot be read; reading says it failed.
                let uncounted = router(start(pool.clone(), Events::new(), Some(failing))).layer(axum::Extension(ada.clone()));
                let ask = |method: &str, path: &str, body: Value| uncounted.clone().oneshot(axum::http::Request::builder().method(method).uri(path).header("content-type", "application/json").body(axum::body::Body::from(body.to_string())).unwrap());
                let res = ask("POST", "/learnings", json!({"repository": repo, "title": "Another"})).await.unwrap();
                assert_eq!(res.status().as_u16(), 201);
                let v: Value = serde_json::from_slice(&axum::body::to_bytes(res.into_body(), 1 << 22).await.unwrap()).unwrap();
                assert!(v["held_back"].is_null());
                let path = format!("/learnings/{}", v["id"].as_str().unwrap());
                assert_eq!(ask("PUT", &path, json!({"enabled": false})).await.unwrap().status().as_u16(), 200);
                assert_eq!(ask("GET", &path, json!({})).await.unwrap().status().as_u16(), 500);
                // The limit holds for requests that arrive together.
                sqlx::query("INSERT INTO learnings (id, repository, title) SELECT gen_random_uuid(), $1, 't' FROM generate_series(1, $2 - (SELECT count(*) FROM learnings WHERE repository = $1))").bind(&repo).bind(db::MAX_PER_REPOSITORY - 1).execute(&pool).await.unwrap();
                let mut together = tokio::task::JoinSet::new();
                for _ in 0..8 {
                    let app = app.clone();
                    let body = json!({"repository": repo, "title": "One too many"}).to_string();
                    together.spawn(async move { app.oneshot(axum::http::Request::post("/learnings").header("content-type", "application/json").body(axum::body::Body::from(body)).unwrap()).await.unwrap().status().as_u16() });
                }
                let mut statuses = together.join_all().await;
                statuses.sort();
                assert_eq!(statuses, [201, 409, 409, 409, 409, 409, 409, 409]);
                // Without the code reviewer: listed and edited, nothing new made.
                let blind = router(start(pool.clone(), Events::new(), None)).layer(axum::Extension(ada.clone()));
                for body in [json!({"repository": repo, "title": "x"}), json!({"review_id": pull, "finding_id": "f-1"})] {
                    let req = axum::http::Request::post("/learnings").header("content-type", "application/json").body(axum::body::Body::from(body.to_string())).unwrap();
                    assert_eq!(blind.clone().oneshot(req).await.unwrap().status().as_u16(), 409);
                }
                let res = blind.oneshot(axum::http::Request::get("/learnings").body(axum::body::Body::empty()).unwrap()).await.unwrap();
                let v: Value = serde_json::from_slice(&axum::body::to_bytes(res.into_body(), 1 << 22).await.unwrap()).unwrap();
                assert_eq!((v["repositories_known"].as_bool(), v["learnings"][0]["held_back"].clone()), (Some(false), Value::Null));
            }
        });
        let outcome = body.await;
        sqlx::query("DELETE FROM learnings WHERE lower(repository) = lower($1)").bind(&repo).execute(&pool).await.unwrap();
        if let Err(e) = outcome {
            std::panic::resume_unwind(e.into_panic());
        }
    }
}
