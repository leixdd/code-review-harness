//! The module's queries: the tables it owns.

use super::model::{AccountJson, AuditJson, TokenJson, DEVICE_DAYS, RETENTION_CHANGED, SESSION_DAYS, SESSION_IDLE_HOURS};
use super::{Caller, Via};
use crate::server::access::Role;
use chrono::{DateTime, Utc};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

/// An account as it is checked.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Account {
    pub id: Uuid,
    pub name: String,
    pub role: String,
    pub enabled: bool,
    pub password_hash: String,
    pub epoch: i32,
}

const ACCOUNT: &str = "SELECT id, name, role, enabled, password_hash, epoch FROM accounts";

pub async fn any(pool: &PgPool) -> sqlx::Result<bool> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM accounts)").fetch_one(pool).await
}

pub async fn by_name(pool: &PgPool, name: &str) -> sqlx::Result<Option<Account>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!("{ACCOUNT} WHERE lower(name) = lower($1)"))).bind(name).fetch_optional(pool).await
}

pub async fn by_id(pool: &PgPool, id: Uuid) -> sqlx::Result<Option<Account>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!("{ACCOUNT} WHERE id = $1"))).bind(id).fetch_optional(pool).await
}

pub async fn list(pool: &PgPool, id: Option<Uuid>) -> sqlx::Result<Vec<AccountJson>> {
    sqlx::query_as(
        "SELECT a.id, a.name, a.role, a.enabled, a.created_at, a.password_changed_at, a.last_signed_in_at,
                (SELECT count(*) FROM account_sessions s WHERE s.account_id = a.id AND s.epoch = a.epoch AND s.expires_at > now()
                    AND s.last_used_at > now() - make_interval(hours => $2)) AS sessions,
                (SELECT count(*) FROM account_tokens t WHERE t.account_id = a.id AND t.epoch = a.epoch AND (t.expires_at IS NULL OR t.expires_at > now())) AS tokens
         FROM accounts a WHERE $1::uuid IS NULL OR a.id = $1 ORDER BY lower(a.name)",
    )
    .bind(id)
    .bind(SESSION_IDLE_HOURS)
    .fetch_all(pool)
    .await
}

// ---------- Changing accounts: one at a time ----------

/// Changes to accounts take turns until the transaction ends, so "is there
/// another admin?" and "is this the first account?" are still true when
/// the change is written.
pub async fn take_turn(tx: &mut PgConnection) -> sqlx::Result<()> {
    sqlx::query("SELECT pg_advisory_xact_lock(6001, 1)").execute(tx).await.map(|_| ())
}

pub async fn any_now(tx: &mut PgConnection) -> sqlx::Result<bool> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM accounts)").fetch_one(tx).await
}

pub async fn other_admins(tx: &mut PgConnection, id: Uuid) -> sqlx::Result<i64> {
    sqlx::query_scalar("SELECT count(*) FROM accounts WHERE role = 'admin' AND enabled AND id <> $1").bind(id).fetch_one(tx).await
}

pub async fn find_now(tx: &mut PgConnection, id: Uuid) -> sqlx::Result<Option<Account>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!("{ACCOUNT} WHERE id = $1 FOR UPDATE"))).bind(id).fetch_optional(tx).await
}

/// `false`: the name is taken.
pub async fn insert(tx: &mut PgConnection, id: Uuid, name: &str, role: Role, hash: &str) -> sqlx::Result<bool> {
    let done = sqlx::query("INSERT INTO accounts (id, name, role, password_hash) VALUES ($1, $2, $3, $4) ON CONFLICT DO NOTHING").bind(id).bind(name).bind(role.name()).bind(hash).execute(tx).await?;
    Ok(done.rows_affected() == 1)
}

pub async fn set_role(tx: &mut PgConnection, id: Uuid, role: Role) -> sqlx::Result<()> {
    sqlx::query("UPDATE accounts SET role = $2 WHERE id = $1").bind(id).bind(role.name()).execute(tx).await.map(|_| ())
}

