//! The code reviewer's handlers. Each checks the request, then calls the
//! pipeline or the module's queries; no review logic lives here. A
//! handler that changes something publishes it (`notify`) once written.

use super::model::{self, Checked, NewPullReview, NewRepository, NewReview, PostEdit, RepositoryJson, RepositorySettings, ReviewJson, StoredRequest, Trigger};
use super::{check, db, limits, notify, withdrawals, ReviewerState};
use crate::pipeline::{self, Request, Source};
use crate::platform::log;
use crate::platform::provider::Provider;
use crate::server::access::Note;
use crate::server::http::{self, ApiError, ApiJson};
use crate::shared::github::GitHost;
use crate::shared::vulns;
use crate::tools::list_pull_requests;
use axum::body::Bytes;
use axum::extract::rejection::BytesRejection;
use axum::extract::{Path, State};
use axum::http::{header, StatusCode};
use axum::response::IntoResponse;
use axum::Json;
use serde_json::json;
use std::collections::HashSet;
use std::future::Future;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

type AppState = State<Arc<ReviewerState>>;

/// `GET /api/repos`: the checkouts a review may name (folders directly in
/// the repos folder that are git working trees), by name.
pub async fn list_repos(State(state): AppState) -> Result<Json<serde_json::Value>, ApiError> {
    let dir = state.repos_dir.clone();
    let names = tokio::task::spawn_blocking(move || {
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
            .unwrap_or_default();
        names.retain(|n| model::repo_path(&dir, n).is_some_and(|p| crate::shared::git::is_work_tree(&p)));
        names.sort();
        names
    })
    .await
    .map_err(|e| ApiError::internal("listing the checkouts", e))?;
    Ok(Json(json!({ "repos": names })))
}

/// The pipeline's request for a checked one; a checkout must exist.
fn to_request(state: &ReviewerState, checked: Checked, guidelines: Option<String>, checks: bool) -> Result<Request, ApiError> {
    let source = match checked {
        Checked::Diff { text } => Source::Diff { text, folder: None },
        Checked::Repo { name, base, head } => {
            let Some(path) = model::repo_path(&state.repos_dir, &name) else {
                return Err(ApiError::bad_request(format!("There is no checkout called \"{name}\".")));
            };
            Source::Repo { path, base, head }
        }
    };
    Ok(Request { source, guidelines, checks })
}

/// `POST /api/estimates`: what the review would cost and which guidelines
/// it would use (with the notice when the defaults apply), before anything
/// is paid for. Nothing is stored.
pub async fn estimate(State(state): AppState, ApiJson(new): ApiJson<NewReview>) -> Result<Json<serde_json::Value>, ApiError> {
    let (checked, guidelines, checks) = model::check(&new).map_err(ApiError::bad_request)?;
    let request = to_request(&state, checked, guidelines, checks)?;
    // With the models and the ceilings a review started now would have.
    let config = super::job_models::config_with_saved(&state, false).await.map_err(|e| ApiError::bad_request(e.to_string()))?;
    let (estimate, used) = tokio::task::spawn_blocking(move || pipeline::estimate(&request, &config))
        .await
        .map_err(|e| ApiError::internal("estimating", e))?
        .map_err(|e| ApiError::bad_request(format!("{e:#}")))?;
    Ok(Json(json!({ "estimate": estimate, "guidelines": used })))
}

/// `POST /api/reviews`: queues a review. A pasted diff waits in a file of
/// the module's own until its review ends; it is never put in the database.
pub async fn create(State(state): AppState, note: Note, ApiJson(new): ApiJson<NewReview>) -> Result<impl IntoResponse, ApiError> {
    let (checked, guidelines, checks) = model::check(&new).map_err(ApiError::bad_request)?;
    let id = Uuid::new_v4();
    let stored = match checked {
        Checked::Repo { name, base, head } => {
            if model::repo_path(&state.repos_dir, &name).is_none() {
                return Err(ApiError::bad_request(format!("There is no checkout called \"{name}\".")));
            }
            StoredRequest { repo: Some(name), base: Some(base), head, guidelines, checks, ..StoredRequest::default() }
        }
        Checked::Diff { text } => {
            // Text that is no diff is refused now, as `/estimates` refuses it,
            // not queued to fail.
            pipeline::check_pasted(&text).map_err(|e| ApiError::bad_request(format!("{e:#}")))?;
            let file = format!("{id}.diff");
            tokio::fs::write(state.diffs_dir.join(&file), text).await.map_err(|e| ApiError::internal("saving the diff", e))?;
            StoredRequest { diff_file: Some(file), guidelines, checks, ..StoredRequest::default() }
        }
    };
    let row = db::insert(&state.pool, id, &stored).await?;
    note.target(format!("review {id}"));
    note.detail(stored.repo.as_ref().map(|r| format!("checkout {r}")).unwrap_or_else(|| "a pasted diff".into()));
    // Published before a worker is woken, so `review.queued` comes before
    // its `review.started`.
    let now = limits::now(&state).await;
    notify::review_queued(&state.pool, &state.events, row.id, &stored, &row.trigger, None, now.hold().is_some()).await;
    state.queued.notify_one();
    let mut review = ReviewJson::from_row(row, true);
    review.limit_warning = now.warning();
    Ok((StatusCode::CREATED, Json(review)))
}

