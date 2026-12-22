//! The accounts module (decision 0036): local accounts with a name and a
//! password, their roles, sessions for the page and personal API tokens for
//! scripts and other clients, the sign-in throttle, and the audit log. No
//! outside sign-in service.
//!
//! Routes (under `/api`): `GET|POST|DELETE /session` (is sign-in needed and
//! who is signed in; sign in; sign out), `GET /account`, `PUT
//! /account/password`, `DELETE /account/sessions`, `GET|POST
//! /account/tokens`, `DELETE /account/tokens/{id}` (one's own), `GET|POST
//! /accounts`, `GET|PUT|DELETE /accounts/{id}`, `GET /audit`, `GET|PUT
//! /audit/retention` (an admin's). Tables: `accounts`, `account_sessions`,
//! `account_tokens`, `account_devices`, `sign_in_throttle`, `audit_log`,
//! `audit_settings` (6000-6999).
//!
//! What it offers, to the shell only (no other module imports it): who a
//! request comes from (`identify`), whether sign-in is needed
//! (`sign_in_needed`), when a sign-in ends (`ended`), writing the audit log
//! (`record`), and the commands on the server's machine (`command`). The
//! shell's guard (`server/guard.rs`) does the checking, for every module.
//! It is always on: a list of modules cannot leave it out.

mod api;
pub mod command;
mod cookies;
mod db;
pub mod model;
mod secrets;
mod throttle;

pub use db::NewEntry;
pub use model::FIRST_ADMIN;

use crate::platform::log;
use crate::server::access::{Log, Role, Route};
use crate::server::http::{with_body_limit, ApiError};
use crate::server::module::Module;
use crate::shared::types::Material;
use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::{header, HeaderMap, StatusCode};
use axum::routing::{delete, get, put};
use axum::Router;
use sqlx::migrate::Migrator;
use sqlx::PgPool;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::broadcast;
use tokio::time::Instant;
use uuid::Uuid;

/// What the shell needs to switch the module on.
pub static MODULE: Module = Module {
    id: "accounts",
    material: Material::General,
    order: 9,
    name: "Accounts",
    pages: &["/account", "/accounts", "/audit"],
    routes: ROUTES,
    migrations: &MIGRATIONS,
    bridges: &[],
};

const ROUTES: &[Route] = &[
    Route::open("GET", "/session", Log::No("a read")),
    Route::open("POST", "/session", Log::No("the handler writes it, failed or not: sign_in.done, sign_in.failed")),
    Route::delete("/session", Role::Viewer, Log::As("sign_out.done")),
    Route::get("/account", Role::Viewer),
    Route::put("/account/password", Role::Viewer, Log::As("account.password_changed")),
    Route::delete("/account/sessions", Role::Viewer, Log::As("sign_out.everywhere")),
    Route::get("/account/tokens", Role::Viewer),
    Route::post("/account/tokens", Role::Viewer, Log::As("token.made")),
    Route::delete("/account/tokens/{id}", Role::Viewer, Log::As("token.revoked")),
    Route::get("/accounts", Role::Admin),
    Route::post("/accounts", Role::Admin, Log::As("account.added")),
    Route::get("/accounts/{id}", Role::Admin),
    Route::put("/accounts/{id}", Role::Admin, Log::As("account.changed")),
    Route::delete("/accounts/{id}", Role::Admin, Log::As("account.removed")),
    Route::get("/audit", Role::Admin),
    Route::get("/audit/retention", Role::Admin),
    Route::put("/audit/retention", Role::Admin, Log::As("audit.retention_changed")),
];

/// Its tables: `migrations/*.sql`, versions 6000-6999.
static MIGRATIONS: Migrator = sqlx::migrate!("src/modules/accounts/migrations");

/// How often an open WebSocket's sign-in is looked at again, for what this
/// process did not do itself (the command, an expiry, another client).
const LOOK_AGAIN: Duration = Duration::from_secs(5);

