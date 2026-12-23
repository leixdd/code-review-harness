//! The sign-in, seen from outside: every registered route against every
//! role, and the attacks the guard and the accounts module must stop
//! (decision 0036), through the same `router` the server runs. Those with
//! accounts need `REVIEWER_TEST_DATABASE_URL`; each uses a schema of its own
//! there, emptied first.

use super::access::{Need, Role, Route};
use super::*;
use crate::pipeline;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Method, Request, StatusCode};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::time::Duration;
use tower::ServiceExt;

/// The notifications with every channel, none set up.
fn no_channels() -> notifications::Given {
    notifications::Given { channels: notifications::Channels::from_env(&|_| None), pace: Default::default(), sources: Default::default(), origin: None, counters: Default::default(), redact: |_| 0 }
}

/// Every module on, over a database that is not there: enough to route.
fn everything(door: Door) -> Parts {
    let pool = PgPoolOptions::new().acquire_timeout(Duration::from_millis(50)).connect_lazy("postgres://nobody@127.0.0.1:1/none").unwrap();
    let events = events::Events::new();
    let dir = std::env::temp_dir();
    let config = pipeline::tests_config();
    let reviewer = code_reviewer::ReviewerState {
        pool: pool.clone(),
        config: config.clone(),
        repos_dir: dir.clone(),
        diffs_dir: dir.clone(),
        queued: Default::default(),
        github_source: None,
        posting: Default::default(),
        events: events.clone(),
        eval_dir: dir.clone(),
        calibrating: Default::default(),
        auto_gate: None,
        auto_paused: Default::default(),
        automatic: Arc::new(|_, _, _| Box::pin(async {})),
        check_locks: Default::default(),
        limits_outages: Default::default(),
        webhooks: Default::default(),
        counters: Default::default(),
        replies: Default::default(),
    };
    Parts {
        enabled: Enabled::parse(DEFAULT_MODULES).unwrap(),
        events: events.clone(),
        code_reviewer: Some(Arc::new(reviewer)),
        insights: Some(insights::start(pool.clone(), events.clone(), None, None, Default::default())),
        costs: Some(costs::start(pool.clone(), events.clone(), None, None)),
        guidelines: Some(guidelines::start(pool.clone(), events.clone(), config, None)),
        learnings: Some(learnings::start(pool.clone(), events.clone(), None)),
        notifications: Some(notifications::state(pool.clone(), events, no_channels())),
        accounts: Some(accounts::state(pool, false)),
        door,
        front: Front::default(),
        web_dir: None,
        modules_dir: dir,
    }
}

/// Every method of every path a router has, read from its `Debug` (axum
/// has no list): `PathRouter { routes: {RouteId(n): MethodRouter(...)},
/// node: Node { paths: {RouteId(n): "/path"} } }`.
fn registered(router: &Router) -> BTreeSet<(String, String)> {
    let text = format!("{router:?}");
    let text = &text[text.find("path_router: ").expect("axum's Debug changed: read its routes another way")..];
    // The fallback's own router comes after it.
    let text = &text[..text.find("fallback_router: ").or_else(|| text.find("default_fallback: ")).unwrap_or(text.len())];
    let mut paths = std::collections::HashMap::new();
    let listed = &text[text.find("paths: {").expect("no paths")..];
    let mut rest = listed;
    while let Some(at) = rest.find("RouteId(") {
        rest = &rest[at + 8..];
        let id = rest[..rest.find(')').unwrap()].to_string();
        let from = rest.find('"').unwrap() + 1;
        let to = from + rest[from..].find('"').unwrap();
        paths.insert(id, rest[from..to].to_string());
        rest = &rest[to..];
    }
    let mut found = BTreeSet::new();
    for part in text[..text.find("paths: {").unwrap()].split("RouteId(").skip(1) {
        let id = &part[..part.find(')').unwrap()];
        let Some(path) = paths.get(id) else { continue };
        for method in ["get", "head", "delete", "options", "patch", "post", "put", "trace", "connect"] {
            let set = [format!(" {method}: Route"), format!(" {method}: BoxedHandler")];
            if set.iter().any(|s| part.contains(s.as_str())) {
                found.insert((method.to_uppercase(), path.clone()));
            }
        }
    }
    found
}

fn at(path: &str) -> String {
    path.replace("{id}", "00000000-0000-0000-0000-000000000001").replace("{number}", "1").replace("{finding}", "f-1").replace("{key}", "k").replace("{name}", "react").replace("{owner}", "o").replace("{channel}", "slack")
}

#[tokio::test]
async fn every_registered_route_is_declared_and_every_declared_one_registered() {
    let parts = everything(Door::As(None));
    let declared: BTreeSet<(String, String)> = declared(&parts.enabled).map(|r| (r.method.to_string(), format!("/api{}", r.path))).collect();
    let mut routes = registered(&api(parts));
    // Not a route: the 404 of `/api/` itself.
    routes.retain(|(_, path)| path != "/api/");
    assert!(routes.len() > 50, "the routes were not read from axum: {routes:?}");
    assert_eq!(routes.difference(&declared).collect::<Vec<_>>(), Vec::<&(String, String)>::new(), "registered and not declared in Module.routes");
    assert_eq!(declared.difference(&routes).collect::<Vec<_>>(), Vec::<&(String, String)>::new(), "declared and not registered");
}

const REVIEWER_WRITES: [(&str, &str); 12] = [
    ("POST", "/estimates"),
    ("POST", "/reviews"),
    ("POST", "/reviews/{id}/post"),
    ("POST", "/reviews/{id}/rest"),
    ("POST", "/reviews/{id}/check"),
    ("POST", "/repositories/{id}/pulls/{number}/reviews"),
    ("PUT", "/insights/reviews/{id}/findings/{finding}/feedback"),
    ("DELETE", "/insights/reviews/{id}/findings/{finding}/feedback"),
    ("POST", "/learnings"),
    ("PUT", "/replies/{id}"),
    ("POST", "/replies/{id}/send"),
    ("POST", "/replies/{id}/drop"),
];

#[test]
fn only_signing_in_and_the_health_check_are_open_and_every_write_is_logged_or_says_why() {
    let all: Vec<Route> = declared(&Enabled::parse(DEFAULT_MODULES).unwrap()).collect();
    let open: Vec<_> = all.iter().filter(|r| r.need == Need::Open).map(|r| (r.method, r.path)).collect();
    assert_eq!(open, [("GET", "/health"), ("GET", "/session"), ("POST", "/session")]);
    // The one write nobody signs in for, but signs.
    let signed: Vec<_> = all.iter().filter(|r| r.need == Need::Signed).map(|r| (r.method, r.path)).collect();
    assert_eq!(signed, [("POST", "/webhooks/github")]);
    // The guard writes no entry for it, so none may be promised.
    assert!(all.iter().all(|r| r.need != Need::Signed || matches!(r.log, Log::No(_))));
    // Written out here too, so a role lowered in a module's ROUTES is seen:
    // what a reviewer may write; every other write is an admin's.
    let reviewer: BTreeSet<_> = all.iter().filter(|r| r.need == Need::Role(Role::Reviewer) && r.method != "GET").map(|r| (r.method, r.path)).collect();
    assert_eq!(reviewer, REVIEWER_WRITES.into_iter().collect());
    let mut seen = BTreeSet::new();
    let mut actions: BTreeSet<&str> = ["sign_in.done", "sign_in.failed", "account.unlocked", "finding.withdrawn"].into();
    for r in &all {
        assert!(seen.insert((r.method, r.path)), "{} {} is declared twice", r.method, r.path);
        // A viewer only reads, except what is their own.
        if r.need == Need::Role(Role::Viewer) && r.method != "GET" {
            assert!(r.path.starts_with("/account/") || r.path == "/session", "{} {}", r.method, r.path);
        }
        match r.log {
            Log::As(action) => {
                assert_ne!(r.method, "GET");
                actions.insert(action);
            }
            Log::No(why) => assert!(!why.is_empty()),
        }
    }
    // What the audit page offers to filter by is what is written.
    assert_eq!(accounts::model::ACTIONS.iter().copied().collect::<BTreeSet<_>>(), actions);
}

/// docs/api.md has every route, with the role it needs.
#[test]
fn the_api_document_says_the_role_of_every_route() {
    let doc = include_str!("../../docs/api.md");
    for r in declared(&Enabled::parse(DEFAULT_MODULES).unwrap()) {
        let start = format!("### `{} /api{}", r.method, r.path);
        let section = doc.split("\n### ").map(|s| format!("### {s}")).find(|s| s.strip_prefix(&start).is_some_and(|rest| rest.starts_with(['`', '?'])));
        let section = section.unwrap_or_else(|| panic!("docs/api.md has no {} {}", r.method, r.path));
        let says = match r.need {
            Need::Open => "\n\nOpen.".to_string(),
            Need::Signed => "\n\nSigned.".to_string(),
            Need::Role(role) => format!("\n\nRole: {}.\n", role.name()),
        };
        assert!(section.contains(&says), "docs/api.md does not say who may {} {}: {says:?}", r.method, r.path);
    }
}

