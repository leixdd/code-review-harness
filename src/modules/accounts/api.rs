//! The accounts module's handlers. Who may call them was checked by the
//! shell's guard; what they did is written to the audit log by it too, with
//! the names they put in the `Note`. Signing in writes its own entries,
//! failed ones included.

use super::model::{self, AccountChange, NewAccount, NewPassword, NewToken, Retention, SignIn};
use super::throttle::{self, Attempt, Key};
use super::{cookies, db, no_accounts, secrets, AccountsState, Caller, NewEntry, Via};
use crate::platform::log;
use crate::server::access::{Actor, ClientAddress, Note, Role};
use crate::server::http::{ApiError, ApiJson};
use axum::extract::{Extension, Path, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{AppendHeaders, IntoResponse, Response};
use axum::Json;
use chrono::Utc;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;
use uuid::Uuid;

type AppState = State<Arc<AccountsState>>;

fn secret_failed(e: String) -> ApiError {
    ApiError::internal("checking the password", e)
}

fn account_json(c: &Caller) -> Value {
    json!({"id": c.id, "name": c.name, "role": c.role})
}

fn wait_words(secs: i64) -> String {
    if secs < 120 {
        format!("{secs} seconds")
    } else {
        format!("{} minutes", (secs + 59) / 60)
    }
}

/// `GET /api/session`, open to anyone: whether signing in is needed, and
/// who this request is signed in as.
pub async fn session(State(state): AppState, caller: Option<Extension<Caller>>) -> Result<Json<Value>, ApiError> {
    let needed = super::sign_in_needed(&state).await?;
    let account = caller.map(|Extension(c)| account_json(&c));
    Ok(Json(json!({
        "sign_in": needed,
        "account": account,
        // What this caller may do now: everything while there is no account.
        "role": if needed { account.as_ref().map(|a| a["role"].clone()) } else { Some(json!(Role::Admin)) },
        "notice": (!needed).then(|| format!("No sign-in: this server answers only on its own machine. {}", model::FIRST_ADMIN)),
    })))
}

fn too_many(secs: i64) -> Response {
    let mut res = ApiError::new(StatusCode::TOO_MANY_REQUESTS, format!("Too many failed sign-ins. Try again in {}.", wait_words(secs))).into_response();
    res.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from(secs));
    res
}

/// Someone may be guessing: a warning, without the name, which can be a
/// password typed in the wrong field.
fn refused(message: &'static str, address: std::net::IpAddr) -> log::Line {
    log::warn("sign_in.refused", message).address(address)
}