/// `GET /api/reviews`: the newest 50, without their findings; and the
/// subscription's limits, as `GET /api/settings` has them.
pub async fn list(State(state): AppState) -> Result<Json<serde_json::Value>, ApiError> {
    let rows = db::newest(&state.pool, 50).await?;
    let now = limits::now(&state).await;
    let reviews: Vec<ReviewJson> = rows
        .into_iter()
        .map(|r| {
            let waiting = now.waiting(&r.status, &r.trigger);
            ReviewJson { waiting, ..ReviewJson::from_row(r, false) }
        })
        .collect();
    Ok(Json(json!({ "reviews": reviews, "limits": now.json() })))
}

pub(super) async fn find(state: &ReviewerState, id: &str) -> Result<db::ReviewRow, ApiError> {
    let id = Uuid::parse_str(id).map_err(|_| ApiError::not_found("review"))?;
    db::get(&state.pool, id).await?.ok_or_else(|| ApiError::not_found("review"))
}

/// `GET /api/reviews/{id}`; a queued one says how many are ahead of it.
pub async fn one(State(state): AppState, Path(id): Path<String>) -> Result<Json<ReviewJson>, ApiError> {
    let row = find(&state, &id).await?;
    let (mut ahead, mut waiting) = (None, None);
    if row.status == "queued" {
        let now = limits::now(&state).await;
        waiting = now.waiting(&row.status, &row.trigger);
        ahead = Some(db::queued_ahead(&state.pool, row.id, now.hold().is_some()).await?);
    }
    let mut review = whole(&state, row).await?;
    (review.queued_ahead, review.waiting) = (ahead, waiting);
    Ok(Json(review))
}

/// The same after something that worked: reading the check failing is
/// logged, and does not turn the answer into a failure.
async fn done(state: &ReviewerState, row: db::ReviewRow) -> ReviewJson {
    let check = check::json(&state.pool, &row).await.unwrap_or_else(|e| {
        log::warn("check.read_failed", "a review's merge check could not be read").review(row.id).reason(e).write();
        None
    });
    let rest = rest_now(&state.pool, &row).await.unwrap_or_else(|e| {
        log::warn("rest.read_failed", "whether the rest of a review can be reviewed could not be read").review(row.id).reason(&e).write();
        Some("Whether the rest can be reviewed could not be read.".into())
    });
    with_rest(ReviewJson::from_row(row, true), check, rest)
}

fn with_rest(mut review: ReviewJson, check: Option<serde_json::Value>, why_not: Option<String>) -> ReviewJson {
    review.check = check;
    if let Some(c) = review.ceiling.as_mut().filter(|c| !c.not_reviewed.is_empty()) {
        (c.can_review_rest, c.why_not) = (why_not.is_none(), why_not);
    }
    review
}

/// Why the rest of this review cannot be reviewed now; `None`: it can.
async fn rest_now(pool: &sqlx::PgPool, row: &db::ReviewRow) -> sqlx::Result<Option<String>> {
    if let Err(why) = model::check_rest(row) {
        return Ok(Some(why.into()));
    }
    let (Some(repository), Some(number)) = (row.repository_id, row.pr_number) else { return Ok(None) };
    let (newest, busy) = db::newest_done(pool, repository, number).await?;
    if busy {
        return Ok(Some(model::IN_FLIGHT.into()));
    }
    // The head is the queue's to compare: here only which review is newest.
    let head = row.head_sha.clone().unwrap_or_default();
    Ok(model::rest_from(newest.map(|id| (id, row.head_sha.clone())), row.id, &head).err())
}

/// One review alone: with its findings and its merge check.
pub(super) async fn whole(state: &ReviewerState, row: db::ReviewRow) -> Result<ReviewJson, ApiError> {
    let check = check::json(&state.pool, &row).await?;
    let rest = rest_now(&state.pool, &row).await?;
    Ok(with_rest(ReviewJson::from_row(row, true), check, rest))
}