/// How long one stays open while its sign-in cannot be looked at.
const UNCONFIRMED: Duration = Duration::from_secs(60);

/// The module's own state.
pub struct AccountsState {
    pub pool: PgPool,
    /// The server is reached over https: its cookies are `Secure`.
    secure: bool,
    /// An account exists; once true it stays so.
    exists: AtomicBool,
    /// An account whose sessions or tokens may have ended.
    ended: broadcast::Sender<Uuid>,
}

/// How a caller signed in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Via {
    Session(Vec<u8>),
    Token { id: Uuid, name: String, hash: Vec<u8> },
}

/// The signed-in person a request comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caller {
    pub id: Uuid,
    pub name: String,
    pub role: Role,
    epoch: i32,
    pub via: Via,
}

impl<S: Send + Sync> FromRequestParts<S> for Caller {
    type Rejection = ApiError;

    /// Put there by the guard for a signed-in request.
    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, ApiError> {
        parts.extensions.get::<Caller>().cloned().ok_or_else(no_accounts)
    }
}

/// The answer where an account is needed and the server has none.
fn no_accounts() -> ApiError {
    ApiError::new(StatusCode::CONFLICT, format!("This server has no account yet, so nobody signs in. {FIRST_ADMIN}"))
}

pub fn state(pool: PgPool, secure: bool) -> Arc<AccountsState> {
    Arc::new(AccountsState { pool, secure, exists: AtomicBool::new(false), ended: broadcast::channel(256).0 })
}

/// The state, and the hourly removal of what has passed its limit.
pub fn start(pool: PgPool, secure: bool) -> Arc<AccountsState> {
    let state = state(pool, secure);
    let sweeping = state.clone();
    tokio::spawn(async move {
        let mut every = tokio::time::interval(Duration::from_secs(3600));
        loop {
            every.tick().await;
            for (what, done) in [("sessions", db::sweep(&sweeping.pool).await), ("counts", throttle::sweep(&sweeping.pool).await), ("audit log", db::sweep_audit(&sweeping.pool).await.map(|_| ()))] {
                if let Err(e) = done {
                    log::warn("accounts.sweep_failed", "removing what has passed its limit failed").word("what", what).reason(e).write();
                }
            }
        }
    });
    state
}

pub fn router(state: Arc<AccountsState>) -> Router {
    let routes = Router::new()
        .route("/session", get(api::session).post(api::sign_in).delete(api::sign_out))
        .route("/account", get(api::own))
        .route("/account/password", put(api::change_password))
        .route("/account/sessions", delete(api::sign_out_everywhere))
        .route("/account/tokens", get(api::tokens).post(api::make_token))
        .route("/account/tokens/{id}", delete(api::revoke_token))
        .route("/accounts", get(api::list).post(api::add))
        .route("/accounts/{id}", get(api::one).put(api::change).delete(api::remove))
        .route("/audit", get(api::audit))
        .route("/audit/retention", get(api::retention).put(api::set_retention));
    with_body_limit(routes, model::MAX_BODY_BYTES).with_state(state)
}

/// Whether an account exists, so everyone must sign in. Asked again on
/// every request until it does: the command may make the first one while
/// the server runs.
pub async fn sign_in_needed(state: &AccountsState) -> sqlx::Result<bool> {
    if state.exists.load(Ordering::Relaxed) {
        return Ok(true);
    }
    let any = db::any(&state.pool).await?;
    if any {
        state.exists.store(true, Ordering::Relaxed);
    }
    Ok(any)
}

/// Who a request comes from: its bearer token when it has an
/// `Authorization` header (then nothing else counts, not even a good
/// cookie), else its session cookie. `None`: nobody.
pub async fn identify(state: &AccountsState, headers: &HeaderMap) -> sqlx::Result<Option<Caller>> {
    if headers.contains_key(header::AUTHORIZATION) {
        let Some(token) = bearer(headers) else { return Ok(None) };
        return db::token(&state.pool, &secrets::sha256(token), true).await;
    }
    match cookies::read(headers, cookies::SESSION, state.secure) {
        Some(id) => db::session(&state.pool, &secrets::sha256(&id), true).await,
        None => Ok(None),
    }
}