/// `POST /api/session` `{name, password}`, open to anyone: signs in and
/// sets the session cookie (a new id every time). An unknown name, a
/// disabled account and a wrong password get the same answer after the
/// same work; the count of failures is taken before the password is looked
/// at.
pub async fn sign_in(State(state): AppState, Extension(ClientAddress(address)): Extension<ClientAddress>, headers: HeaderMap, ApiJson(asked): ApiJson<SignIn>) -> Result<Response, ApiError> {
    if !super::sign_in_needed(&state).await? {
        return Err(no_accounts());
    }
    // A name no account can have is looked up as nothing, not refused.
    let name = asked.name.trim().to_string();
    let account = if model::check_name(&name).is_ok() { db::by_name(&state.pool, &name).await? } else { None };
    let device = cookies::read(&headers, cookies::DEVICE, state.secure);
    // Asked for an unknown name too, so the time taken says nothing.
    let known = match &device {
        Some(d) => {
            let hash = secrets::sha256(d);
            db::device_of(&state.pool, &hash, account.as_ref().map(|a| a.id).unwrap_or_default()).await?.then_some(hash)
        }
        None => None,
    };
    let keys = match &known {
        Some(hash) => vec![Key::device(hash, account.as_ref().map(|a| a.id).unwrap_or_default())],
        None => vec![Key::address(address), Key::name(&name)],
    };
    // The wait each count set, for this attempt to take back.
    let mut own = Vec::new();
    for key in &keys {
        match throttle::count(&state.pool, key).await? {
            Attempt::Go { then_wait_until } => own.push(then_wait_until),
            Attempt::Wait { secs } => {
                // No password was looked at: the address is not charged for
                // a name others keep waiting.
                if *key != keys[0] {
                    throttle::forgive(&state.pool, &keys[0], own[0]).await?;
                }
                refused("a sign-in was refused: too many failed before it", address).count("wait_secs", secs).write();
                return Ok(too_many(secs));
            }
        }
    }
    // A longer password than any account has is not worth hashing whole, but
    // is still checked against something, so it takes as long.
    let too_long = asked.password.text().chars().count() > model::MAX_PASSWORD;
    let password = if too_long { secrets::Password::new("") } else { asked.password };
    let right = secrets::verify(&password, account.as_ref().map(|a| a.password_hash.clone())).await.map_err(secret_failed)?;
    let entry = |action: &str| NewEntry { how: "sign_in", action: action.into(), address: Some(address.to_string()), ..NewEntry::default() };
    let Some(account) = account.clone().filter(|a| right && !too_long && a.enabled) else {
        // Only a name that is an account's is written: people type their
        // password in the name field.
        let target = account.map(|a| a.name).unwrap_or_else(|| model::NO_ACCOUNTS_NAME.into());
        let detail = own.iter().flatten().max().map(|t| format!("the next try has to wait {}", wait_words(throttle::secs_until(*t)))).unwrap_or_default();
        super::record(&state, NewEntry { target, detail, ..entry("sign_in.failed") }).await;
        refused("a sign-in was refused: the name or the password is not right", address).write();
        return Err(ApiError::new(StatusCode::UNAUTHORIZED, model::NOT_RIGHT));
    };
    for (key, own) in keys.iter().zip(own) {
        if *key == Key::address(address) {
            throttle::forgive(&state.pool, key, own).await?;
        } else {
            throttle::clear(&state.pool, key, own).await?;
        }
    }
    // Whatever session the browser came with ends; it never becomes this one.
    if let Some(old) = cookies::read(&headers, cookies::SESSION, state.secure) {
        db::end_session(&state.pool, &secrets::sha256(&old)).await?;
    }
    let id = secrets::random().map_err(secret_failed)?;
    db::insert_session(&state.pool, &secrets::sha256(&id), account.id, account.epoch).await?;
    db::signed_in(&state.pool, account.id).await?;
    let device = match (device, &known) {
        (Some(d), Some(_)) => d,
        // A new one, never the browser's own word: somebody may have planted
        // it. Whoever else signs in here stays known under the new one.
        (old, _) => {
            let new = secrets::random().map_err(secret_failed)?;
            if let Some(old) = old {
                db::device_renewed(&state.pool, &secrets::sha256(&old), &secrets::sha256(&new)).await?;
            }
            new
        }
    };
    db::remember_device(&state.pool, &secrets::sha256(&device), account.id).await?;
    super::record(&state, NewEntry { actor_id: Some(account.id), actor_name: Some(account.name.clone()), target: account.name.clone(), ..entry("sign_in.done") }).await;
    let cookies = AppendHeaders([
        (header::SET_COOKIE, session_cookie(&state, &id)),
        (header::SET_COOKIE, cookies::set(cookies::DEVICE, &device, i64::from(model::DEVICE_DAYS) * 86_400, state.secure)),
    ]);
    Ok((cookies, Json(json!({"account": {"id": account.id, "name": account.name, "role": account.role}}))).into_response())
}

fn session_cookie(state: &AccountsState, id: &str) -> HeaderValue {
    cookies::set(cookies::SESSION, id, model::SESSION_DAYS * 86_400, state.secure)
}

