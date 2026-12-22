//! The guidelines module's handlers. Each checks the request, reads or
//! writes its tables, and answers what `model` builds. A change, once
//! written, is published as `guidelines.changed` `{scope, name,
//! overridden}` (never the text).

use super::model::{self, NewText, Save};
use super::{db, GuidelinesState};
use crate::config::guidelines::{default_file, default_files, DefaultFile, GUIDELINES, MAX_CHARS};
use crate::config::run_prompts;
use crate::pipeline;
use crate::platform::prompts::Prompts;
use crate::server::access::{Actor, Note};
use crate::server::http::{ApiError, ApiJson};
use crate::shared::types::ReviewRules;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;

type AppState = State<Arc<GuidelinesState>>;

/// The default files' texts as the server's files have them now (an edit
/// to a file applies without a restart, as for a run).
fn built_in(state: &GuidelinesState) -> Texts {
    Texts(run_prompts::load(&state.config.prompts_dir))
}

/// The run's instructions read from the files, without any override.
struct Texts(Prompts);

impl Texts {
    fn get(&self, d: &DefaultFile) -> &str {
        self.0.text(&GUIDELINES, d.file)
    }
}

fn file(name: &str) -> Result<DefaultFile, ApiError> {
    default_file(name).ok_or_else(|| ApiError::not_found("default guidelines file"))
}

/// The connected repositories, or `None` when that is not known.
async fn repositories(state: &GuidelinesState) -> Result<Option<Vec<super::Repository>>, ApiError> {
    match &state.connected {
        Some(f) => f().await.map(Some).map_err(|e| ApiError::internal("reading the connected repositories", format!("{e:#}"))),
        None => Ok(None),
    }
}

/// Their names.
async fn connected(state: &GuidelinesState) -> Result<Option<Vec<String>>, ApiError> {
    Ok(repositories(state).await?.map(|l| l.into_iter().map(|r| r.full_name).collect()))
}

fn is_connected(list: &Option<Vec<String>>, repository: &str) -> Option<bool> {
    list.as_ref().map(|l| l.iter().any(|r| r.eq_ignore_ascii_case(repository)))
}

fn changed(state: &GuidelinesState, scope: &str, name: &str, overridden: bool) {
    state.events.publish("guidelines.changed", json!({"scope": scope, "name": name, "overridden": overridden}));
}

/// `GET /api/guidelines`: every default file, whether it is overridden, and
/// every repository that is connected or has guidelines stored.
pub async fn list(State(state): AppState) -> Result<Json<Value>, ApiError> {
    let stored = db::defaults(&state.pool).await?;
    let texts = built_in(&state);
    let defaults: Vec<Value> = default_files()
        .iter()
        .map(|d| {
            let v = model::default_view(d, texts.get(d), stored.iter().find(|s| s.key == d.name));
            json!({"name": v.name, "label": v.label, "overridden": v.overridden, "differs": v.differs, "updated_at": v.updated_at, "fingerprint": v.fingerprint})
        })
        .collect();
    let list = connected(&state).await?;
    let kept = db::repositories(&state.pool).await?;
    let mut names: Vec<String> = list.clone().unwrap_or_default();
    for s in &kept {
        if !names.iter().any(|n| n.eq_ignore_ascii_case(&s.key)) {
            names.push(s.key.clone());
        }
    }
    names.sort_by_key(|n| n.to_lowercase());
    let repositories: Vec<Value> = names
        .iter()
        .map(|n| {
            let s = kept.iter().find(|s| s.key.eq_ignore_ascii_case(n));
            json!({"repository": n, "connected": is_connected(&list, n), "stored": s.is_some(), "updated_at": s.map(|s| s.updated_at)})
        })
        .collect();
    Ok(Json(json!({"limit_chars": MAX_CHARS, "defaults": defaults, "repositories": repositories, "repositories_known": list.is_some()})))
}

/// `GET /api/guidelines/defaults/{name}`.
pub async fn default_one(State(state): AppState, Path(name): Path<String>) -> Result<Json<model::DefaultView>, ApiError> {
    let d = file(&name)?;
    let stored = db::default_one(&state.pool, d.name).await?;
    Ok(Json(model::default_view(&d, built_in(&state).get(&d), stored.as_ref())))
}

/// `PUT /api/guidelines/defaults/{name}` `{"text": "..."}`: the override
/// that replaces the file's text for reviews started afterwards. The same
/// text as the file's removes the override; a text over the limit, empty,
/// or with an unclosed comment is a 400 with a sentence.
pub async fn save_default(State(state): AppState, actor: Actor, note: Note, Path(name): Path<String>, ApiJson(new): ApiJson<NewText>) -> Result<Json<model::DefaultView>, ApiError> {
    let d = file(&name)?;
    let texts = built_in(&state);
    let built = texts.get(&d);
    note.target(format!("default {}", d.name));
    let stored = match model::save_default(d.name, &new.text, built).map_err(ApiError::bad_request)? {
        Save::Store => {
            let s = db::set_default(&state.pool, d.name, &new.text, actor.recorded()).await?;
            changed(&state, "default", d.name, true);
            Some(s)
        }
        Save::SameAsBuiltIn => {
            // An event only when an override was removed: nothing else changed.
            if db::delete_default(&state.pool, d.name).await? {
                changed(&state, "default", d.name, false);
                note.detail("the same text as the file's: the override was removed");
            } else {
                note.nothing();
            }
            None
        }
    };
    Ok(Json(model::default_view(&d, built, stored.as_ref())))
}