/// The one token of the one `Authorization: Bearer` header.
fn bearer(headers: &HeaderMap) -> Option<&str> {
    let mut all = headers.get_all(header::AUTHORIZATION).iter();
    let (first, None) = (all.next()?, all.next()) else { return None };
    let (scheme, token) = first.to_str().ok()?.split_once(' ')?;
    let token = token.trim();
    (scheme.eq_ignore_ascii_case("bearer") && token.starts_with(secrets::TOKEN_PREFIX) && token.len() <= 100).then_some(token)
}

/// Waits until the caller's session or token is good no more, or, for a
/// caller from before there were accounts (`None`), until there is one. At
/// once for what this process ends, within seconds for the rest. When that
/// cannot be read it counts as ended after a minute, or as soon as something
/// of the account's was ended here.
pub async fn ended(state: &AccountsState, caller: Option<Caller>) {
    ended_within(state, caller, LOOK_AGAIN, UNCONFIRMED).await;
}

async fn still_good(state: &AccountsState, caller: Option<&Caller>) -> sqlx::Result<bool> {
    match caller.map(|c| &c.via) {
        None => sign_in_needed(state).await.map(|needed| !needed),
        Some(Via::Session(hash)) => db::session(&state.pool, hash, false).await.map(|c| c.is_some()),
        Some(Via::Token { hash, .. }) => db::token(&state.pool, hash, false).await.map(|c| c.is_some()),
    }
}

async fn ended_within(state: &AccountsState, caller: Option<Caller>, look_again: Duration, unconfirmed: Duration) {
    let mut heard = state.ended.subscribe();
    // The guard has just looked.
    let mut close_at = Instant::now() + unconfirmed;
    // Something of the account's was ended here, probably this.
    let mut named = false;
    loop {
        // A database that does not answer at all is waited for no longer.
        let patience = if named { close_at.min(Instant::now() + look_again) } else { close_at };
        match tokio::time::timeout_at(patience, still_good(state, caller.as_ref())).await {
            Ok(Ok(true)) => (close_at, named) = (Instant::now() + unconfirmed, false),
            Ok(Ok(false)) => return,
            Ok(Err(e)) => log::warn("accounts.read_failed", "whether a sign-in still holds could not be read").reason(e).write(),
            Err(_) => {}
        }
        if named || Instant::now() >= close_at {
            log::warn("accounts.connection_closed", "a live connection is closed: its sign-in could not be confirmed").write();
            return;
        }
        let again = tokio::time::sleep(look_again);
        tokio::pin!(again);
        loop {
            tokio::select! {
                _ = &mut again => break,
                id = heard.recv() => match id {
                    Ok(id) if caller.as_ref().is_some_and(|c| c.id != id) => {}
                    Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {
                        named = true;
                        break;
                    }
                    Err(broadcast::error::RecvError::Closed) => return,
                },
            }
        }
    }
}

/// Writes one entry of the audit log. What it tells of has happened, so a
/// failure to write is logged, not answered.
pub async fn record(state: &AccountsState, entry: NewEntry) {
    write(&state.pool, entry).await;
}

/// Entries are names and ids; anything longer is cut.
const LONGEST: usize = 500;

async fn write(pool: &PgPool, mut entry: NewEntry) {
    for text in [&mut entry.target, &mut entry.detail] {
        if text.chars().count() > LONGEST {
            *text = text.chars().take(LONGEST - 1).collect::<String>() + "…";
        }
        text.retain(|c| c != '\0');
    }
    if let Err(e) = db::write(pool, &entry).await {
        log::error("audit.write_failed", "an audit log entry could not be written").action(&entry.action).reason(e).write();
    }
}