async fn settings_json(state: &ReviewerState) -> Result<Json<serde_json::Value>, ApiError> {
    let (limit, running, queued) = db::settings(&state.pool).await?;
    let sources = db::vulnerability_sources(&state.pool).await?;
    // As a review started now would have them: the stored models per job
    // under the environment's. A key missing is a job's `problem`, not an error.
    let (shown, jobs) = match super::job_models::config_with_saved(state, false).await {
        Ok(c) => {
            let j = super::job_models::json(&c.jobs, &c);
            (c, j)
        }
        Err(why) => (state.config.clone(), json!({ "error": why.to_string() })),
    };
    let subscription = limits::now(state).await;
    let (provider, model) = (shown.provider, &shown.model);
    let state_config = &shown;
    Ok(Json(json!({
        "max_concurrent_reviews": limit,
        "vulnerability_sources": sources,
        "known_vulnerability_sources": vulns::KNOWN_SOURCES,
        "running": running,
        "queued": queued,
        "provider": provider.name(),
        "model": (!model.is_empty()).then_some(model),
        "model_source": provider.describe(model),
        // The second look: which model, and where the finding and its lines go.
        "check_with": pipeline::checker(state_config).name(),
        "check_sent_to": pipeline::check_sent_to(state_config),
        "check_source": pipeline::describe_checks(state_config),
        "models": pipeline::combination(state_config),
        "job_models": jobs,
        "ceiling": model::ceilings_json(state.config.ceiling, db::ceiling(&state.pool).await?, pipeline::is_priced(state_config)),
        // What is known of the subscription's limits, and what holds automatic reviews.
        "limits": subscription.json(),
        "hold_auto_at_percent": subscription.hold_at,
    })))
}

/// `GET /api/settings`: how many reviews may run at once, and the queue now.
pub async fn settings(State(state): AppState) -> Result<Json<serde_json::Value>, ApiError> {
    settings_json(&state).await
}

/// `PUT /api/settings`: `{max_concurrent_reviews, vulnerability_sources,
/// job_models, hold_auto_at_percent}`; the models per job apply to reviews started afterwards;
/// only the keys given change, and all are checked before any is written.
/// The limit applies to the next review claimed (running reviews are never
/// stopped); the sources to the next review that starts.
pub async fn update_settings(State(state): AppState, note: Note, ApiJson(new): ApiJson<model::NewSettings>) -> Result<Json<serde_json::Value>, ApiError> {
    let change = model::check_settings_change(&new).map_err(ApiError::bad_request)?;
    // One transaction: the models per job are checked against the stored
    // ones read under a lock, and everything is written in one statement,
    // so the change is applied whole or not at all, and the check saw what
    // it is written over. A read that fails is the server's failure (500);
    // a value refused is the request's (400).
    let mut tx = state.pool.begin().await?;
    let jobs = match &new.job_models {
        Some(v) => {
            let stored = db::job_models_for_update(&mut tx).await?;
            let mut now = state.config.jobs.clone();
            now.saved = match model::saved_jobs(&stored) {
                Ok(saved) => saved,
                // Unreadable: only a change that replaces every job can be checked.
                Err(_) if model::names_every_job(v) => Default::default(),
                Err(why) => {
                    log::error("settings.unreadable", "the stored models per job cannot be read").reason("not in the form expected").write();
                    return Err(ApiError::new(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        format!("The stored models per job cannot be read ({why}). Give every job (null for the defaults) to replace them."),
                    ));
                }
            };
            Some(model::check_job_models(v, &now, &super::job_models::found(&state.config)).map_err(ApiError::bad_request)?)
        }
        None => None,
    };
    db::set_ceiling(&mut tx, change.max_cost, change.max_input_tokens).await?;
    let (limit, sources) = db::change_settings(&mut tx, change.max_concurrent_reviews, change.vulnerability_sources.as_deref(), jobs.as_ref()).await?;
    if let Some(percent) = change.hold_auto_at_percent {
        db::set_hold_auto_at(&mut tx, percent).await?;
    }
    tx.commit().await?;
    note.happened();
    note.target("settings");
    note.detail(model::settings_changed(&new));
    if change.max_concurrent_reviews.is_some() || change.hold_auto_at_percent.is_some() || jobs.is_some() {
        // Idle workers look again now, in case more may start.
        state.queued.notify_waiters();
    }
    if change.hold_auto_at_percent.is_some() || jobs.is_some() {
        state.events.publish("limits.changed", notify::limits(Provider::ClaudeCli.name()));
    }
    state.events.publish("settings.changed", notify::settings(limit, &sources));
    notify::queue_changed(&state.pool, &state.events).await;
    settings_json(&state).await
}