/// Every route as each role and as nobody, through the guard, with the
/// handlers replaced by a 299 so nothing runs.
#[tokio::test]
async fn every_route_answers_only_the_roles_it_declares() {
    async fn reached(_: axum::extract::Request, _: middleware::Next) -> Response {
        Response::builder().status(299).body(Body::empty()).unwrap()
    }
    for who in [None, Some(Role::Viewer), Some(Role::Reviewer), Some(Role::Admin)] {
        let parts = everything(Door::As(who));
        let all: Vec<Route> = declared(&parts.enabled).collect();
        let guard = Guard::new(parts.door.clone(), Front::default(), all.clone());
        let app = api(parts).layer(middleware::from_fn(reached)).layer(middleware::from_fn_with_state(guard, guard::check));
        for r in all {
            for method in [r.method, "HEAD"].into_iter().filter(|m| *m != "HEAD" || r.method == "GET") {
                let req = Request::builder().method(method).uri(format!("/api{}", at(r.path))).body(Body::empty()).unwrap();
                let got = app.clone().oneshot(req).await.unwrap().status().as_u16();
                let want = match (r.need, who) {
                    // The signature is the handler's: the guard asks nobody to sign in.
                    (Need::Open | Need::Signed, _) => 299,
                    (Need::Role(_), None) => 401,
                    (Need::Role(needs), Some(role)) if role >= needs => 299,
                    _ => 403,
                };
                assert_eq!(got, want, "{method} {} as {who:?}", r.path);
            }
        }
    }
}

/// The same refusals through the router the server runs, not a copy of how
/// it is put together.
#[tokio::test]
async fn the_servers_own_router_refuses_whoever_may_not() {
    for who in [None, Some(Role::Viewer), Some(Role::Reviewer)] {
        let app = router(everything(Door::As(who)));
        for r in declared(&Enabled::parse(DEFAULT_MODULES).unwrap()) {
            let Need::Role(needs) = r.need else { continue };
            if who.is_some_and(|w| w >= needs) {
                continue;
            }
            let req = Request::builder().method(r.method).uri(format!("/api{}", at(r.path))).body(Body::empty()).unwrap();
            let res = app.clone().oneshot(req).await.unwrap();
            assert_eq!(res.status().as_u16(), if who.is_none() { 401 } else { 403 }, "{} {} as {who:?}", r.method, r.path);
            assert_eq!(res.headers()["cache-control"], "no-store");
        }
    }
}