fn no_session(state: &AccountsState) -> AppendHeaders<[(header::HeaderName, HeaderValue); 1]> {
    AppendHeaders([(header::SET_COOKIE, cookies::set(cookies::SESSION, "", 0, state.secure))])
}

/// `DELETE /api/session`: signs this session out.
pub async fn sign_out(State(state): AppState, caller: Caller, note: Note) -> Result<Response, ApiError> {
    let Via::Session(hash) = &caller.via else {
        return Err(ApiError::bad_request("This request uses an API token, not a session: revoke the token to end it (DELETE /api/account/tokens/{id})."));
    };
    db::end_session(&state.pool, hash).await?;
    let _ = state.ended.send(caller.id);
    note.target(&caller.name);
    Ok((StatusCode::NO_CONTENT, no_session(&state)).into_response())
}

/// `DELETE /api/account/sessions`: signs the account out in every browser;
/// its tokens stay.
pub async fn sign_out_everywhere(State(state): AppState, caller: Caller, note: Note) -> Result<Response, ApiError> {
    let n = db::end_sessions(&state.pool, caller.id).await?;
    let _ = state.ended.send(caller.id);
    note.target(&caller.name);
    note.detail(format!("{n} session{}", if n == 1 { "" } else { "s" }));
    Ok((StatusCode::NO_CONTENT, no_session(&state)).into_response())
}

/// `GET /api/account`: one's own account.
pub async fn own(State(state): AppState, caller: Caller) -> Result<Json<Value>, ApiError> {
    let account = db::list(&state.pool, Some(caller.id)).await?.pop().ok_or_else(|| ApiError::not_found("account"))?;
    let mut v = serde_json::to_value(&account).map_err(|e| ApiError::internal("writing the account", e))?;
    v["min_password"] = json!(model::MIN_PASSWORD);
    v["using"] = match &caller.via {
        Via::Session(_) => json!({"kind": "session"}),
        Via::Token { id, name, .. } => json!({"kind": "token", "id": id, "name": name}),
    };
    Ok(Json(v))
}

/// `PUT /api/account/password` `{current, new}`: ends every session and
/// token of the account; a browser that asks gets a new session.
pub async fn change_password(State(state): AppState, caller: Caller, note: Note, ApiJson(new): ApiJson<NewPassword>) -> Result<Response, ApiError> {
    // A borrowed session must not be a way to guess the password.
    let key = Key::own_password(caller.id);
    let own = match throttle::count(&state.pool, &key).await? {
        Attempt::Go { then_wait_until } => then_wait_until,
        Attempt::Wait { secs } => return Ok(too_many(secs)),
    };
    let account = db::by_id(&state.pool, caller.id).await?.ok_or_else(|| ApiError::not_found("account"))?;
    let too_long = new.current.text().chars().count() > model::MAX_PASSWORD;
    if too_long || !secrets::verify(&new.current, Some(account.password_hash)).await.map_err(secret_failed)? {
        return Err(ApiError::bad_request("The current password is not right."));
    }
    throttle::clear(&state.pool, &key, own).await?;
    model::check_password(&new.new, &caller.name).map_err(ApiError::bad_request)?;
    if new.new.text() == new.current.text() {
        return Err(ApiError::bad_request("The new password is the current one."));
    }
    let hash = secrets::hash(&new.new).await.map_err(secret_failed)?;
    let mut tx = state.pool.begin().await?;
    let now = db::find_now(&mut tx, caller.id).await?.ok_or_else(|| ApiError::not_found("account"))?;
    if now.epoch != caller.epoch {
        return Err(ApiError::new(StatusCode::CONFLICT, "The account was changed meanwhile: sign in again."));
    }
    db::set_password(&mut tx, caller.id, &hash).await?;
    tx.commit().await?;
    note.target(&caller.name);
    note.detail("its sessions and tokens ended");
    note.happened();
    let _ = state.ended.send(caller.id);
    if matches!(caller.via, Via::Token { .. }) {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    let id = secrets::random().map_err(secret_failed)?;
    db::insert_session(&state.pool, &secrets::sha256(&id), caller.id, caller.epoch + 1).await?;
    Ok((StatusCode::NO_CONTENT, AppendHeaders([(header::SET_COOKIE, session_cookie(&state, &id))])).into_response())
}

/// `GET /api/account/tokens`: one's own tokens, never the tokens themselves.
pub async fn tokens(State(state): AppState, caller: Caller) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!({"tokens": db::tokens(&state.pool, caller.id).await?})))
}