/// Disabling ends every session and token of the account.
pub async fn set_enabled(tx: &mut PgConnection, id: Uuid, enabled: bool) -> sqlx::Result<()> {
    sqlx::query("UPDATE accounts SET enabled = $2 WHERE id = $1").bind(id).bind(enabled).execute(&mut *tx).await?;
    if !enabled {
        end_everything(tx, id).await?;
    }
    Ok(())
}

/// A new password ends every session and token of the account.
pub async fn set_password(tx: &mut PgConnection, id: Uuid, hash: &str) -> sqlx::Result<()> {
    sqlx::query("UPDATE accounts SET password_hash = $2, password_changed_at = now() WHERE id = $1").bind(id).bind(hash).execute(&mut *tx).await?;
    end_everything(tx, id).await
}

/// The epoch ends them all, one being made right now included; the rows go
/// too, as nothing needs them.
async fn end_everything(tx: &mut PgConnection, id: Uuid) -> sqlx::Result<()> {
    sqlx::query("UPDATE accounts SET epoch = epoch + 1 WHERE id = $1").bind(id).execute(&mut *tx).await?;
    sqlx::query("DELETE FROM account_sessions WHERE account_id = $1").bind(id).execute(&mut *tx).await?;
    sqlx::query("DELETE FROM account_tokens WHERE account_id = $1").bind(id).execute(&mut *tx).await?;
    Ok(())
}

pub async fn delete(tx: &mut PgConnection, id: Uuid) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM accounts WHERE id = $1").bind(id).execute(tx).await.map(|_| ())
}

// ---------- Sessions and tokens ----------

#[derive(sqlx::FromRow)]
struct Found {
    id: Uuid,
    name: String,
    role: String,
    epoch: i32,
    stale: bool,
}

impl Found {
    /// An unreadable role is no role: nobody is let in on it.
    fn caller(self, via: Via) -> Option<Caller> {
        Some(Caller { id: self.id, role: Role::parse(&self.role)?, name: self.name, epoch: self.epoch, via })
    }
}

/// Who a session belongs to, while it is good: its account enabled and
/// still at its epoch, neither limit passed. Counts as a use only when
/// `touch` (an open WebSocket keeps no session alive).
pub async fn session(pool: &PgPool, hash: &[u8], touch: bool) -> sqlx::Result<Option<Caller>> {
    let found: Option<Found> = sqlx::query_as(
        "SELECT a.id, a.name, a.role, a.epoch, s.last_used_at < now() - interval '1 minute' AS stale
         FROM account_sessions s JOIN accounts a ON a.id = s.account_id AND a.epoch = s.epoch
         WHERE s.hash = $1 AND a.enabled AND s.expires_at > now() AND s.last_used_at > now() - make_interval(hours => $2)",
    )
    .bind(hash)
    .bind(SESSION_IDLE_HOURS)
    .fetch_optional(pool)
    .await?;
    let Some(found) = found else { return Ok(None) };
    if touch && found.stale {
        sqlx::query("UPDATE account_sessions SET last_used_at = now() WHERE hash = $1").bind(hash).execute(pool).await?;
    }
    Ok(found.caller(Via::Session(hash.to_vec())))
}

pub async fn token(pool: &PgPool, hash: &[u8], touch: bool) -> sqlx::Result<Option<Caller>> {
    let found: Option<(Uuid, String, String, i32, bool, Uuid, String)> = sqlx::query_as(
        "SELECT a.id, a.name, a.role, a.epoch, t.last_used_at IS NULL OR t.last_used_at < now() - interval '1 minute', t.id, t.name
         FROM account_tokens t JOIN accounts a ON a.id = t.account_id AND a.epoch = t.epoch
         WHERE t.hash = $1 AND a.enabled AND (t.expires_at IS NULL OR t.expires_at > now())",
    )
    .bind(hash)
    .fetch_optional(pool)
    .await?;
    let Some((id, name, role, epoch, stale, token_id, token_name)) = found else { return Ok(None) };
    if touch && stale {
        sqlx::query("UPDATE account_tokens SET last_used_at = now() WHERE hash = $1").bind(hash).execute(pool).await?;
    }
    Ok(Found { id, name, role, epoch, stale }.caller(Via::Token { id: token_id, name: token_name, hash: hash.to_vec() }))
}