/// A server's own router, `door` and address taken from `parts`: what a
/// request to the signed route is answered, and that one to its neighbours
/// is not let through with it.
#[tokio::test]
async fn the_signed_route_is_the_handlers_from_anywhere_and_nothing_beside_it_is() {
    let from = |app: &Router, method: &str, path: &str| {
        let mut req = Request::builder().method(method).uri(path);
        // By a proxy, for another host, from another site's page, with a
        // cookie: none of it is this route's business.
        for (k, v) in [("host", "evil.example"), ("x-forwarded-for", "198.51.100.9"), ("origin", "https://evil.example"), ("sec-fetch-site", "cross-site"), ("cookie", "reviewer_session=x")] {
            req = req.header(k, v);
        }
        let mut req = req.body(Body::from("{}")).unwrap();
        req.extensions_mut().insert(axum::extract::ConnectInfo(std::net::SocketAddr::from(([198, 51, 100, 1], 4000))));
        let app = app.clone();
        async move {
            let res = app.oneshot(req).await.unwrap();
            let status = res.status().as_u16();
            (status, String::from_utf8(axum::body::to_bytes(res.into_body(), 1 << 20).await.unwrap().to_vec()).unwrap())
        }
    };
    let off = router(everything(Door::As(None)));
    assert_eq!(from(&off, "POST", "/api/webhooks/github").await, (404, r#"{"error":"Webhooks are off on this server."}"#.into()));
    let mut parts = everything(Door::As(None));
    let env = |name: &str| (name == "REVIEWER_WEBHOOK_SECRET").then(|| std::ffi::OsString::from("a secret made up for these tests only"));
    let setup = code_reviewer::WebhookSetup { secrets: code_reviewer::WebhookSecrets::from_env(&env).unwrap(), public_origin: None };
    let mut state = Arc::try_unwrap(parts.code_reviewer.take().unwrap()).ok().unwrap();
    state.webhooks = code_reviewer::Webhooks::new(setup);
    parts.code_reviewer = Some(Arc::new(state));
    let on = router(parts);
    let (status, body) = from(&on, "POST", "/api/webhooks/github").await;
    assert_eq!((status, body.as_str()), (401, r#"{"error":"The signature is missing or not right."}"#));
    for (method, path) in [("GET", "/api/webhooks/github"), ("PUT", "/api/webhooks/github"), ("DELETE", "/api/webhooks/github"), ("POST", "/api/webhooks/github/"), ("POST", "/api/webhooks"), ("GET", "/api/webhooks"), ("POST", "/api/webhooks/github/x"), ("POST", "/api//webhooks/github"), ("POST", "/api/webhooks/%67ithub"), ("POST", "/api/settings")] {
        let (status, body) = from(&on, method, path).await;
        assert_eq!((status, body.contains("Sign in first")), (401, true), "{method} {path}: {body}");
    }
}

#[tokio::test]
async fn a_route_nobody_declared_is_refused_even_to_an_admin() {
    let ran = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let handler = {
        let ran = ran.clone();
        move || async move { ran.store(true, std::sync::atomic::Ordering::Relaxed) }
    };
    let guard = Guard::new(Door::As(Some(Role::Admin)), Front::default(), [Route::get("/known", Role::Viewer)]);
    let app = Router::new()
        .nest("/api", Router::new().route("/forgotten", get(handler.clone())).route("/known", get(|| async {}).post(handler)))
        .layer(middleware::from_fn_with_state(guard, guard::check));
    let status = |method: Method, path: &'static str| {
        let app = app.clone();
        async move { app.oneshot(Request::builder().method(method).uri(path).body(Body::empty()).unwrap()).await.unwrap().status().as_u16() }
    };
    assert_eq!(status(Method::GET, "/api/known").await, 200);
    assert_eq!(status(Method::GET, "/api/forgotten").await, 403);
    // A method the module registered and did not declare.
    assert_eq!(status(Method::POST, "/api/known").await, 405);
    assert!(!ran.load(std::sync::atomic::Ordering::Relaxed));
}

#[tokio::test]
async fn nobody_learns_which_routes_exist_and_no_page_shows_the_app_in_a_frame() {
    let app = router(everything(Door::As(None)));
    for path in ["/api/nothing", "/api/", "/api/reviews/x/y/z"] {
        let res = app.clone().oneshot(Request::get(path).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "{path}");
        assert_eq!((&res.headers()["x-frame-options"], &res.headers()["content-security-policy"]), (&HeaderValue::from_static("DENY"), &HeaderValue::from_static("frame-ancestors 'none'")));
    }
    let res = app.oneshot(Request::get("/api/health").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
}

#[tokio::test]
async fn an_answers_own_content_policy_stays() {
    let own = || async { ([("content-security-policy", "default-src 'self'")], "page") };
    let res = Router::new().route("/", get(own)).layer(middleware::map_response(not_in_a_frame)).oneshot(Request::get("/").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(res.headers().get_all("content-security-policy").iter().collect::<Vec<_>>(), ["default-src 'self'", "frame-ancestors 'none'"]);
}

/// A database that cannot be read lets nobody in.
#[tokio::test]
async fn when_the_accounts_cannot_be_read_nothing_is_answered() {
    let mut parts = everything(Door::As(None));
    parts.door = Door::Accounts(parts.accounts.clone().unwrap());
    let res = router(parts).oneshot(Request::get("/api/reviews").header("host", "127.0.0.1").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(res.status(), StatusCode::INTERNAL_SERVER_ERROR);
}

// ---------- With accounts, on a real database ----------

const PASSWORD: &str = "made up for tests";

/// A server with every table, its accounts in a schema of its own.
struct Server {
    app: Router,
    accounts: Arc<accounts::AccountsState>,
    pool: sqlx::PgPool,
}

struct Answer {
    status: u16,
    body: Value,
    /// The cookies set, as a browser would send them back.
    cookies: Vec<String>,
    headers: axum::http::HeaderMap,
}

impl Answer {
    fn session(&self) -> String {
        self.cookies.iter().find(|c| c.contains("reviewer_session=")).cloned().unwrap_or_default()
    }
    fn device(&self) -> String {
        self.cookies.iter().find(|c| c.contains("reviewer_device=")).cloned().unwrap_or_default()
    }
}

impl Server {
    async fn new(schema: &'static str, front: Front) -> Option<Server> {
        Server::with_config(schema, front, "http://127.0.0.1:9").await
    }

    /// With the stand-in for GitHub at `github`.
    async fn with_config(schema: &'static str, front: Front, github: &str) -> Option<Server> {
        let pool = accounts::pool_in(schema).await?;
        sqlx::query("TRUNCATE accounts, account_sessions, account_tokens, account_devices, sign_in_throttle, audit_log").execute(&pool).await.unwrap();
        sqlx::query("UPDATE audit_settings SET keep_days = NULL").execute(&pool).await.unwrap();
        // The rest of the server in the same schema, so a route can be used for real.
        migrate::run(&pool, MODULES.as_slice()).await.unwrap();
        let secure = front.public_url.as_ref().is_some_and(|p| p.https);
        let state = accounts::state(pool.clone(), secure);
        let events = events::Events::new();
        let mut parts = everything(Door::Accounts(state.clone()));
        parts.costs = Some(costs::start(pool.clone(), events.clone(), None, None));
        parts.guidelines = Some(guidelines::start(pool.clone(), events, pipeline::tests_config(), None));
        let reviewer = Arc::get_mut(parts.code_reviewer.as_mut().unwrap()).unwrap();
        (reviewer.pool, reviewer.config.github_api_url) = (pool.clone(), github.to_string());
        parts.accounts = Some(state.clone());
        parts.front = front;
        Some(Server { app: router(parts), accounts: state, pool })
    }

    async fn with_everyone(schema: &'static str) -> Option<Server> {
        let s = Server::new(schema, Front::default()).await?;
        for (name, role) in [("ada", Role::Admin), ("rex", Role::Reviewer), ("vic", Role::Viewer)] {
            accounts::command::add_for_tests(&s.pool, name, role, PASSWORD).await;
        }
        Some(s)
    }

    async fn call(&self, method: &str, path: &str, headers: &[(&str, &str)], body: Option<Value>) -> Answer {
        self.call_from("198.51.100.1", method, path, headers, body).await
    }

    /// From the server's own machine.
    async fn here(&self, method: &str, path: &str, headers: &[(&str, &str)], body: Option<Value>) -> Answer {
        self.call_from("127.0.0.1", method, path, headers, body).await
    }

    async fn call_from(&self, ip: &str, method: &str, path: &str, headers: &[(&str, &str)], body: Option<Value>) -> Answer {
        let mut req = Request::builder().method(method).uri(path);
        if !headers.iter().any(|(k, _)| *k == "host") {
            req = req.header("host", "127.0.0.1:8088");
        }
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        if body.is_some() {
            req = req.header("content-type", "application/json");
        }
        let mut req = req.body(body.map(|b| Body::from(b.to_string())).unwrap_or_else(Body::empty)).unwrap();
        req.extensions_mut().insert(ConnectInfo(SocketAddr::new(ip.parse().unwrap(), 5000)));
        let res = self.app.clone().oneshot(req).await.unwrap();
        let (status, headers) = (res.status().as_u16(), res.headers().clone());
        let cookies = headers.get_all("set-cookie").iter().map(|c| c.to_str().unwrap().split(';').next().unwrap().to_string()).collect();
        let bytes = axum::body::to_bytes(res.into_body(), 1 << 22).await.unwrap();
        Answer { status, body: serde_json::from_slice(&bytes).unwrap_or(Value::Null), cookies, headers }
    }

    async fn sign_in(&self, name: &str) -> String {
        let a = self.call("POST", "/api/session", &[], Some(json!({"name": name, "password": PASSWORD}))).await;
        assert_eq!(a.status, 200, "{}", a.body);
        a.session()
    }

    async fn token(&self, name: &str) -> String {
        let cookie = self.sign_in(name).await;
        let a = self.call("POST", "/api/account/tokens", &[("cookie", &cookie)], Some(json!({"name": "script"}))).await;
        assert_eq!(a.status, 201, "{}", a.body);
        format!("Bearer {}", a.body["token"].as_str().unwrap())
    }

    async fn audit(&self) -> Vec<(String, Option<String>, String, String, String)> {
        sqlx::query_as("SELECT how, actor_name, action, target, detail FROM audit_log ORDER BY id").fetch_all(&self.pool).await.unwrap()
    }
}

#[tokio::test]
async fn each_role_by_cookie_and_by_token_does_what_it_may() {
    let Some(s) = Server::with_everyone("si_roles").await else { return };
    // Nobody.
    let a = s.call("GET", "/api/costs/budget", &[], None).await;
    assert_eq!((a.status, a.body["error"].as_str(), a.headers["www-authenticate"].to_str().unwrap()), (401, Some("Sign in first."), "Bearer"));
    let a = s.call("GET", "/api/session", &[], None).await;
    assert_eq!((a.status, a.body["sign_in"].as_bool(), a.body["account"].is_null(), a.body["role"].is_null()), (200, Some(true), true, true));
    for (name, budget, list) in [("vic", 403, 403), ("rex", 403, 403), ("ada", 200, 200)] {
        let (cookie, token) = (s.sign_in(name).await, s.token(name).await);
        for by in [("cookie", cookie.as_str()), ("authorization", token.as_str())] {
            assert_eq!(s.call("GET", "/api/costs/budget", &[by], None).await.status, 200, "{name}");
            let a = s.call("PUT", "/api/costs/budget", &[by], Some(json!({"budget_usd": 50}))).await;
            assert_eq!(a.status, budget, "{name} {}", a.body);
            if budget == 403 {
                assert!(a.body["error"].as_str().unwrap().starts_with(&format!("This needs an admin: {name} is a")), "{}", a.body);
            }
            assert_eq!(s.call("GET", "/api/accounts", &[by], None).await.status, list, "{name}");
            assert_eq!(s.call("GET", "/api/session", &[by], None).await.body["account"]["name"], name);
        }
    }
    // Who did it is kept, by session and by token, with the token's name.
    let log = s.audit().await;
    let budget: Vec<_> = log.iter().filter(|e| e.2 == "budget.changed").map(|e| (e.0.as_str(), e.1.as_deref(), e.3.as_str(), e.4.as_str())).collect();
    let detail = "$50.00, warn at 80%, warn";
    assert_eq!(budget, [("session", Some("ada"), "monthly budget", detail), ("token", Some("ada"), "monthly budget", detail)]);
}

/// Confirming a withdrawal takes a finding out of the merge check (B-14):
/// the guard keeps it an admin's, over HTTP, by session and by token.
#[tokio::test]
async fn only_an_admin_confirms_a_withdrawal() {
    let Some(s) = Server::with_everyone("si_withdrawal").await else { return };
    let (review, reply) = (uuid::Uuid::from_u128(1401), uuid::Uuid::from_u128(1402));
    sqlx::query("DELETE FROM reviews WHERE id = $1").bind(review).execute(&s.pool).await.unwrap();
    let request = json!({"repo": null, "base": null, "head": null, "diff_file": null, "guidelines": null, "checks": true, "pull_repo": "o/r", "pull_number": 1});
    let result = json!({"status": "complete", "scope": "s", "files_reviewed": ["a.rs"], "skipped": [], "dropped": 0, "checked": true, "guidelines": {"source": "default", "stacks": [], "defaults": [], "notice": null},
        "findings": [{"id": "f-1", "file": "a.rs", "line": 2, "severity": "major", "title": "T", "comment": "c", "suggestion": null, "source": "review-changes"}]});
    sqlx::query("INSERT INTO reviews (id, status, request, result, pr_number, finished_at) VALUES ($1, 'done', $2, $3, 1, now())").bind(review).bind(request).bind(result).execute(&s.pool).await.unwrap();
    sqlx::query("INSERT INTO replies (id, comment_id, review_id, finding_id, pr_number, root_id, author, association, body, url, written_at, status) VALUES ($1, 1402, $2, 'f-1', 1, 1, 'ann', 'OWNER', 'b', '', now(), 'answered')").bind(reply).bind(review).execute(&s.pool).await.unwrap();
    sqlx::query("INSERT INTO withdrawals (review_id, finding_id, reply_id) VALUES ($1, 'f-1', $2)").bind(review).bind(reply).execute(&s.pool).await.unwrap();
    let path = format!("/api/reviews/{review}/findings/f-1/withdrawal/confirm");
    let confirmed_by = || async { sqlx::query_scalar::<_, Option<String>>("SELECT confirmed_by FROM withdrawals WHERE review_id = $1").bind(review).fetch_one(&s.pool).await.unwrap() };
    assert_eq!(s.call("POST", &path, &[], Some(json!({}))).await.status, 401);
    for name in ["vic", "rex"] {
        let (cookie, token) = (s.sign_in(name).await, s.token(name).await);
        for by in [("cookie", cookie.as_str()), ("authorization", token.as_str())] {
            let a = s.call("POST", &path, &[by], Some(json!({}))).await;
            assert!(a.status == 403 && a.body["error"].as_str().unwrap().starts_with("This needs an admin"), "{name} {}", a.body);
        }
    }
    assert_eq!(confirmed_by().await, None);
    let token = s.token("ada").await;
    let a = s.call("POST", &path, &[("authorization", &token)], Some(json!({}))).await;
    assert_eq!((a.status, a.body["withdrawn"][0]["confirmed_by"].as_str()), (200, Some("ada")), "{}", a.body);
    assert_eq!(confirmed_by().await.as_deref(), Some("ada"));
    let log: Vec<_> = s.audit().await.into_iter().filter(|e| e.2 == "withdrawal.confirmed").map(|e| (e.1.unwrap(), e.3)).collect();
    assert_eq!(log, [("ada".to_string(), format!("review {review}"))]);
}

/// The summary of a change (B-16): switching it on for a repository and
/// choosing its model are an admin's, and the log names both.
#[tokio::test]
async fn the_summary_and_its_model_are_an_admins_and_are_logged() {
    let Some(s) = Server::with_everyone("si_summary").await else { return };
    let id = uuid::Uuid::from_u128(16);
    sqlx::query("INSERT INTO repositories (id, full_name) VALUES ($1, 'ann/summed') ON CONFLICT (id) DO UPDATE SET summary = false").bind(id).execute(&s.pool).await.unwrap();
    let repository = format!("/api/repositories/{id}");
    for (name, status) in [("vic", 403), ("rex", 403), ("ada", 200)] {
        let cookie = s.sign_in(name).await;
        let c = [("cookie", cookie.as_str())];
        let a = s.call("PUT", &repository, &c, Some(json!({"rules": {"summary": true}}))).await;
        assert_eq!(a.status, status, "{name} {}", a.body);
        let on = s.call("GET", &repository, &c, None).await.body["rules"]["summary"].clone();
        assert_eq!(on, status == 200, "{name}");
        let a = s.call("PUT", "/api/settings", &c, Some(json!({"job_models": {"summary": null}}))).await;
        assert_eq!(a.status, status, "{name} {}", a.body);
    }
    let log: Vec<_> = s.audit().await.into_iter().filter(|e| e.2 == "repository.changed" || e.2 == "settings.changed").map(|e| (e.1.unwrap(), e.3, e.4)).collect();
    let entry = |target: &str, detail: &str| ("ada".to_string(), target.to_string(), detail.to_string());
    assert_eq!(log, [entry("ann/summed", "rules: summary"), entry("settings", "models of summary")]);
}

/// The ceilings (B-06) change only when they are given: saving any other
/// setting leaves them as they are.
#[tokio::test]
async fn saving_another_setting_never_touches_the_saved_ceilings() {
    let Some(s) = Server::with_everyone("si_ceiling").await else { return };
    let cookie = s.sign_in("ada").await;
    let c = [("cookie", cookie.as_str())];
    let saved = json!({"max_cost": 0.5, "max_input_tokens": 0});
    assert_eq!(s.call("PUT", "/api/settings", &c, Some(saved.clone())).await.status, 200);
    for other in [json!({"max_concurrent_reviews": 2}), json!({"vulnerability_sources": ["osv"]}), json!({"job_models": {"summary": null}}), json!({"hold_auto_at_percent": 80})] {
        let a = s.call("PUT", "/api/settings", &c, Some(other.clone())).await;
        assert_eq!((a.status, &a.body["ceiling"]["saved"]), (200, &saved), "{other}");
    }
    // One given, the other kept; null goes back to the default.
    let a = s.call("PUT", "/api/settings", &c, Some(json!({"max_cost": null}))).await;
    assert_eq!(a.body["ceiling"]["saved"], json!({"max_cost": null, "max_input_tokens": 0}));
    assert_eq!(s.call("GET", "/api/settings", &c, None).await.body["ceiling"]["saved"], json!({"max_cost": null, "max_input_tokens": 0}));
}

#[tokio::test]
async fn an_unknown_name_and_a_wrong_password_get_the_same_answer() {
    let Some(s) = Server::with_everyone("si_same").await else { return };
    let cookie = s.sign_in("ada").await;
    let id = s.call("GET", "/api/accounts", &[("cookie", &cookie)], None).await.body["accounts"].as_array().unwrap().iter().find(|a| a["name"] == "vic").unwrap()["id"].as_str().unwrap().to_string();
    assert_eq!(s.call("PUT", &format!("/api/accounts/{id}"), &[("cookie", &cookie)], Some(json!({"enabled": false}))).await.status, 200);
    let mut answers = Vec::new();
    for (name, password) in [("ada", "wrong wrong wrong"), ("nobody", "wrong wrong wrong"), ("no body/../", "wrong wrong wrong"), ("vic", PASSWORD), ("ada", &"x".repeat(500))] {
        let a = s.call("POST", "/api/session", &[], Some(json!({"name": name, "password": password}))).await;
        assert!(a.cookies.is_empty());
        answers.push((a.status, a.body.to_string()));
    }
    assert_eq!(answers[0].0, 401);
    assert!(answers.iter().all(|a| *a == answers[0]), "{answers:?}");
    // What was typed is nowhere: people type a password in the name's field.
    let log = s.audit().await;
    let failed: Vec<_> = log.iter().filter(|e| e.2 == "sign_in.failed").map(|e| (e.1.clone(), e.3.as_str())).collect();
    assert_eq!(failed, [(None, "ada"), (None, "a name that is no account's"), (None, "a name that is no account's"), (None, "vic"), (None, "ada")]);
    assert!(!format!("{log:?}").contains("wrong wrong") && !format!("{log:?}").contains(PASSWORD));
}

#[tokio::test]
async fn guessing_is_slowed_survives_a_restart_and_does_not_lock_the_owner_out() {
    let Some(s) = Server::with_everyone("si_throttle").await else { return };
    let home = s.call_from("203.0.113.5", "POST", "/api/session", &[], Some(json!({"name": "ada", "password": PASSWORD}))).await;
    let (session, device) = (home.session(), home.device());
    let bad = json!({"name": "ada", "password": "wrong wrong wrong"});
    let mut last = 0;
    for n in 0..7 {
        // From many addresses: the name is counted by itself.
        let a = s.call_from(&format!("198.51.100.{n}"), "POST", "/api/session", &[], Some(bad.clone())).await;
        last = a.status;
        if last == 429 {
            assert!(a.headers["retry-after"].to_str().unwrap().parse::<i64>().unwrap() > 0);
            break;
        }
    }
    assert_eq!(last, 429);
    // The right password from a stranger's browser waits too, else it would tell.
    let right = json!({"name": "ada", "password": PASSWORD});
    assert_eq!(s.call_from("192.0.2.9", "POST", "/api/session", &[], Some(right.clone())).await.status, 429);
    // A restart (a new state on the same database) forgets nothing.
    let mut parts = everything(Door::As(None));
    let state = accounts::state(s.pool.clone(), false);
    (parts.door, parts.accounts) = (Door::Accounts(state.clone()), Some(state.clone()));
    let again = Server { app: router(parts), accounts: state, pool: s.pool.clone() };
    assert_eq!(again.call_from("192.0.2.9", "POST", "/api/session", &[], Some(right.clone())).await.status, 429);
    // The owner's open session goes on, and their browser still signs in.
    assert_eq!(s.call("GET", "/api/account", &[("cookie", &session)], None).await.status, 200);
    assert_eq!(s.call_from("192.0.2.9", "POST", "/api/session", &[("cookie", &device)], Some(right.clone())).await.status, 200);
    // One address against many names is slowed as well.
    let mut waits = 0;
    for n in 0..25 {
        let a = s.call_from("192.0.2.77", "POST", "/api/session", &[], Some(json!({"name": format!("someone{n}"), "password": "wrong wrong wrong"}))).await;
        waits += usize::from(a.status == 429);
    }
    assert_eq!(waits, 5);
    // Others' addresses are free, and a device's own guesses are counted.
    assert_eq!(s.call_from("192.0.2.78", "POST", "/api/session", &[], Some(json!({"name": "rex", "password": PASSWORD}))).await.status, 200);
    let mut from_device = 0;
    for _ in 0..12 {
        from_device = s.call_from("192.0.2.79", "POST", "/api/session", &[("cookie", &device)], Some(bad.clone())).await.status;
    }
    assert_eq!(from_device, 429);
}

#[tokio::test]
async fn another_sites_page_can_neither_write_nor_sign_anyone_in() {
    let Some(s) = Server::with_everyone("si_cross").await else { return };
    let (cookie, token) = (s.sign_in("ada").await, s.token("ada").await);
    let put = Some(json!({"budget_usd": 5}));
    let ours = [("cookie", cookie.as_str()), ("origin", "http://127.0.0.1:8088"), ("sec-fetch-site", "same-origin")];
    assert_eq!(s.call("PUT", "/api/costs/budget", &ours, put.clone()).await.status, 200);
    for theirs in [
        &[("origin", "https://evil.example"), ("sec-fetch-site", "cross-site")][..],
        &[("origin", "https://evil.example")],
        &[("sec-fetch-site", "cross-site")],
        &[("sec-fetch-site", "same-site"), ("origin", "http://127.0.0.1:3000")],
        &[("origin", "null")],
    ] {
        let mut with = vec![("cookie", cookie.as_str())];
        with.extend_from_slice(theirs);
        assert_eq!(s.call("PUT", "/api/costs/budget", &with, put.clone()).await.status, 403, "{theirs:?}");
        assert_eq!(s.call("DELETE", "/api/session", &with, None).await.status, 403);
        // Signing someone in as somebody else is an attack too.
        assert_eq!(s.call("POST", "/api/session", theirs, Some(json!({"name": "ada", "password": PASSWORD}))).await.status, 403);
        // A token is no cookie: a page elsewhere that has one was given it.
        let mut with = vec![("authorization", token.as_str())];
        with.extend_from_slice(theirs);
        assert_eq!(s.call("PUT", "/api/costs/budget", &with, put.clone()).await.status, 200);
    }
    // A wrong token never falls back to a good cookie.
    for wrong in ["Bearer rvw_0000", "Basic YWRhOng=", "Bearer"] {
        assert_eq!(s.call("GET", "/api/account", &[("cookie", &cookie), ("authorization", wrong)], None).await.status, 401, "{wrong}");
    }
}

#[tokio::test]
async fn a_session_id_is_new_at_sign_in_hashed_in_the_table_and_its_cookie_is_closed() {
    let Some(s) = Server::with_everyone("si_fixation").await else { return };
    // One an attacker planted never becomes a session.
    let planted = format!("reviewer_session={}", "ab".repeat(32));
    let a = s.call("POST", "/api/session", &[("cookie", &planted)], Some(json!({"name": "ada", "password": PASSWORD}))).await;
    let first = a.session();
    assert_ne!(first, planted);
    assert_eq!(s.call("GET", "/api/account", &[("cookie", &planted)], None).await.status, 401);
    let set = a.headers.get_all("set-cookie").iter().find(|c| c.to_str().unwrap().contains("session")).unwrap().to_str().unwrap().to_string();
    assert!(set.contains("; HttpOnly; SameSite=Strict") && !set.contains("Secure"), "{set}");
    // Signing in again ends the session the browser came with.
    let second = s.call("POST", "/api/session", &[("cookie", &first)], Some(json!({"name": "ada", "password": PASSWORD}))).await.session();
    assert_ne!(first, second);
    assert_eq!(s.call("GET", "/api/account", &[("cookie", &first)], None).await.status, 401);
    let id = second.split_once('=').unwrap().1;
    let (stored,): (Vec<u8>,) = sqlx::query_as("SELECT hash FROM account_sessions").fetch_one(&s.pool).await.unwrap();
    assert_eq!(stored.len(), 32);
    assert!(!stored.iter().map(|b| format!("{b:02x}")).collect::<String>().contains(id));
    // Limits: idle, then absolute.
    for (sql, back) in [("last_used_at = now() - interval '73 hours'", "last_used_at = now()"), ("expires_at = now() - interval '1 second'", "expires_at = now() + interval '1 day'")] {
        for (set, want) in [(sql, 401), (back, 200)] {
            sqlx::query(sqlx::AssertSqlSafe(format!("UPDATE account_sessions SET {set}"))).execute(&s.pool).await.unwrap();
            assert_eq!(s.call("GET", "/api/account", &[("cookie", &second)], None).await.status, want, "{set}");
        }
    }
    // Used, it slides.
    sqlx::query("UPDATE account_sessions SET last_used_at = now() - interval '70 hours'").execute(&s.pool).await.unwrap();
    s.call("GET", "/api/account", &[("cookie", &second)], None).await;
    let (fresh,): (bool,) = sqlx::query_as("SELECT last_used_at > now() - interval '1 minute' FROM account_sessions").fetch_one(&s.pool).await.unwrap();
    assert!(fresh);
    // Reached over https: Secure, and only the name browsers hold to it.
    let https = Front { public_url: Some(guard::PublicUrl::parse("https://reviews.example.com").unwrap()), behind_proxy: true };
    let t = Server::new("si_https", https).await.unwrap();
    accounts::command::add_for_tests(&t.pool, "ada", Role::Admin, PASSWORD).await;
    let a = t.call("POST", "/api/session", &[("origin", "https://reviews.example.com"), ("x-forwarded-for", "9.9.9.9, 203.0.113.7")], Some(json!({"name": "ada", "password": PASSWORD}))).await;
    assert_eq!(a.status, 200);
    for c in a.headers.get_all("set-cookie") {
        assert!(c.to_str().unwrap().starts_with("__Host-") && c.to_str().unwrap().ends_with("; Secure"), "{c:?}");
    }
    // Read back under that name, and taken away as it was set.
    let session = a.session();
    assert!(session.starts_with("__Host-reviewer_session="));
    let origin = ("origin", "https://reviews.example.com");
    assert_eq!(t.call("GET", "/api/account", &[("cookie", &session)], None).await.status, 200);
    assert_eq!(t.call("GET", "/api/account", &[("cookie", session.trim_start_matches("__Host-"))], None).await.status, 401);
    let out = t.call("DELETE", "/api/session", &[("cookie", &session), origin], None).await;
    let gone = out.headers["set-cookie"].to_str().unwrap();
    assert!(gone.starts_with("__Host-reviewer_session=;") && gone.contains("Max-Age=0") && gone.ends_with("; Secure"), "{gone}");
    // The proxy's word for the address counts, as configured; the caller's own does not.
    let (address,): (String,) = sqlx::query_as("SELECT address FROM audit_log WHERE action = 'sign_in.done'").fetch_one(&t.pool).await.unwrap();
    assert_eq!(address, "203.0.113.7");
}

#[tokio::test]
async fn a_new_password_or_disabling_ends_everything_at_once() {
    let Some(s) = Server::with_everyone("si_ends").await else { return };
    let (one, two, token) = (s.sign_in("rex").await, s.sign_in("rex").await, s.token("rex").await);
    let good = |by: (&'static str, String)| {
        let s = &s;
        async move { s.call("GET", "/api/account", &[(by.0, &by.1)], None).await.status == 200 }
    };
    let change = |current: &str, new: &str| Some(json!({"current": current, "new": new}));
    let c = [("cookie", one.as_str())];
    assert_eq!(s.call("PUT", "/api/account/password", &c, change("wrong wrong wrong", "another made up one")).await.status, 400);
    assert_eq!(s.call("PUT", "/api/account/password", &c, change(PASSWORD, "short")).await.status, 400);
    assert!(good(("cookie", two.clone())).await && good(("authorization", token.clone())).await);
    let a = s.call("PUT", "/api/account/password", &c, change(PASSWORD, "another made up one")).await;
    assert_eq!(a.status, 204);
    for by in [("cookie", one.clone()), ("cookie", two), ("authorization", token)] {
        assert!(!good(by).await);
    }
    // Who changed it goes on, with a new id.
    assert!(!a.session().is_empty() && a.session() != one);
    assert!(good(("cookie", a.session())).await);
    // An admin disables the account: that one ends too, and it cannot sign in.
    let ada = s.sign_in("ada").await;
    let accounts = s.call("GET", "/api/accounts", &[("cookie", &ada)], None).await.body;
    let id = |name: &str| accounts["accounts"].as_array().unwrap().iter().find(|a| a["name"] == name).unwrap()["id"].as_str().unwrap().to_string();
    let rex = format!("/api/accounts/{}", id("rex"));
    assert_eq!(s.call("PUT", &rex, &[("cookie", &ada)], Some(json!({"enabled": false}))).await.status, 200);
    assert!(!good(("cookie", a.session())).await);
    // Enabled again, the old sign-ins stay ended.
    assert_eq!(s.call("PUT", &rex, &[("cookie", &ada)], Some(json!({"enabled": true}))).await.status, 200);
    assert!(!good(("cookie", a.session())).await);
    // A role taken away counts on the next request.
    let vic = format!("/api/accounts/{}", id("vic"));
    s.call("PUT", &vic, &[("cookie", &ada)], Some(json!({"role": "admin"}))).await;
    let v = s.sign_in("vic").await;
    assert_eq!(s.call("GET", "/api/audit", &[("cookie", &v)], None).await.status, 200);
    s.call("PUT", &vic, &[("cookie", &ada)], Some(json!({"role": "viewer"}))).await;
    assert_eq!(s.call("GET", "/api/audit", &[("cookie", &v)], None).await.status, 403);
    // Sign out everywhere ends the sessions and leaves the tokens.
    let (x, y, t) = (s.sign_in("ada").await, s.sign_in("ada").await, s.token("ada").await);
    assert_eq!(s.call("DELETE", "/api/account/sessions", &[("cookie", &x)], None).await.status, 204);
    assert!(!good(("cookie", x)).await && !good(("cookie", y)).await && good(("authorization", t)).await);
}

#[tokio::test]
async fn tokens_are_shown_once_end_and_cannot_make_more() {
    let Some(s) = Server::with_everyone("si_tokens").await else { return };
    let cookie = s.sign_in("rex").await;
    let c = [("cookie", cookie.as_str())];
    let made = s.call("POST", "/api/account/tokens", &c, Some(json!({"name": "ci", "expires_in_days": 7}))).await;
    let (token, id) = (made.body["token"].as_str().unwrap().to_string(), made.body["id"].as_str().unwrap().to_string());
    assert!(token.starts_with("rvw_") && token.len() == 68);
    let listed = s.call("GET", "/api/account/tokens", &c, None).await.body.to_string();
    assert!(listed.contains("\"ci\"") && !listed.contains(&token[4..]), "{listed}");
    let bearer = format!("Bearer {token}");
    let t = [("authorization", bearer.as_str())];
    assert_eq!(s.call("GET", "/api/account", &t, None).await.status, 200);
    assert_eq!(s.call("POST", "/api/account/tokens", &t, Some(json!({"name": "more"}))).await.status, 403);
    sqlx::query("UPDATE account_tokens SET expires_at = now() - interval '1 second'").execute(&s.pool).await.unwrap();
    assert_eq!(s.call("GET", "/api/account", &t, None).await.status, 401);
    sqlx::query("UPDATE account_tokens SET expires_at = NULL").execute(&s.pool).await.unwrap();
    assert_eq!(s.call("GET", "/api/account", &t, None).await.status, 200);
    // Another person's token is not there to be revoked.
    let vic = s.sign_in("vic").await;
    assert_eq!(s.call("DELETE", &format!("/api/account/tokens/{id}"), &[("cookie", &vic)], None).await.status, 404);
    assert_eq!(s.call("DELETE", &format!("/api/account/tokens/{id}"), &c, None).await.status, 204);
    assert_eq!(s.call("GET", "/api/account", &t, None).await.status, 401);
    assert!(!format!("{:?}", s.audit().await).contains(&token[4..]));
}

/// Behind a proxy of ours only what it added itself, last, is the caller's
/// address: whatever a caller writes before it dodges nothing and is not in
/// the audit log.
#[tokio::test]
async fn a_forged_forwarded_address_neither_dodges_the_throttle_nor_enters_the_log() {
    let Some(s) = Server::new("si_forged", Front { public_url: None, behind_proxy: true }).await else { return };
    accounts::command::add_for_tests(&s.pool, "ada", Role::Admin, PASSWORD).await;
    let attempt = async |headers: &[(&str, &str)], name: &str, password: &str| s.call_from("127.0.0.1", "POST", "/api/session", headers, Some(json!({"name": name, "password": password}))).await.status;
    let mut waits = 0;
    for n in 0..24 {
        let (forged, name) = (format!("10.0.0.{n}"), format!("someone{n}"));
        // One header the proxy added to, and one of the caller's own before it.
        let joined = format!("{forged}, 192.0.2.{n}, 203.0.113.7");
        let more = [("x-real-ip", forged.as_str()), ("forwarded", "for=10.1.1.1")];
        let headers = if n % 2 == 0 { [&[("x-forwarded-for", joined.as_str())][..], &more].concat() } else { vec![("x-forwarded-for", forged.as_str()), ("x-forwarded-for", "203.0.113.7")] };
        waits += usize::from(attempt(&headers, &name, "wrong wrong wrong").await == 429);
    }
    assert_eq!(waits, 4, "20 are free for one address");
    // Another address the proxy says is another caller.
    assert_eq!(attempt(&[("x-forwarded-for", "203.0.113.7, 203.0.113.8")], "ada", PASSWORD).await, 200);
    // What cannot be read is the proxy's own address, never the forged one.
    assert_eq!(attempt(&[("x-forwarded-for", "203.0.113.9, <b>unknown</b>")], "ada", PASSWORD).await, 200);
    let seen: Vec<(String, String)> = sqlx::query_as("SELECT DISTINCT action, address FROM audit_log WHERE how = 'sign_in' ORDER BY 1, 2").fetch_all(&s.pool).await.unwrap();
    let want = [("sign_in.done", "127.0.0.1"), ("sign_in.done", "203.0.113.8"), ("sign_in.failed", "203.0.113.7")];
    assert_eq!(seen, want.map(|(a, b)| (a.to_string(), b.to_string())));
    // Not configured, the header is nothing: all of these are one caller.
    let Some(s) = Server::with_everyone("si_forged_off").await else { return };
    for n in 0..21 {
        let a = s.call_from("192.0.2.1", "POST", "/api/session", &[("x-forwarded-for", &format!("10.0.0.{n}"))], Some(json!({"name": format!("someone{n}"), "password": "wrong wrong wrong"}))).await;
        assert_eq!(a.status, if n < 20 { 401 } else { 429 });
    }
}

#[tokio::test]
async fn a_name_is_plain_a_role_exact_and_a_large_body_is_refused_with_the_real_limit() {
    let Some(s) = Server::with_everyone("si_input").await else { return };
    let cookie = s.sign_in("ada").await;
    let c = [("cookie", cookie.as_str())];
    let add = async |name: &str, role: &str| s.call("POST", "/api/accounts", &c, Some(json!({"name": name, "role": role, "password": "another made up one"}))).await.status;
    for role in ["ADMIN", "Admin", "admin ", " admin", "owner", ""] {
        assert_eq!(add("new", role).await, 400, "{role:?}");
    }
    assert_eq!(add("<img src=x onerror=alert(1)>", "viewer").await, 400);
    let id = s.call("GET", "/api/account", &c, None).await.body["id"].as_str().unwrap().to_string();
    assert_eq!(s.call("PUT", &format!("/api/accounts/{id}"), &c, Some(json!({"role": "admin "}))).await.status, 400);
    let large = Some(json!({"name": "x".repeat(17 * 1024), "password": "x"}));
    for (path, headers) in [("/api/session", &[][..]), ("/api/accounts", &c)] {
        let a = s.call("POST", path, headers, large.clone()).await;
        assert_eq!((a.status, a.body["error"].as_str()), (413, Some("The request is too large (over 16 KB).")), "{path}");
    }
    // A module that sets no limit has axum's.
    let a = s.call("PUT", "/api/guidelines/defaults/react", &c, Some(json!({"text": "x".repeat(2_100_000)}))).await;
    assert_eq!((a.status, a.body["error"].as_str()), (413, Some("The request is too large (over 2 MB).")));
}

#[tokio::test]
async fn many_tokens_made_at_once_stay_under_the_limit() {
    let Some(s) = Server::with_everyone("si_token_limit").await else { return };
    let cookie = s.sign_in("rex").await;
    let make = async || s.call("POST", "/api/account/tokens", &[("cookie", &cookie)], Some(json!({"name": "ci"}))).await.status;
    for _ in 0..accounts::model::MAX_TOKENS - 2 {
        assert_eq!(make().await, 201);
    }
    let mut got = futures_util::future::join_all((0..8).map(|_| make())).await;
    got.sort();
    assert_eq!(got, [201, 201, 409, 409, 409, 409, 409, 409]);
    let (n,): (i64,) = sqlx::query_as("SELECT count(*) FROM account_tokens").fetch_one(&s.pool).await.unwrap();
    assert_eq!(n, accounts::model::MAX_TOKENS);
}

/// A browser two people use: each is known there, whoever signed in last,
/// and one's own sign-ins buy no guesses at the other's.
#[tokio::test]
async fn a_shared_browser_is_known_to_each_of_its_accounts() {
    let Some(s) = Server::with_everyone("si_shared").await else { return };
    let post = async |device: &str, name: &str, password: &str| s.call("POST", "/api/session", &[("cookie", device)], Some(json!({"name": name, "password": password}))).await;
    let one = post("", "ada", PASSWORD).await.device();
    let two = post(&one, "rex", PASSWORD).await.device();
    // A new value when somebody new signs in: the one it came with may have
    // been planted by whoever knows it.
    assert_ne!(one, two);
    // Both kept waiting by a stranger.
    for name in ["ada", "rex"] {
        for _ in 0..5 {
            post("", name, "wrong wrong wrong").await;
        }
        assert_eq!(post("", name, PASSWORD).await.status, 429, "{name}");
        let a = post(&two, name, PASSWORD).await;
        assert_eq!((a.status, a.device()), (200, two.clone()), "{name}");
    }
    let mut last = 0;
    for _ in 0..12 {
        last = post(&two, "ada", "wrong wrong wrong").await.status;
        assert_eq!(post(&two, "rex", PASSWORD).await.status, 200);
    }
    assert_eq!(last, 429);
}

/// What was written is in the audit log also when reading it back, or what
/// follows it, fails.
#[tokio::test]
async fn a_change_that_was_written_is_logged_whatever_comes_after() {
    let Some(pool) = accounts::pool_in("si_written").await else { return };
    // Broken on purpose below, so made anew each time.
    let clean = async || {
        sqlx::query("DROP SCHEMA IF EXISTS si_written CASCADE").execute(&pool).await.unwrap();
    };
    clean().await;
    let s = Server::with_everyone("si_written").await.unwrap();
    let cookie = s.sign_in("ada").await;
    let c = [("cookie", cookie.as_str())];
    let id = uuid::Uuid::from_u128(7);
    sqlx::query("INSERT INTO repositories (id, full_name) VALUES ($1, 'ann/shop')").bind(id).execute(&s.pool).await.unwrap();
    let breaks = async |name: &str, on: &str, what: &str| {
        let sql = format!("CREATE FUNCTION {name}() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN {what}; RETURN NULL; END $$; CREATE TRIGGER {name} AFTER {on} EXECUTE FUNCTION {name}();");
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(&s.pool).await.unwrap();
    };
    breaks("no_sweep", "DELETE ON audit_log", "RAISE EXCEPTION 'made to fail'").await;
    let a = s.call("PUT", "/api/audit/retention", &c, Some(json!({"keep_days": 60}))).await;
    assert_eq!((a.status, a.body), (200, json!({"keep_days": 60, "removed": null})));
    breaks("no_repository", "UPDATE ON repositories", "DELETE FROM repositories").await;
    let a = s.call("PUT", &format!("/api/repositories/{id}"), &c, Some(json!({"auto_post": true}))).await;
    assert_eq!(a.status, 404, "{}", a.body);
    breaks("no_reviews", "UPDATE ON settings", "ALTER TABLE reviews RENAME TO gone").await;
    let a = s.call("PUT", "/api/settings", &c, Some(json!({"max_concurrent_reviews": 2}))).await;
    assert_eq!(a.status, 500, "{}", a.body);
    let log: Vec<_> = s.audit().await.into_iter().skip(4).map(|e| (e.1.unwrap(), e.2, e.3)).collect();
    let entry = |action: &str, target: &str| ("ada".to_string(), action.to_string(), target.to_string());
    assert_eq!(log, [entry("audit.retention_changed", "audit log"), entry("repository.changed", "ann/shop"), entry("settings.changed", "settings")]);
    clean().await;
}

#[tokio::test]
async fn the_last_enabled_admin_stays_even_when_two_go_at_once() {
    let Some(s) = Server::with_everyone("si_last").await else { return };
    let cookie = s.sign_in("ada").await;
    let c = [("cookie", cookie.as_str())];
    let list = s.call("GET", "/api/accounts", &c, None).await.body;
    let id = |name: &str| format!("/api/accounts/{}", list["accounts"].as_array().unwrap().iter().find(|a| a["name"] == name).unwrap()["id"].as_str().unwrap());
    let (ada, rex) = (id("ada"), id("rex"));
    for body in [json!({"role": "viewer"}), json!({"enabled": false})] {
        let a = s.call("PUT", &ada, &c, Some(body)).await;
        assert_eq!(a.status, 409, "{}", a.body);
    }
    assert_eq!(s.call("DELETE", &ada, &c, None).await.status, 409);
    for _ in 0..5 {
        assert_eq!(s.call("PUT", &rex, &c, Some(json!({"role": "admin"}))).await.status, 200);
        let (a, b) = tokio::join!(s.call("PUT", &ada, &c, Some(json!({"role": "viewer"}))), s.call("PUT", &rex, &c, Some(json!({"role": "viewer"}))));
        let mut got = [a.status, b.status];
        got.sort();
        assert!(got == [200, 409] || got == [200, 403], "{got:?}");
        sqlx::query("UPDATE accounts SET role = 'admin' WHERE name = 'ada'").execute(&s.pool).await.unwrap();
    }
    // An own password is changed only with the current one.
    assert_eq!(s.call("PUT", &ada, &c, Some(json!({"password": "another made up one"}))).await.status, 400);
    // Added, named twice, removed.
    let new = json!({"name": "New.One", "role": "viewer", "password": "another made up one"});
    let a = s.call("POST", "/api/accounts", &c, Some(new.clone())).await;
    assert_eq!(a.status, 201);
    assert!(!a.body.to_string().contains("argon2") && !a.body.to_string().contains("another made"));
    assert_eq!(s.call("POST", "/api/accounts", &c, Some(json!({"name": "new.one", "role": "admin", "password": "another made up one"}))).await.status, 409);
    assert_eq!(s.call("DELETE", &format!("/api/accounts/{}", a.body["id"].as_str().unwrap()), &c, None).await.status, 204);
}

#[tokio::test]
async fn without_an_account_only_this_machine_is_answered_and_none_is_made_over_http() {
    let Some(s) = Server::new("si_open", Front::default()).await else { return };
    let put = Some(json!({"budget_usd": 9}));
    assert_eq!(s.here("PUT", "/api/costs/budget", &[], put.clone()).await.status, 200);
    let me = s.here("GET", "/api/session", &[], None).await.body;
    assert_eq!((me["sign_in"].as_bool(), me["role"].as_str()), (Some(false), Some("admin")));
    // DNS rebinding: the page's own name is in Host, reads included.
    for (host, origin) in [("evil.example:8088", "http://evil.example:8088"), ("192.168.1.4:8088", "http://192.168.1.4:8088")] {
        assert_eq!(s.here("GET", "/api/costs/budget", &[("host", host), ("origin", origin), ("sec-fetch-site", "same-origin")], None).await.status, 403);
    }
    // A page elsewhere that posts to 127.0.0.1, and a proxy in front.
    assert_eq!(s.here("PUT", "/api/costs/budget", &[("origin", "https://evil.example"), ("sec-fetch-site", "cross-site")], put.clone()).await.status, 403);
    assert_eq!(s.here("GET", "/api/costs/budget", &[("x-forwarded-for", "198.51.100.9")], None).await.status, 403);
    // nginx's default: the server's inside name, from this machine; and a
    // connection from elsewhere that says it is for this machine.
    for h in ["x-real-ip", "x-forwarded-proto", "forwarded", "via"] {
        assert_eq!(s.here("GET", "/api/costs/budget", &[(h, "x")], None).await.status, 403, "{h}");
    }
    // The one exception: that the server runs, and nothing else.
    for h in [("host", "evil.example"), ("x-forwarded-for", "198.51.100.9")] {
        let a = s.call_from("198.51.100.1", "GET", "/api/health", &[h], None).await;
        assert_eq!((a.status, a.body), (200, json!({"status": "ok"})));
    }
    for from in ["198.51.100.1", "192.168.1.9", "::ffff:192.168.1.9"] {
        assert_eq!(s.call_from(from, "GET", "/api/costs/budget", &[], None).await.status, 403, "{from}");
    }
    // The first admin is not made here.
    for path in ["/api/accounts", "/api/session"] {
        let a = s.here("POST", path, &[], Some(json!({"name": "eve", "role": "admin", "password": PASSWORD}))).await;
        assert_eq!(a.status, 409, "{path}");
        assert!(a.body["error"].as_str().unwrap().contains("reviewer-server account add <name> --role admin"), "{}", a.body);
    }
    assert!(!accounts::sign_in_needed(&s.accounts).await.unwrap());
    // Recorded with no name, as there is none.
    assert_eq!(s.audit().await.iter().map(|e| (e.0.as_str(), e.1.clone(), e.2.as_str())).collect::<Vec<_>>(), [("open", None, "budget.changed")]);
    // Made by the command while it runs: from the next request on, sign in.
    accounts::command::add_for_tests(&s.pool, "ada", Role::Admin, PASSWORD).await;
    assert_eq!(s.here("GET", "/api/costs/budget", &[], None).await.status, 401);
}

#[tokio::test]
async fn the_audit_log_says_who_did_what_filters_and_forgets_only_as_told() {
    let Some(s) = Server::with_everyone("si_audit").await else { return };
    let cookie = s.sign_in("ada").await;
    let c = [("cookie", cookie.as_str())];
    let text = "- A guideline whose words must not be in the log.";
    let a = s.call("PUT", "/api/guidelines/defaults/react", &c, Some(json!({"text": text}))).await;
    assert_eq!((a.status, a.body["updated_by"].as_str()), (200, Some("ada")));
    assert_eq!(s.call("DELETE", "/api/guidelines/defaults/react", &c, None).await.status, 200);
    // Nothing to remove, a refusal, a mistake: nothing happened, no entry.
    s.call("DELETE", "/api/guidelines/defaults/react", &c, None).await;
    s.call("PUT", "/api/costs/budget", &c, Some(json!({"budget_usd": -4}))).await;
    automatic(s.accounts.clone())("review.posted", "review 1".into(), "https://example.com/pull/1".into()).await;
    let log = s.audit().await;
    assert!(!format!("{log:?}").contains("must not be in the log"));
    let seen: Vec<_> = log.iter().map(|e| (e.0.as_str(), e.1.as_deref(), e.2.as_str(), e.3.as_str())).collect();
    assert_eq!(
        seen,
        [
            ("command", None, "account.added", "ada"),
            ("command", None, "account.added", "rex"),
            ("command", None, "account.added", "vic"),
            ("sign_in", Some("ada"), "sign_in.done", "ada"),
            ("session", Some("ada"), "guidelines.changed", "default react"),
            ("session", Some("ada"), "guidelines.removed", "default react"),
            ("automatic", None, "review.posted", "review 1"),
        ]
    );
    let get = |q: &'static str| {
        let (s, c) = (&s, &c);
        async move { s.call("GET", &format!("/api/audit{q}"), c.as_slice(), None).await }
    };
    let n = |a: &Answer| a.body["entries"].as_array().unwrap().len();
    assert_eq!(n(&get("?who=ADA").await), 3);
    assert_eq!(n(&get("?who=automatic").await), 1);
    assert_eq!(n(&get("?action=account.added&about=re").await), 1);
    // Paging: older than the last one seen.
    let first = get("?limit=4").await;
    assert_eq!((n(&first), first.body["next"].is_i64()), (4, true));
    let rest = s.call("GET", &format!("/api/audit?limit=4&before={}", first.body["next"]), &c, None).await;
    assert_eq!((n(&rest), rest.body["next"].is_null()), (3, true));
    assert_eq!(get("?limit=x").await.status, 400);
    // No route changes an entry; the retention removes the old ones only when set.
    for m in ["PUT", "DELETE", "POST", "PATCH"] {
        assert_eq!(s.call(m, "/api/audit", &c, None).await.status, 405, "{m}");
    }
    sqlx::query("UPDATE audit_log SET at = now() - interval '40 days' WHERE action = 'account.added'").execute(&s.pool).await.unwrap();
    assert_eq!(get("/retention").await.body, json!({"keep_days": null}));
    let a = s.call("PUT", "/api/audit/retention", &c, Some(json!({"keep_days": 30}))).await;
    assert_eq!((a.status, a.body["removed"].as_i64()), (200, Some(3)));
    let log = s.audit().await;
    assert_eq!((log.len(), log.last().unwrap().2.as_str(), log.last().unwrap().4.as_str()), (5, "audit.retention_changed", "kept: everything before, 30 days now; 3 older entries removed"));
    // Nobody removes what they have just done, nor that they shortened it.
    for days in [0, 1, 29] {
        assert_eq!(s.call("PUT", "/api/audit/retention", &c, Some(json!({"keep_days": days}))).await.status, 400);
    }
    sqlx::query("UPDATE audit_log SET at = now() - interval '4000 days'").execute(&s.pool).await.unwrap();
    assert_eq!(s.call("PUT", "/api/audit/retention", &c, Some(json!({"keep_days": 31}))).await.body["removed"], 4);
    assert_eq!(s.call("PUT", "/api/audit/retention", &c, Some(json!({"keep_days": 31}))).await.status, 200);
    let log: Vec<_> = s.audit().await.into_iter().map(|e| (e.1.unwrap(), e.2, e.4)).collect();
    let entry = |detail: &str| ("ada".to_string(), "audit.retention_changed".to_string(), detail.to_string());
    assert_eq!(log, [entry("kept: everything before, 30 days now; 3 older entries removed"), entry("kept: 30 days before, 31 days now; 4 older entries removed")]);
}

/// A stand-in for GitHub: `o/r` #1 open at `head`.
async fn one_pull(head: &'static str) -> String {
    let app = axum::Router::new().route(
        "/repos/o/r/pulls/1",
        axum::routing::get(move || async move {
            axum::Json(json!({"number": 1, "title": "t", "state": "open", "user": {"login": "ann"}, "draft": false, "html_url": "https://github.com/o/r/pull/1", "head": {"sha": head.repeat(40), "ref": "f"}, "base": {"ref": "main"}, "created_at": "2026-12-22T00:00:00Z", "updated_at": "2026-12-22T00:00:00Z"}))
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    at
}

#[tokio::test]
async fn the_rest_of_a_cut_review_is_queued_by_a_reviewer_once_and_only_from_the_newest() {
    let (now, moved) = (one_pull("a").await, one_pull("b").await);
    let Some(s) = Server::with_config("si_rest", Front::default(), &now).await else { return };
    let everyone = || async {
        for (name, role) in [("ada", Role::Admin), ("rex", Role::Reviewer), ("vic", Role::Viewer)] {
            accounts::command::add_for_tests(&s.pool, name, role, PASSWORD).await;
        }
    };
    everyone().await;
    sqlx::query("TRUNCATE reviews, repositories CASCADE").execute(&s.pool).await.unwrap();
    let repo = uuid::Uuid::new_v4();
    sqlx::query("INSERT INTO repositories (id, full_name) VALUES ($1, 'o/r')").bind(repo).execute(&s.pool).await.unwrap();
    let review = |left: bool, ago: i32| {
        let pool = s.pool.clone();
        async move {
            let id = uuid::Uuid::new_v4();
            let left_out = if left { json!([{"file": "b.md", "why": "documentation"}]) } else { json!([]) };
            let result = json!({"status": if left { "incomplete" } else { "complete" }, "scope": "s", "files_reviewed": ["a.rs"], "skipped": [], "dropped": 0, "checked": true, "findings": [], "guidelines": {"source": "default", "stacks": [], "defaults": [], "notice": null},
                "cut": {"limit": {"usd": 0.5}, "used": 0.4, "files": 2, "reviewed": 1, "taken": [], "left_out": left_out, "unchecked": 0}});
            let request = json!({"repo": null, "base": null, "head": null, "diff_file": null, "guidelines": null, "checks": true, "pull_repo": "o/r", "pull_number": 1});
            sqlx::query("INSERT INTO reviews (id, status, request, result, repository_id, pr_number, head_sha, created_at, finished_at) VALUES ($1, 'done', $2, $3, $4, 1, $5, now() - make_interval(mins => $6), now() - make_interval(mins => $6))")
                .bind(id).bind(request).bind(result).bind(repo).bind("a".repeat(40)).bind(ago).execute(&pool).await.unwrap();
            id
        }
    };
    let (rex, vic) = (s.sign_in("rex").await, s.sign_in("vic").await);
    let ask = |server: &Server, id: uuid::Uuid, who: &str| {
        let (app, who) = (Server { app: server.app.clone(), accounts: server.accounts.clone(), pool: server.pool.clone() }, who.to_string());
        async move {
            let a = app.call("POST", &format!("/api/reviews/{id}/rest"), &[("cookie", &who)], Some(json!({}))).await;
            (a.status, a.body["error"].as_str().unwrap_or_default().to_string(), a.body)
        }
    };
    let ceiling = |id: uuid::Uuid| { let (s, vic) = (&s, &vic); async move { s.call("GET", &format!("/api/reviews/{id}"), &[("cookie", vic)], None).await.body["ceiling"].clone() } };
    let whole = review(false, 30).await;
    assert!(ask(&s, whole, &rex).await.1.contains("left no file out"));
    let cut = review(true, 20).await;
    assert_eq!(ask(&s, cut, &vic).await.0, 403);
    assert_eq!(ask(&s, uuid::Uuid::new_v4(), &rex).await.0, 404);
    let c = ceiling(cut).await;
    assert_eq!((c["can_review_rest"].as_bool(), c["why_not"].is_null()), (Some(true), true), "{c}");
    // The pull request moved on, as only GitHub knows.
    let elsewhere = Server::with_config("si_rest", Front::default(), &moved).await.unwrap();
    everyone().await;
    let (rex, vic) = (s.sign_in("rex").await, s.sign_in("vic").await);
    let (status, why, _) = ask(&elsewhere, cut, &rex).await;
    assert!(status == 409 && why.contains("new commits since this review"), "{why}");
    // Queued, as the rest of it; then once only.
    let (status, _, body) = ask(&s, cut, &rex).await;
    assert_eq!((status, body["rest"].as_bool(), body["status"].as_str(), body["follows"].as_str().map(str::to_string)), (201, Some(true), Some("queued"), Some(cut.to_string())), "{body}");
    assert_eq!(s.audit().await.last().map(|a| (a.1.clone().unwrap(), a.2.clone())), Some(("rex".into(), "review.started".into())));
    assert_eq!(ask(&s, cut, &rex).await.0, 409);
    let c = s.call("GET", &format!("/api/reviews/{cut}"), &[("cookie", &vic)], None).await.body["ceiling"].clone();
    assert!(c["can_review_rest"] == false && c["why_not"].as_str().unwrap().contains("queued or running"), "{c}");
    sqlx::query("DELETE FROM reviews WHERE status = 'queued'").execute(&s.pool).await.unwrap();
    // A newer review finished: the rest is reviewed from that one.
    review(true, 5).await;
    let (status, why, _) = ask(&s, cut, &rex).await;
    assert!(status == 409 && why.contains("newer review"), "{why}");
    sqlx::query("DELETE FROM repositories").execute(&s.pool).await.unwrap();
    let (status, why, _) = ask(&s, cut, &rex).await;
    assert!(status == 409 && why.contains("repository was removed"), "{why}");
}

#[tokio::test]
async fn the_websocket_checks_the_sign_in_and_the_page_and_ends_with_the_session() {
    use futures_util::StreamExt;
    use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Error, Message as Ws};
    let Some(s) = Server::with_everyone("si_ws").await else { return };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = s.app.clone();
    tokio::spawn(async move { axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>()).await.unwrap() });
    let open = |headers: Vec<(&'static str, String)>| async move {
        let mut req = format!("ws://{addr}/api/events").into_client_request().unwrap();
        for (k, v) in headers {
            req.headers_mut().insert(k, v.parse().unwrap());
        }
        tokio_tungstenite::connect_async(req).await.map(|(ws, _)| ws)
    };
    let refused = |r: Result<_, Error>| match r {
        Err(Error::Http(res)) => res.status().as_u16(),
        Err(e) => panic!("{e}"),
        Ok(_) => 0,
    };
    let ours = format!("http://{addr}");
    let cookie = s.sign_in("vic").await;
    assert_eq!(refused(open(vec![("origin", ours.clone())]).await), 401);
    assert_eq!(refused(open(vec![("origin", "https://evil.example".into()), ("cookie", cookie.clone())]).await), 403);
    let token = s.token("rex").await;
    let mut by_cookie = open(vec![("origin", ours.clone()), ("cookie", cookie.clone())]).await.unwrap();
    let mut by_token = open(vec![("authorization", token)]).await.unwrap();
    for ws in [&mut by_cookie, &mut by_token] {
        assert!(matches!(ws.next().await, Some(Ok(Ws::Text(_)))));
    }
    // Signing out closes that person's, at once and as "signed out".
    assert_eq!(s.call("DELETE", "/api/session", &[("cookie", &cookie)], None).await.status, 204);
    let closed = tokio::time::timeout(Duration::from_secs(2), by_cookie.next()).await.expect("closed in time");
    assert!(matches!(&closed, Some(Ok(Ws::Close(Some(f)))) if u16::from(f.code) == 4401), "{closed:?}");
    assert!(tokio::time::timeout(Duration::from_millis(300), by_token.next()).await.is_err(), "another person's stays open");
    // Disabled behind this process's back (the command): noticed within seconds.
    sqlx::query("UPDATE accounts SET enabled = false WHERE name = 'rex'").execute(&s.pool).await.unwrap();
    let closed = tokio::time::timeout(Duration::from_secs(8), by_token.next()).await.expect("closed in time");
    assert!(matches!(closed, Some(Ok(Ws::Close(_)))), "{closed:?}");
}