/// A schema of its own in the scratch database, with this module's tables,
/// so a test knows which accounts there are.
#[cfg(test)]
pub async fn pool_in(schema: &'static str) -> Option<PgPool> {
    use std::io::Write;
    use std::str::FromStr;
    let Ok(url) = std::env::var("REVIEWER_TEST_DATABASE_URL") else {
        // Not eprintln!, which the test runner keeps to itself when a test passes.
        let _ = writeln!(std::io::stderr(), "skipped, REVIEWER_TEST_DATABASE_URL is not set: {}", std::thread::current().name().unwrap_or(schema));
        return None;
    };
    let own = sqlx::postgres::PgConnectOptions::from_str(&url).unwrap().options([("search_path", schema)]);
    let pool = PgPool::connect_with(own).await.unwrap();
    let mut tx = pool.begin().await.unwrap();
    // Tests start at once: one makes it.
    sqlx::query("SELECT pg_advisory_xact_lock(6001, 2)").execute(&mut *tx).await.unwrap();
    sqlx::query(sqlx::AssertSqlSafe(format!("CREATE SCHEMA IF NOT EXISTS {schema}"))).execute(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
    let mut migrator = Migrator::with_migrations(MIGRATIONS.iter().cloned().collect());
    migrator.set_ignore_missing(true).run(&pool).await.unwrap();
    Some(pool)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The scratch database, in a schema of this module's own (its tests
    /// need to know which accounts there are); `None` without
    /// `REVIEWER_TEST_DATABASE_URL`.
    pub(super) async fn pool() -> Option<PgPool> {
        pool_in("accounts_unit").await
    }

    /// While the database does not answer, an open connection is not open
    /// for good: closed after a bounded time, and at once when something of
    /// the account's was ended here.
    #[tokio::test]
    async fn a_sign_in_that_cannot_be_confirmed_ends() {
        let nowhere = sqlx::postgres::PgPoolOptions::new().acquire_timeout(Duration::from_millis(20)).connect_lazy("postgres://nobody@127.0.0.1:1/none").unwrap();
        let state = state(nowhere, false);
        let caller = Caller { id: Uuid::from_u128(1), name: "ada".into(), role: Role::Admin, epoch: 1, via: Via::Session(vec![1]) };
        let (look, limit) = (Duration::from_millis(50), Duration::from_millis(500));
        for who in [None, Some(caller.clone())] {
            let from = Instant::now();
            tokio::time::timeout(Duration::from_secs(5), ended_within(&state, who, look, limit)).await.expect("it ends");
            assert!(from.elapsed() >= limit, "a short outage closes nothing");
        }
        let long = Duration::from_secs(60);
        let open = ended_within(&state, Some(caller.clone()), look, long);
        tokio::pin!(open);
        // It listens from its first poll on.
        assert!(tokio::time::timeout(Duration::from_millis(20), &mut open).await.is_err());
        state.ended.send(Uuid::from_u128(2)).unwrap();
        assert!(tokio::time::timeout(Duration::from_millis(300), &mut open).await.is_err(), "another's ending closes nothing");
        state.ended.send(caller.id).unwrap();
        tokio::time::timeout(Duration::from_secs(5), open).await.expect("closed at once");
        assert_eq!((LOOK_AGAIN.as_secs(), UNCONFIRMED.as_secs()), (5, 60));
    }

    #[test]
    fn one_bearer_token_of_our_shape_is_read() {
        let of = |values: &[&str]| {
            let mut h = HeaderMap::new();
            for v in values {
                h.append(header::AUTHORIZATION, v.parse().unwrap());
            }
            bearer(&h).map(str::to_owned)
        };
        assert_eq!(of(&["Bearer rvw_ab"]), Some("rvw_ab".into()));
        assert_eq!(of(&["bearer  rvw_ab"]), Some("rvw_ab".into()));
        for bad in [&["Basic rvw_ab"][..], &["Bearer ab"], &["rvw_ab"], &["Bearer rvw_ab", "Bearer rvw_cd"], &[]] {
            assert_eq!(of(bad), None, "{bad:?}");
        }
    }
}