/// A session of the account as it was at `epoch`; good only while it still is.
pub async fn insert_session(pool: &PgPool, hash: &[u8], account: Uuid, epoch: i32) -> sqlx::Result<()> {
    sqlx::query("INSERT INTO account_sessions (hash, account_id, epoch, expires_at) VALUES ($1, $2, $3, now() + make_interval(days => $4))")
        .bind(hash)
        .bind(account)
        .bind(epoch)
        .bind(SESSION_DAYS as i32)
        .execute(pool)
        .await
        .map(|_| ())
}

pub async fn signed_in(pool: &PgPool, account: Uuid) -> sqlx::Result<()> {
    sqlx::query("UPDATE accounts SET last_signed_in_at = now() WHERE id = $1").bind(account).execute(pool).await.map(|_| ())
}

pub async fn end_session(pool: &PgPool, hash: &[u8]) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM account_sessions WHERE hash = $1").bind(hash).execute(pool).await.map(|_| ())
}

pub async fn end_sessions(pool: &PgPool, account: Uuid) -> sqlx::Result<u64> {
    Ok(sqlx::query("DELETE FROM account_sessions WHERE account_id = $1").bind(account).execute(pool).await?.rows_affected())
}

const TOKEN: &str = "SELECT t.id, t.name, t.created_at, t.expires_at, t.last_used_at, COALESCE(t.expires_at <= now(), false) AS expired
     FROM account_tokens t JOIN accounts a ON a.id = t.account_id AND a.epoch = t.epoch";

pub async fn tokens(pool: &PgPool, account: Uuid) -> sqlx::Result<Vec<TokenJson>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!("{TOKEN} WHERE t.account_id = $1 ORDER BY t.created_at DESC"))).bind(account).fetch_all(pool).await
}

/// As many as `tokens` lists; with the account's row locked (`find_now`)
/// none is added meanwhile.
pub async fn tokens_now(tx: &mut PgConnection, account: Uuid) -> sqlx::Result<i64> {
    sqlx::query_scalar("SELECT count(*) FROM account_tokens t JOIN accounts a ON a.id = t.account_id AND a.epoch = t.epoch WHERE a.id = $1").bind(account).fetch_one(tx).await
}

pub async fn insert_token(tx: &mut PgConnection, id: Uuid, hash: &[u8], caller: &Caller, name: &str, expires_at: Option<DateTime<Utc>>) -> sqlx::Result<TokenJson> {
    sqlx::query("INSERT INTO account_tokens (id, hash, account_id, epoch, name, expires_at) VALUES ($1, $2, $3, $4, $5, $6)")
        .bind(id)
        .bind(hash)
        .bind(caller.id)
        .bind(caller.epoch)
        .bind(name)
        .bind(expires_at)
        .execute(&mut *tx)
        .await?;
    sqlx::query_as(sqlx::AssertSqlSafe(format!("{TOKEN} WHERE t.id = $1"))).bind(id).fetch_one(tx).await
}

/// The name of the token revoked, when it was there and the account's.
pub async fn delete_token(pool: &PgPool, account: Uuid, id: Uuid) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar("DELETE FROM account_tokens WHERE id = $1 AND account_id = $2 RETURNING name").bind(id).bind(account).fetch_optional(pool).await
}

// ---------- Browsers signed in from before ----------

/// Whether this browser has signed in to this account before.
pub async fn device_of(pool: &PgPool, hash: &[u8], account: Uuid) -> sqlx::Result<bool> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM account_devices WHERE hash = $1 AND account_id = $2 AND last_used_at > now() - make_interval(days => $3))")
        .bind(hash)
        .bind(account)
        .bind(DEVICE_DAYS)
        .fetch_one(pool)
        .await
}

pub async fn remember_device(pool: &PgPool, hash: &[u8], account: Uuid) -> sqlx::Result<()> {
    sqlx::query("INSERT INTO account_devices (hash, account_id) VALUES ($1, $2) ON CONFLICT (hash, account_id) DO UPDATE SET last_used_at = now()").bind(hash).bind(account).execute(pool).await.map(|_| ())
}