/// `POST /api/account/tokens` `{name, expires_in_days?}`: the answer has
/// the token, this once.
pub async fn make_token(State(state): AppState, caller: Caller, note: Note, ApiJson(new): ApiJson<NewToken>) -> Result<Response, ApiError> {
    // Else a token with an end could make itself one without.
    if matches!(caller.via, Via::Token { .. }) {
        return Err(ApiError::new(StatusCode::FORBIDDEN, "A token cannot make another: sign in with the password (POST /api/session) to make one."));
    }
    let name = model::check_token_name(&new.name).map_err(ApiError::bad_request)?;
    let end = model::token_end(new.expires_in_days, Utc::now()).map_err(ApiError::bad_request)?;
    // The account's row is held from the count to the insert, so many at once
    // cannot all slip under the limit.
    let mut tx = state.pool.begin().await?;
    if db::find_now(&mut tx, caller.id).await?.is_none_or(|a| a.epoch != caller.epoch) {
        return Err(ApiError::new(StatusCode::UNAUTHORIZED, "Sign in again: the account was changed meanwhile."));
    }
    if db::tokens_now(&mut tx, caller.id).await? >= model::MAX_TOKENS {
        return Err(ApiError::new(StatusCode::CONFLICT, format!("An account has at most {} tokens: revoke one first.", model::MAX_TOKENS)));
    }
    let token = format!("{}{}", secrets::TOKEN_PREFIX, secrets::random().map_err(secret_failed)?);
    let id = Uuid::new_v4();
    let made = db::insert_token(&mut tx, id, &secrets::sha256(&token), &caller, &name, end).await?;
    tx.commit().await?;
    note.happened();
    note.target(format!("{name} ({id})"));
    note.detail(end.map(|t| format!("expires {}", t.format("%Y-%m-%d"))).unwrap_or_else(|| "does not expire".into()));
    let mut v = serde_json::to_value(&made).map_err(|e| ApiError::internal("writing the token", e))?;
    v["token"] = json!(token);
    Ok((StatusCode::CREATED, Json(v)).into_response())
}