/// `GET /api/reviews/{id}/report`: the finished review as Markdown.
pub async fn report(State(state): AppState, Path(id): Path<String>) -> Result<impl IntoResponse, ApiError> {
    let row = find(&state, &id).await?;
    let Some(review) = row.result else { return Err(ApiError::bad_request("This review has not finished, so it has no report yet.")) };
    Ok(([(header::CONTENT_TYPE, "text/markdown; charset=utf-8")], pipeline::report_markdown(&review.0, row.usage.as_ref().map(|u| &u.0))))
}

/// Runs a git host call off the async runtime.
async fn on_host<T: Send + 'static>(state: &ReviewerState, what: &'static str, f: impl FnOnce(&dyn GitHost) -> anyhow::Result<T> + Send + 'static) -> Result<anyhow::Result<T>, ApiError> {
    let host = state.config.github();
    tokio::task::spawn_blocking(move || f(&host)).await.map_err(|e| ApiError::internal(what, e))
}

fn bad_gateway(e: anyhow::Error) -> ApiError {
    ApiError::new(StatusCode::BAD_GATEWAY, format!("{e:#}"))
}

/// The sentence for a server with no GitHub token.
pub(super) const NOT_CONNECTED: &str = "GitHub is not connected: log in on the server's machine with `gh auth login`, or set REVIEWER_GITHUB_TOKEN, then restart the server.";

/// `GET /api/github`: whether the server has a GitHub token, and where it
/// came from (never the token).
pub async fn github(State(state): AppState) -> Json<serde_json::Value> {
    Json(json!({ "configured": state.config.github_token.is_some(), "source": state.github_source }))
}

async fn find_repository(state: &ReviewerState, id: &str) -> Result<db::RepositoryRow, ApiError> {
    let id = Uuid::parse_str(id).map_err(|_| ApiError::not_found("repository"))?;
    db::get_repository(&state.pool, id).await?.ok_or_else(|| ApiError::not_found("repository"))
}

/// `POST /api/repositories`: connects a GitHub repository after checking
/// the token can see it.
pub async fn connect(State(state): AppState, note: Note, ApiJson(new): ApiJson<NewRepository>) -> Result<impl IntoResponse, ApiError> {
    let name = model::check_repository(&new).map_err(ApiError::bad_request)?;
    if state.config.github_token.is_none() {
        return Err(ApiError::bad_request(NOT_CONNECTED));
    }
    if let Some(r) = db::repository_named(&state.pool, &name).await? {
        return Err(ApiError::new(StatusCode::CONFLICT, format!("{} is already connected.", r.full_name)));
    }
    let asked = name.clone();
    let info = on_host(&state, "checking the repository", move |host| host.repository(&asked)).await?.map_err(|e| ApiError::bad_request(format!("{e:#}")))?;
    let Some(row) = db::insert_repository(&state.pool, Uuid::new_v4(), &info.full_name).await? else {
        return Err(ApiError::new(StatusCode::CONFLICT, format!("{} is already connected.", info.full_name)));
    };
    note.target(&row.full_name);
    state.events.publish("repository.changed", notify::repository(row.id));
    Ok((StatusCode::CREATED, Json(RepositoryJson::from(row))))
}

/// The settings a review started now would have, to say which ceiling
/// applies; `None` when they cannot be read (the review itself says why).
async fn settings_now(state: &ReviewerState) -> Option<pipeline::Config> {
    super::job_models::config_with_saved(state, false).await.ok()
}

/// `GET /api/repositories`.
pub async fn repositories(State(state): AppState) -> Result<Json<serde_json::Value>, ApiError> {
    let paused = state.auto_paused_now().await;
    let config = settings_now(&state).await;
    let list: Vec<RepositoryJson> = db::repositories(&state.pool).await?.into_iter().map(|r| RepositoryJson::from(r).paused(paused.clone()).on(config.as_ref())).collect();
    Ok(Json(json!({ "repositories": list })))
}

/// `GET /api/repositories/{id}`.
pub async fn repository(State(state): AppState, Path(id): Path<String>) -> Result<Json<RepositoryJson>, ApiError> {
    let row = find_repository(&state, &id).await?;
    Ok(Json(RepositoryJson::from(row).paused(state.auto_paused_now().await).on(settings_now(&state).await.as_ref())))
}