/// The browser's cookie changes from `old` to `new`: the accounts it was
/// known to know it still.
pub async fn device_renewed(pool: &PgPool, old: &[u8], new: &[u8]) -> sqlx::Result<()> {
    sqlx::query("INSERT INTO account_devices (hash, account_id, last_used_at) SELECT $2, account_id, last_used_at FROM account_devices WHERE hash = $1 ON CONFLICT DO NOTHING").bind(old).bind(new).execute(pool).await.map(|_| ())
}

// ---------- The audit log ----------

/// One entry to write.
#[derive(Debug, Clone, Default)]
pub struct NewEntry {
    pub actor_id: Option<Uuid>,
    pub actor_name: Option<String>,
    pub how: &'static str,
    pub token_name: Option<String>,
    pub action: String,
    pub target: String,
    pub detail: String,
    pub address: Option<String>,
}

pub async fn write(pool: &PgPool, e: &NewEntry) -> sqlx::Result<()> {
    sqlx::query("INSERT INTO audit_log (actor_id, actor_name, how, token_name, action, target, detail, address) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)")
        .bind(e.actor_id)
        .bind(&e.actor_name)
        .bind(e.how)
        .bind(&e.token_name)
        .bind(&e.action)
        .bind(&e.target)
        .bind(&e.detail)
        .bind(&e.address)
        .execute(pool)
        .await
        .map(|_| ())
}

/// What the page asks for; `before`: entries older than this one.
#[derive(Debug, Clone, Default)]
pub struct Filter {
    pub who: Option<String>,
    pub action: Option<String>,
    pub about: Option<String>,
    pub before: Option<i64>,
}

pub async fn audit(pool: &PgPool, f: &Filter, limit: i64) -> sqlx::Result<Vec<AuditJson>> {
    sqlx::query_as(
        "SELECT id, at, actor_id, actor_name AS actor, how, token_name AS token, action, target, detail, address FROM audit_log
         WHERE ($1::text IS NULL OR lower(actor_name) = lower($1) OR (lower($1) = 'automatic' AND how = 'automatic'))
           AND ($2::text IS NULL OR action = $2)
           AND ($3::text IS NULL OR position(lower($3) IN lower(target || ' ' || detail)) > 0)
           AND ($4::bigint IS NULL OR id < $4)
         ORDER BY id DESC LIMIT $5",
    )
    .bind(&f.who)
    .bind(&f.action)
    .bind(&f.about)
    .bind(f.before)
    .bind(limit)
    .fetch_all(pool)
    .await
}

pub async fn keep_days(pool: &PgPool) -> sqlx::Result<Option<i32>> {
    sqlx::query_scalar("SELECT keep_days FROM audit_settings").fetch_one(pool).await
}

/// The value it replaces.
pub async fn set_keep_days(pool: &PgPool, days: Option<i32>) -> sqlx::Result<Option<i32>> {
    let mut tx = pool.begin().await?;
    let was = sqlx::query_scalar("SELECT keep_days FROM audit_settings FOR UPDATE").fetch_one(&mut *tx).await?;
    sqlx::query("UPDATE audit_settings SET keep_days = $1").bind(days).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(was)
}

/// Removes the audit entries past the retention, when one is set. The
/// changes of the retention itself stay for good: who shortened it, when,
/// and from what.
pub async fn sweep_audit(pool: &PgPool) -> sqlx::Result<u64> {
    Ok(sqlx::query("DELETE FROM audit_log USING audit_settings s WHERE s.keep_days IS NOT NULL AND at < now() - make_interval(days => s.keep_days) AND action <> $1").bind(RETENTION_CHANGED).execute(pool).await?.rows_affected())
}

/// Sessions and browsers past their limits. An expired token stays listed
/// for 30 days, so its owner sees why a script stopped.
pub async fn sweep(pool: &PgPool) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM account_sessions WHERE expires_at < now() OR last_used_at < now() - make_interval(hours => $1)").bind(SESSION_IDLE_HOURS).execute(pool).await?;
    sqlx::query("DELETE FROM account_tokens WHERE expires_at < now() - interval '30 days'").execute(pool).await?;
    sqlx::query("DELETE FROM account_devices WHERE last_used_at < now() - make_interval(days => $1)").bind(DEVICE_DAYS).execute(pool).await?;
    Ok(())
}