/// `DELETE /api/account/tokens/{id}`.
pub async fn revoke_token(State(state): AppState, caller: Caller, note: Note, Path(id): Path<String>) -> Result<StatusCode, ApiError> {
    let id = Uuid::parse_str(&id).map_err(|_| ApiError::not_found("token"))?;
    let name = db::delete_token(&state.pool, caller.id, id).await?.ok_or_else(|| ApiError::not_found("token"))?;
    let _ = state.ended.send(caller.id);
    note.target(format!("{name} ({id})"));
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/accounts`.
pub async fn list(State(state): AppState) -> Result<Json<Value>, ApiError> {
    let needed = super::sign_in_needed(&state).await?;
    Ok(Json(json!({"accounts": db::list(&state.pool, None).await?, "min_password": model::MIN_PASSWORD, "notice": (!needed).then_some(model::FIRST_ADMIN)})))
}

async fn find(state: &AccountsState, id: Uuid) -> Result<model::AccountJson, ApiError> {
    db::list(&state.pool, Some(id)).await?.pop().ok_or_else(|| ApiError::not_found("account"))
}

fn account_id(id: &str) -> Result<Uuid, ApiError> {
    Uuid::parse_str(id).map_err(|_| ApiError::not_found("account"))
}

/// `GET /api/accounts/{id}`.
pub async fn one(State(state): AppState, Path(id): Path<String>) -> Result<Json<model::AccountJson>, ApiError> {
    find(&state, account_id(&id)?).await.map(Json)
}

/// `POST /api/accounts` `{name, role, password}`. Never the first one: that
/// is made on the server's machine.
pub async fn add(State(state): AppState, note: Note, ApiJson(new): ApiJson<NewAccount>) -> Result<Response, ApiError> {
    if !super::sign_in_needed(&state).await? {
        return Err(no_accounts());
    }
    let name = model::check_name(&new.name).map_err(ApiError::bad_request)?;
    let role = model::check_role(&new.role).map_err(ApiError::bad_request)?;
    model::check_password(&new.password, &name).map_err(ApiError::bad_request)?;
    let hash = secrets::hash(&new.password).await.map_err(secret_failed)?;
    let id = Uuid::new_v4();
    let mut tx = state.pool.begin().await?;
    db::take_turn(&mut tx).await?;
    if !db::any_now(&mut tx).await? {
        return Err(no_accounts());
    }
    if !db::insert(&mut tx, id, &name, role, &hash).await? {
        return Err(ApiError::new(StatusCode::CONFLICT, format!("There is already an account called {name}.")));
    }
    tx.commit().await?;
    note.happened();
    note.target(&name);
    note.detail(role.name());
    Ok((StatusCode::CREATED, Json(find(&state, id).await?)).into_response())
}

/// `PUT /api/accounts/{id}` `{role?, enabled?, password?}`: the keys given
/// change, all or none. Disabling it or a new password ends its sessions
/// and tokens at once. The last enabled admin stays one.
pub async fn change(State(state): AppState, actor: Actor, note: Note, Path(id): Path<String>, ApiJson(new): ApiJson<AccountChange>) -> Result<Json<model::AccountJson>, ApiError> {
    let id = account_id(&id)?;
    let role = new.role.as_deref().map(model::check_role).transpose().map_err(ApiError::bad_request)?;
    if new.password.is_some() && actor.id == Some(id) {
        return Err(ApiError::bad_request("Change your own password with the current one (PUT /api/account/password)."));
    }
    let hash = match &new.password {
        Some(p) => {
            model::check_password(p, &find(&state, id).await?.name).map_err(ApiError::bad_request)?;
            Some(secrets::hash(p).await.map_err(secret_failed)?)
        }
        None => None,
    };
    let mut tx = state.pool.begin().await?;
    db::take_turn(&mut tx).await?;
    let now = db::find_now(&mut tx, id).await?.ok_or_else(|| ApiError::not_found("account"))?;
    let was_admin = now.role == Role::Admin.name() && now.enabled;
    let stays_admin = role.unwrap_or(Role::parse(&now.role).unwrap_or(Role::Viewer)) == Role::Admin && new.enabled.unwrap_or(now.enabled);
    if was_admin && !stays_admin && db::other_admins(&mut tx, id).await? == 0 {
        return Err(ApiError::new(StatusCode::CONFLICT, model::LAST_ADMIN));
    }
    let mut did = Vec::new();
    if let Some(role) = role.filter(|r| r.name() != now.role) {
        db::set_role(&mut tx, id, role).await?;
        did.push(format!("role {} to {}", now.role, role.name()));
    }
    if let Some(enabled) = new.enabled.filter(|e| *e != now.enabled) {
        db::set_enabled(&mut tx, id, enabled).await?;
        did.push(if enabled { "enabled".into() } else { "disabled, its sessions and tokens ended".to_string() });
    }
    if let Some(hash) = &hash {
        db::set_password(&mut tx, id, hash).await?;
        throttle::clear_name(&mut tx, &now.name).await?;
        did.push("new password, its sessions and tokens ended".into());
    }
    tx.commit().await?;
    let _ = state.ended.send(id);
    note.target(&now.name);
    if did.is_empty() {
        note.nothing();
    } else {
        note.happened();
        note.detail(did.join("; "));
    }
    find(&state, id).await.map(Json)
}

/// `DELETE /api/accounts/{id}`: the account, its sessions and tokens; the
/// audit log keeps its name.
pub async fn remove(State(state): AppState, note: Note, Path(id): Path<String>) -> Result<StatusCode, ApiError> {
    let id = account_id(&id)?;
    let mut tx = state.pool.begin().await?;
    db::take_turn(&mut tx).await?;
    let now = db::find_now(&mut tx, id).await?.ok_or_else(|| ApiError::not_found("account"))?;
    if now.role == Role::Admin.name() && now.enabled && db::other_admins(&mut tx, id).await? == 0 {
        return Err(ApiError::new(StatusCode::CONFLICT, model::LAST_ADMIN));
    }
    db::delete(&mut tx, id).await?;
    tx.commit().await?;
    let _ = state.ended.send(id);
    note.target(&now.name);
    note.detail(format!("{} ({id})", now.role));
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/audit?who=&action=&about=&before=&limit=`: newest first.
pub async fn audit(State(state): AppState, Query(q): Query<HashMap<String, String>>) -> Result<Json<Value>, ApiError> {
    let text = |k: &str| q.get(k).map(|v| v.trim().chars().take(200).filter(|c| *c != '\0').collect::<String>()).filter(|v| !v.is_empty());
    let number = |k: &str| match text(k) {
        None => Ok(None),
        Some(v) => v.parse::<i64>().ok().filter(|n| *n > 0).map(Some).ok_or_else(|| ApiError::bad_request(format!("{k} must be a whole number above 0."))),
    };
    let limit = number("limit")?.unwrap_or(50).min(200);
    let filter = db::Filter { who: text("who"), action: text("action"), about: text("about"), before: number("before")? };
    let mut entries = db::audit(&state.pool, &filter, limit + 1).await?;
    let more = entries.len() as i64 > limit;
    entries.truncate(limit as usize);
    let next = if more { entries.last().map(|e| e.id) } else { None };
    Ok(Json(json!({"entries": entries, "next": next, "actions": model::ACTIONS})))
}

/// `GET /api/audit/retention`.
pub async fn retention(State(state): AppState) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!({"keep_days": db::keep_days(&state.pool).await?})))
}