/// `PUT /api/repositories/{id}`: `{auto_review?, auto_post?,
/// review_new_commits?, rules?}`; only the keys given change, each of
/// `rules` too; all are checked before any is written, and all are written
/// or none. Switching automatic review on starts it from now.
pub async fn update_repository(State(state): AppState, note: Note, Path(id): Path<String>, ApiJson(settings): ApiJson<RepositorySettings>) -> Result<Json<RepositoryJson>, ApiError> {
    let rules = model::check_settings(&settings).map_err(ApiError::bad_request)?;
    let row = find_repository(&state, &id).await?;
    db::update_settings(&state.pool, row.id, &settings, rules.as_ref()).await?;
    note.happened();
    note.target(&row.full_name);
    note.detail(settings.changed());
    state.events.publish("repository.changed", notify::repository(row.id));
    let row = find_repository(&state, &id).await?;
    Ok(Json(RepositoryJson::from(row).paused(state.auto_paused_now().await).on(settings_now(&state).await.as_ref())))
}

/// `DELETE /api/repositories/{id}`: its reviews are kept; those still
/// queued fail, so nothing is reviewed or posted for it once it is gone.
pub async fn remove_repository(State(state): AppState, note: Note, Path(id): Path<String>) -> Result<StatusCode, ApiError> {
    let row = find_repository(&state, &id).await?;
    let failed = db::delete_repository(&state.pool, row.id, model::REMOVED_BEFORE_RUN).await?;
    note.target(&row.full_name);
    state.events.publish("repository.changed", notify::repository(row.id));
    for id in &failed {
        state.events.publish("review.failed", notify::failed(*id));
    }
    // Their checks are settled off this request; what a stop in between
    // leaves is settled at the next start.
    let later = state.clone();
    tokio::spawn(async move {
        for id in failed {
            check::ended(&later, id).await;
        }
    });
    notify::queue_changed(&state.pool, &state.events).await;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/repositories/{id}/pulls`: its open pull requests from
/// GitHub now, drafts included, each with its newest review here and, when
/// a rule keeps automatic review from it, why (`auto_skipped`).
pub async fn pulls(State(state): AppState, Path(id): Path<String>) -> Result<Json<serde_json::Value>, ApiError> {
    let row = find_repository(&state, &id).await?;
    let name = row.full_name.clone();
    let pulls = on_host(&state, "listing the pull requests", move |host| list_pull_requests::list(host, &name)).await?.map_err(bad_gateway)?;
    let latest = db::latest_per_pull(&state.pool, row.id).await?;
    let numbers: Vec<i32> = pulls.iter().map(|p| p.number.min(i32::MAX as u64) as i32).collect();
    let all = db::reviews_of_pulls(&state.pool, row.id, &numbers).await?;
    let history = if row.auto_review && row.review_new_commits { db::pull_history(&state.pool, row.id).await? } else { Vec::new() };
    let reviewed: Vec<i32> = latest.iter().filter_map(|r| r.pr_number).collect();
    let skipped = model::skipped_now(&row, &pulls, &reviewed, &history);
    let now = limits::now(&state).await;
    let list: Vec<serde_json::Value> = pulls
        .into_iter()
        .map(|p| {
            // Every review of it, oldest first: the first, then follow-ups.
            let reviews: Vec<serde_json::Value> = all.iter().filter(|r| r.pr_number.is_some_and(|n| n as u64 == p.number)).map(model::pull_review_json).collect();
            let review = latest.iter().find(|r| r.pr_number.is_some_and(|n| n as u64 == p.number)).map(|r| {
                json!({
                    "id": r.id,
                    "status": r.status,
                    "headline": r.result.as_ref().map(|j| j.0.headline()),
                    "head_sha": r.head_sha,
                    "trigger": r.trigger,
                    "post": r.post,
                    "posted_at": r.posted_at,
                    "posted_url": r.posted_url,
                    "post_error": r.post_error,
                    "error": r.error,
                    "waiting": now.waiting(&r.status, &r.trigger),
                    "stale": r.head_sha.as_deref().is_some_and(|h| h != p.head_sha),
                })
            });
            let mut v = serde_json::to_value(&p).unwrap_or_default();
            v["review"] = review.unwrap_or(serde_json::Value::Null);
            v["reviews"] = serde_json::Value::Array(reviews);
            v["auto_skipped"] = skipped.get(&p.number).into_iter().flatten().map(|s| json!({ "rule": s, "why": s.why() })).collect();
            v
        })
        .collect();
    let list = check::with_checks(&state.pool, list).await?;
    let paused = state.auto_paused_now().await;
    Ok(Json(json!({ "repository": RepositoryJson::from(row).paused(paused).on(settings_now(&state).await.as_ref()), "pulls": list })))
}

/// `POST /api/repositories/{id}/pulls/{number}/reviews`: queues a review
/// of the pull request (the Review and Review again buttons). When an
/// earlier review of it finished, only the commits since its head are
/// reviewed (a follow-up), unless `full` is true; 409 when there are none,
/// or when a review of it is queued or running (an automatic one that
/// waits for the subscription's limit gives way to this one). Whether it
/// is posted when it finishes is the repository's `auto_post`.
pub async fn review_pull(State(state): AppState, note: Note, Path((id, number)): Path<(String, String)>, ApiJson(new): ApiJson<NewPullReview>) -> Result<impl IntoResponse, ApiError> {
    let row = find_repository(&state, &id).await?;
    let number: u64 = number.parse().ok().filter(|n| *n > 0).ok_or_else(|| ApiError::not_found("pull request"))?;
    let (guidelines, checks) = model::check_pull_review(&new).map_err(ApiError::bad_request)?;
    let name = row.full_name.clone();
    let pull = on_host(&state, "reading the pull request", move |host| host.pull(&name, number)).await?.map_err(|e| ApiError::bad_request(format!("{e:#}")))?;
    let mut queued = model::queue_pull(&row, &pull, Trigger::Manual, guidelines, checks);
    if new.full != Some(true) {
        queued = queued.following();
    }
    start_pull(&state, &note, &row, queued, "").await
}

/// `POST /api/reviews/{id}/rest`: the files this review's ceiling left out,
/// under a new ceiling (the one in force now), at the same commit.
pub async fn review_rest(State(state): AppState, note: Note, Path(id): Path<String>) -> Result<impl IntoResponse, ApiError> {
    let cut = find(&state, &id).await?;
    model::check_rest(&cut).map_err(|why| ApiError::new(StatusCode::CONFLICT, why))?;
    let gone = || ApiError::new(StatusCode::CONFLICT, "The repository was removed, so its pull request cannot be reviewed.");
    let row = db::get_repository(&state.pool, cut.repository_id.ok_or_else(gone)?).await?.ok_or_else(gone)?;
    let (name, number) = (row.full_name.clone(), cut.request.0.pull_number.unwrap_or_default());
    let pull = on_host(&state, "reading the pull request", move |host| host.pull(&name, number)).await?.map_err(|e| ApiError::bad_request(format!("{e:#}")))?;
    let mut queued = model::queue_pull(&row, &pull, Trigger::Manual, cut.request.0.guidelines.clone(), cut.request.0.checks);
    queued.rest_of = Some(cut.id);
    start_pull(&state, &note, &row, queued, &format!(", the files review {} left out", cut.id)).await
}

/// Queues a review of a pull request a person asked for.
async fn start_pull(state: &Arc<ReviewerState>, note: &Note, row: &db::RepositoryRow, queued: model::QueuedPull, what: &str) -> Result<(StatusCode, Json<ReviewJson>), ApiError> {
    let now = limits::now(state).await;
    let queued = queued.over_held(now.hold().is_some());
    let review = match db::insert_pull(&state.pool, Uuid::new_v4(), &queued).await? {
        db::Queued::Inserted(review) => *review,
        db::Queued::InFlight => return Err(ApiError::new(StatusCode::CONFLICT, model::IN_FLIGHT)),
        db::Queued::NothingNew(why) => return Err(ApiError::new(StatusCode::CONFLICT, why)),
    };
    note.target(format!("review {}", review.id));
    note.detail(format!("{} #{}{what}", row.full_name, queued.number));
    check::queued(state, &review, row.rules.0.fail_check_at).await;
    // Published before a worker is woken, so `review.queued` comes before
    // its `review.started`.
    notify::review_queued(&state.pool, &state.events, review.id, &queued.stored, Trigger::Manual.name(), review.follows, now.hold().is_some()).await;
    state.events.publish("pulls.changed", notify::pulls(row.id));
    state.queued.notify_one();
    let review = ReviewJson { limit_warning: now.warning(), ..done(state, review).await };
    Ok((StatusCode::CREATED, Json(review)))
}

/// `GET /api/repositories/{id}/pulls/{number}/reviews`: every review of
/// one pull request here, oldest first (no GitHub request).
pub async fn pull_reviews(State(state): AppState, Path((id, number)): Path<(String, String)>) -> Result<Json<serde_json::Value>, ApiError> {
    let row = find_repository(&state, &id).await?;
    let number: i32 = number.parse().ok().filter(|n| *n > 0).ok_or_else(|| ApiError::not_found("pull request"))?;
    let rows = db::reviews_of_pulls(&state.pool, row.id, &[number]).await?;
    Ok(Json(json!({ "number": number, "reviews": rows.iter().map(model::pull_review_json).collect::<Vec<_>>() })))
}

/// `GET /api/reviews/{id}/post-preview`: the words the review would be
/// posted with, to read and edit before posting. Nothing is sent.
pub async fn post_preview(State(state): AppState, Path(id): Path<String>) -> Result<Json<pipeline::Draft>, ApiError> {
    let row = find(&state, &id).await?;
    let (review, _) = model::postable(&row).map_err(ApiError::bad_request)?;
    let mut draft = pipeline::draft(&review);
    model::with_check_line(&review, &mut draft, None, row.id, &withdrawals::confirmed(&state.pool, row.id, &review).await?);
    Ok(Json(draft))
}

/// The reviews being posted by hand right now, shared with the tasks that
/// post them.
pub type Posting = Arc<Mutex<HashSet<Uuid>>>;

/// One post at a time per review: held from before the row is read until
/// how the post went is written. It lives in the task that posts, not in
/// the request, so a client going away cannot let it go early.
struct PostingGuard {
    posting: Posting,
    id: Uuid,
}

impl PostingGuard {
    fn take(posting: &Posting, id: Uuid) -> Result<Self, ApiError> {
        if !posting.lock().map_err(|e| ApiError::internal("posting", e))?.insert(id) {
            return Err(ApiError::bad_request("This review is being posted already."));
        }
        Ok(PostingGuard { posting: posting.clone(), id })
    }
}

impl Drop for PostingGuard {
    fn drop(&mut self) {
        if let Ok(mut posting) = self.posting.lock() {
            posting.remove(&self.id);
        }
    }
}

/// Runs `work` holding the guard for `id`, in a task of its own: if the
/// request is dropped (the client disconnects) the work still runs to the
/// end, and the guard is let go only when it has, after the write.
async fn post_once<T, F>(posting: &Posting, id: Uuid, work: F) -> Result<T, ApiError>
where
    T: Send + 'static,
    F: Future<Output = Result<T, ApiError>> + Send + 'static,
{
    let guard = PostingGuard::take(posting, id)?;
    let task = tokio::spawn(async move {
        let result = work.await;
        drop(guard);
        result
    });
    task.await.map_err(|e| ApiError::internal("posting", e))?
}

/// `POST /api/reviews/{id}/post`: posts a finished pull request review now,
/// as drafted or as edited (`{body?, comments?: [{finding_id, body, fix?}]}`). A
/// review is posted at most once: the guard for the review is taken first,
/// then the row is read and checked (`posted_at`), posted, and written, so
/// two requests can never both pass the check. The post runs in a task the
/// request cannot cancel (`post_once`).
pub async fn post(State(state): AppState, note: Note, Path(id): Path<String>, body: Result<Bytes, BytesRejection>) -> Result<Json<ReviewJson>, ApiError> {
    let body = body.map_err(|e| http::bytes_rejection(e, model::MAX_BODY_BYTES))?;
    let edit: Option<PostEdit> = if body.iter().all(u8::is_ascii_whitespace) {
        None
    } else {
        Some(serde_json::from_slice(&body).map_err(|e| http::json_error(&e))?)
    };
    let review_id = Uuid::parse_str(&id).map_err(|_| ApiError::not_found("review"))?;
    let work_state = state.clone();
    let work_id = id.clone();
    let kept = post_once(&state.posting, review_id, async move {
        let state = work_state;
        let mut row = find(&state, &work_id).await?;
        let (review, pull) = model::postable(&row).map_err(ApiError::bad_request)?;
        let mut draft = model::apply_edit(pipeline::draft(&review), edit).map_err(ApiError::bad_request)?;
        let ticked = model::mark_ticked(&review, &draft);
        let confirmed = withdrawals::confirmed(&state.pool, row.id, &review).await?;
        model::with_check_line(&review, &mut draft, ticked.as_deref(), row.id, &confirmed);
        let config = state.config.clone();
        let sent = tokio::task::spawn_blocking(move || pipeline::post(&draft, &pull, &config)).await;
        let mut refused = None;
        let attempt = match sent {
            Ok(Ok(posted)) => {
                refused = posted.note();
                if let Some(note) = refused {
                    log::warn("review.posted_with_note", "GitHub refused the review as it was, and took it in a simpler form").review(row.id).word("note", note).write();
                }
                // It is on GitHub now, whatever comes after.
                note.target(format!("review {}", row.id));
                note.detail(&posted.html_url);
                note.happened();
                Ok(posted.html_url)
            }
            Ok(Err(e)) => {
                log::warn("review.not_posted", "a review could not be posted").review(row.id).reason(&e).write();
                Err(format!("Posting to the pull request failed: {e:#}"))
            }
            Err(e) => {
                log::error("review.not_posted", "posting a review stopped unexpectedly").review(row.id).reason(&e).write();
                return Err(ApiError::new(StatusCode::BAD_GATEWAY, format!("Posting to the pull request stopped unexpectedly: {e}")));
            }
        };
        // Written while the guard is still held: the review is free to be
        // posted again only once this is stored.
        let changed = match &attempt {
            Ok(url) => db::set_posted(&state.pool, row.id, url, refused, ticked.as_deref()).await,
            Err(sentence) => db::set_post_error(&state.pool, row.id, sentence).await,
        }?;
        match post_event(row.id, attempt.as_deref().map_err(|_| ()), changed) {
            // The check links to the posted review, and says it is posted.
            Some((kind, data)) => {
                state.events.publish(kind, data);
                check::ended(&state, row.id).await;
            }
            None => log::warn("review.post_not_written", "the post's outcome was not written (posted already or removed meanwhile); nothing published").review(row.id).write(),
        }
        // The answer is what is stored: the failure when it was written,
        // the review as it now is otherwise.
        match (changed, attempt) {
            (true, Err(sentence)) => Err(ApiError::new(StatusCode::BAD_GATEWAY, sentence)),
            (true, Ok(url)) => {
                row.posted_at = Some(chrono::Utc::now());
                row.posted_url = Some(url);
                row.post_error = None;
                row.post_note = refused.map(str::to_string);
                Ok(Some(row))
            }
            (false, _) => Ok(None),
        }
    })
    .await?;
    // It is posted: that is the answer, also when reading it again fails.
    let row = match (find(&state, &id).await, kept) {
        (Ok(row), _) => row,
        (Err(e), Some(row)) => {
            log::warn("review.read_failed", "it was posted, but reading it again failed").review(row.id).reason(&e).write();
            row
        }
        (Err(e), None) => return Err(e),
    };
    Ok(Json(done(&state, row).await))
}

/// The event for a post attempt once its write is known: `review.posted`
/// (with its URL) or `review.post_failed`, and only when the write changed
/// the row. A row posted already or removed meanwhile publishes nothing.
fn post_event(id: Uuid, attempt: Result<&str, ()>, changed: bool) -> Option<(&'static str, serde_json::Value)> {
    if !changed {
        return None;
    }
    Some(match attempt {
        Ok(url) => ("review.posted", notify::posted(id, url)),
        Err(()) => ("review.post_failed", notify::post_failed(id)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::sync::oneshot;

    #[test]
    fn a_post_is_published_only_when_its_outcome_was_written() {
        let id = Uuid::nil();
        let (kind, data) = post_event(id, Ok("https://x/1"), true).unwrap();
        assert_eq!((kind, data["posted_url"].as_str()), ("review.posted", Some("https://x/1")));
        assert_eq!(post_event(id, Err(()), true).unwrap().0, "review.post_failed");
        assert!(post_event(id, Ok("https://x/1"), false).is_none());
        assert!(post_event(id, Err(()), false).is_none());
    }

    #[tokio::test]
    async fn a_dropped_request_keeps_the_guard_until_the_post_is_written() {
        let posting: Posting = Arc::default();
        let id = Uuid::new_v4();
        let (finish, finished) = oneshot::channel::<()>();
        let (wrote, written) = oneshot::channel::<()>();
        let request = post_once(&posting, id, async move {
            let _ = finished.await;
            let _ = wrote.send(());
            Ok(())
        });
        // The client goes away while the post is in flight.
        assert!(tokio::time::timeout(Duration::from_millis(20), request).await.is_err());
        let again = PostingGuard::take(&posting, id).err().expect("a second post must wait");
        assert!(format!("{again:?}").contains("This review is being posted already."));
        // The post goes on to its end, and only then is the guard let go.
        finish.send(()).unwrap();
        written.await.unwrap();
        for _ in 0..100 {
            if !posting.lock().unwrap().contains(&id) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(PostingGuard::take(&posting, id).is_ok());
    }

    #[tokio::test]
    async fn a_failed_post_lets_the_guard_go_and_keeps_its_error() {
        let posting: Posting = Arc::default();
        let id = Uuid::new_v4();
        let err = post_once::<(), _>(&posting, id, async { Err(ApiError::new(StatusCode::BAD_GATEWAY, "Posting to the pull request failed: no")) }).await.err().unwrap();
        assert_eq!(err.into_response().status(), StatusCode::BAD_GATEWAY);
        assert!(posting.lock().unwrap().is_empty());
    }
}