/// `DELETE /api/guidelines/defaults/{name}`: back to the file's text.
pub async fn reset_default(State(state): AppState, note: Note, Path(name): Path<String>) -> Result<Json<model::DefaultView>, ApiError> {
    let d = file(&name)?;
    note.target(format!("default {}", d.name));
    if db::delete_default(&state.pool, d.name).await? {
        changed(&state, "default", d.name, false);
    } else {
        note.nothing();
    }
    Ok(Json(model::default_view(&d, built_in(&state).get(&d), None)))
}

fn repository_name(owner: &str, name: &str) -> Result<String, ApiError> {
    let full = format!("{owner}/{name}");
    if model::repository_ok(&full) {
        Ok(full)
    } else {
        Err(ApiError::not_found("repository"))
    }
}

/// `GET /api/guidelines/repositories/{owner}/{name}`.
pub async fn repository_one(State(state): AppState, Path((owner, name)): Path<(String, String)>) -> Result<Json<model::RepositoryView>, ApiError> {
    let full = repository_name(&owner, &name)?;
    let stored = db::repository_one(&state.pool, &full).await?;
    let list = connected(&state).await?;
    Ok(Json(model::repository_view(&full, is_connected(&list, &full), stored.as_ref())))
}

/// `PUT /api/guidelines/repositories/{owner}/{name}` `{"text": "..."}`:
/// guidelines for a connected repository, used when it has no
/// `.reviewer/guidelines.md` of its own. Refused (409) while which
/// repositories are connected is not known (the code reviewer off).
pub async fn save_repository(State(state): AppState, actor: Actor, note: Note, Path((owner, name)): Path<(String, String)>, ApiJson(new): ApiJson<NewText>) -> Result<Json<model::RepositoryView>, ApiError> {
    let full = repository_name(&owner, &name)?;
    crate::config::guidelines::check_text(None, &new.text).map_err(ApiError::bad_request)?;
    let list = connected(&state).await?;
    let on = is_connected(&list, &full);
    // Spelled as it was connected, so a review of it finds it.
    let full = list.as_ref().and_then(|l| l.iter().find(|r| r.eq_ignore_ascii_case(&full)).cloned()).unwrap_or(full);
    match on {
        Some(true) => {}
        Some(false) => return Err(ApiError::new(StatusCode::NOT_FOUND, format!("{full} is not a connected repository: connect it on the Repositories page first."))),
        None => {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "Which repositories are connected cannot be known while the code reviewer is off, so no guidelines are stored for a repository now. Switch the code reviewer on (REVIEWER_MODULES) and try again.",
            ))
        }
    }
    let stored = db::set_repository(&state.pool, &full, &new.text, actor.recorded()).await?;
    changed(&state, "repository", &stored.key, true);
    note.target(&stored.key);
    Ok(Json(model::repository_view(&full, on, Some(&stored))))
}

/// `DELETE /api/guidelines/repositories/{owner}/{name}`: removes them,
/// connected or not.
pub async fn remove_repository(State(state): AppState, note: Note, Path((owner, name)): Path<(String, String)>) -> Result<Json<model::RepositoryView>, ApiError> {
    let full = repository_name(&owner, &name)?;
    if db::delete_repository(&state.pool, &full).await? {
        changed(&state, "repository", &full, false);
        note.target(&full);
        note.happened();
    } else {
        note.nothing();
    }
    let list = connected(&state).await?;
    Ok(Json(model::repository_view(&full, is_connected(&list, &full), None)))
}

/// `GET /api/guidelines/preview?stacks=react,nextjs&repository=owner/name`:
/// the first request a review would send, the diff's block empty, built by
/// the run's own code with the stored guidelines; no model is called.
pub async fn preview(State(state): AppState, Query(q): Query<HashMap<String, String>>) -> Result<Json<Value>, ApiError> {
    let stacks = model::stacks(q.get("stacks").map(String::as_str)).map_err(ApiError::bad_request)?;
    let repository = q.get("repository").map(|r| r.trim().to_string()).filter(|r| !r.is_empty());
    if let Some(r) = &repository {
        if !model::repository_ok(r) {
            return Err(ApiError::bad_request(format!("\"{r}\" is not a repository's full name (owner/name).")));
        }
    }
    // A repository's request asks for one-click fixes as its rules say; one
    // that is not connected, and a pasted diff, as a review of it would.
    let one_click_fixes = match &repository {
        Some(name) => repositories(&state).await?.and_then(|l| l.into_iter().find(|r| r.full_name.eq_ignore_ascii_case(name))).is_none_or(|r| r.one_click_fixes),
        None => true,
    };
    let mut config = state.config.clone();
    config.rules = Some(ReviewRules { one_click_fixes, ..ReviewRules::default() });
    let asked = repository.clone();
    let p = tokio::task::spawn_blocking(move || pipeline::preview(&config, &stacks, asked.as_deref()))
        .await
        .map_err(|e| ApiError::internal("building the preview", e))?
        .map_err(|e| ApiError::internal("building the preview", format!("{e:#}")))?;
    let note = repository.as_ref().map(|r| format!("If {r} has its own {} on its base branch, a review of it uses that file instead: the preview does not read the repository.", crate::config::guidelines::REPO_FILE));
    Ok(Json(json!({"system": p.system, "user": p.user, "guidelines": p.guidelines, "instructions": p.instructions, "repository": repository, "note": note, "one_click_fixes": one_click_fixes})))
}