/// `PUT /api/audit/retention` `{keep_days}`: a number of days, or null to
/// keep everything. Older entries go at once, then hourly; `removed` is null
/// when they could not go now. The entry about this change never goes.
pub async fn set_retention(State(state): AppState, note: Note, ApiJson(new): ApiJson<Retention>) -> Result<Json<Value>, ApiError> {
    let days = model::check_keep_days(new.keep_days).map_err(ApiError::bad_request)?;
    let was = db::set_keep_days(&state.pool, days).await?;
    if was == days {
        note.nothing();
    } else {
        note.happened();
    }
    let words = |d: Option<i32>| d.map(|d| format!("{d} days")).unwrap_or_else(|| "everything".into());
    let changed = format!("kept: {} before, {} now", words(was), words(days));
    note.target("audit log");
    note.detail(&changed);
    // Saved already, so a failure here is not the answer: the hourly sweep
    // does it.
    let removed = db::sweep_audit(&state.pool).await.map_err(|e| log::warn("audit.sweep_failed", "removing audit entries past the new retention failed").reason(e).write()).ok();
    if let Some(n) = removed.filter(|n| *n > 0) {
        note.detail(format!("{changed}; {n} older entries removed"));
    }
    Ok(Json(json!({"keep_days": days, "removed": removed})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refused_sign_in_is_a_warning() {
        let setup = log::Setup { level: log::Level::Warn, format: log::Format::Text, redact: |_| 0, describe: |_| None };
        assert!(refused("m", "198.51.100.7".parse().unwrap()).as_written(&setup).contains(" WARN  sign_in.refused m address=198.51.100.7"));
    }
}
