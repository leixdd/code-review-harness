//! Calibrating the decision model's lines (backlog B-34, decision 0026):
//! the decision model's profile (the lines its checks are labelled with),
//! calibration runs (the evaluation set run on the server's own models, or
//! a stored run brought in) and the handlers of `/api/calibration...`. The
//! maths is the `calibrate_checks` tool's; the JSON and the checks are
//! `model`'s; the queries `db`'s. A change is published as
//! `calibration.changed` once written.

use super::model::{self, NewLabel, NewLines};
use super::{db, notify, ReviewerState};
use crate::pipeline::{self, evaluate, CheckLines, Checker, Config, LinesSource};
use crate::platform::log;
use crate::server::access::Note;
use crate::server::http::{ApiError, ApiJson};
use crate::shared::types::CalibrationPoint;
use crate::tools::score_review::EvalReport;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use serde_json::{json, Value};
use std::sync::Arc;
use uuid::Uuid;

type AppState = State<Arc<ReviewerState>>;

/// Said before a run starts, by the API and the page: it is paid for.
const COST_NOTICE: &str = "A calibration run reviews every case of the evaluation set with the review model and checks every finding with the decision model, as real reviews do: it uses model calls (on the API they are paid; on a login they count against its limits; the decision model's calls are paid either way).";

/// The lines a review started now is labelled with, and where they come
/// from: the server's flag (`REVIEWER_CONFIRM_AT`), else the decision
/// model's profile, else none (the instruction file's). A profile that
/// cannot be read leaves the file's lines, said in the log; the review's
/// record says which lines it used.
/// The decision model is `decision_model`: the one in force for the review
/// (the models per job, decision 0032).
pub async fn lines_for(state: &ReviewerState, decision_model: &str) -> Option<CheckLines> {
    if state.config.check_lines.is_some() {
        return state.config.check_lines;
    }
    let profile = db::decision_profile(&state.pool, decision_model).await;
    if let Err(e) = &profile {
        log::warn("calibration.read_failed", "the decision model's profile could not be read, so the instruction file's lines are used").reason(e).write();
    }
    model::lines_for_review(state.config.check_lines, profile.ok())
}

/// The server's settings as a review started now would have them (the
/// models per job saved on the Settings page, the lines); a job with no
/// key is refused only with `need_keys`.
async fn config_now(state: &ReviewerState, need_keys: bool) -> Result<Config, ApiError> {
    super::job_models::config_with_saved(state, need_keys).await.map_err(|why| ApiError::bad_request(why.to_string()))
}

fn run_json(row: &db::CalibrationRow) -> Value {
    let counts = row.summary.as_ref().map(|s| s.0["counts"].clone()).unwrap_or(Value::Null);
    json!({
        "id": row.id,
        "created_at": row.created_at,
        "status": row.status,
        "source": row.source,
        "provider": row.provider,
        "review_model": row.review_model,
        "decision_model": row.decision_model,
        "counts": counts,
        "error": row.error,
        "usage": row.usage.as_ref().map(|u| &u.0),
    })
}

fn calibration_of(row: &db::CalibrationRow) -> Value {
    let points: &[CalibrationPoint] = row.points.as_ref().map(|p| p.0.as_slice()).unwrap_or(&[]);
    let mut v = model::calibration_json(points);
    v["run_id"] = json!(row.id);
    v["created_at"] = json!(row.created_at);
    v["source"] = json!(row.source);
    v["review_model"] = json!(row.review_model);
    v
}

/// `GET /api/calibration`.
pub async fn get(State(state): AppState) -> Result<Json<Value>, ApiError> {
    calibration_json(&state).await.map(Json)
}

async fn calibration_json(state: &ReviewerState) -> Result<Value, ApiError> {
    let now = config_now(state, false).await?;
    calibration_json_with(state, &now).await
}

/// `calibration_json` for the settings already resolved (`now`), so an
/// answer describes the decision model a change was just made for.
async fn calibration_json_with(state: &ReviewerState, now: &Config) -> Result<Value, ApiError> {
    let decision_model = &now.classifier.model;
    let config = now.clone();
    let (file_confirm, file_reject) = tokio::task::spawn_blocking(move || pipeline::file_lines(&config)).await.map_err(|e| ApiError::internal("reading the lines", e))?;
    let (lines, source) = match &state.config.check_lines {
        Some(l) => ((l.confirm_at, l.reject_at), LinesSource::Flag),
        None => match db::decision_profile(&state.pool, decision_model).await? {
            Some(p) => (p, LinesSource::Profile),
            None => ((file_confirm, file_reject), LinesSource::File),
        },
    };
    let run = db::newest_calibration_run(&state.pool, decision_model, false).await?;
    let done = match &run {
        Some(r) if r.status == "done" => None,
        _ => db::newest_calibration_run(&state.pool, decision_model, true).await?,
    };
    let done_row = done.as_ref().or(run.as_ref().filter(|r| r.status == "done"));
    Ok(json!({
        "decision_model": decision_model,
        "check_with": pipeline::checker(now).name(),
        "check_source": pipeline::describe_checks(now),
        "review_model": now.provider.describe(&now.model),
        "lines": {"confirm_at": lines.0, "reject_at": lines.1, "source": source.name()},
        "default_lines": {"confirm_at": file_confirm, "reject_at": file_reject},
        "eval_dir": state.eval_dir.display().to_string(),
        "cost_notice": COST_NOTICE,
        "run": run.as_ref().map(run_json),
        "calibration": done_row.map(calibration_of),
    }))
}

fn not_the_decision_model(config: &Config) -> Option<ApiError> {
    (pipeline::checker(config) != Checker::Decision).then(|| {
        ApiError::bad_request(format!(
            "The second look is not taken by the decision model on this server ({}), so there are no lines to calibrate. Give the server a key for the decision model (REVIEWER_CLASSIFIER_KEY, or NOVITA_API_KEY) and set the check job to auto or decision (REVIEWER_CHECK_PROVIDER, REVIEWER_CHECK_WITH or the Settings page).",
            pipeline::describe_checks(config)
        ))
    })
}

/// `POST /api/calibration/runs`: queues a run of the evaluation set on the
/// server's own models and starts it off the request; one at a time.
pub async fn start_run(State(state): AppState, note: Note) -> Result<(StatusCode, Json<Value>), ApiError> {
    let config = config_now(&state, true).await?;
    if let Some(e) = not_the_decision_model(&config) {
        return Err(e);
    }
    if !state.eval_dir.is_dir() {
        return Err(ApiError::bad_request(format!(
            "The evaluation set is not at {} on the server: start the server from the repository's folder, or set REVIEWER_EVAL_DIR to the cases folder.",
            state.eval_dir.display()
        )));
    }
    let id = Uuid::new_v4();
    // Claimed in this process first: a second request waits for no write.
    let active = Active::claim(&state.calibrating, id).ok_or_else(|| ApiError::new(StatusCode::CONFLICT, ALREADY))?;
    let new = || db::NewCalibrationRun {
        id,
        status: "queued",
        source: "run",
        provider: config.provider.name(),
        review_model: &config.model,
        decision_model: &config.classifier.model,
        points: None,
        summary: None,
        usage: None,
    };
    let row = match db::insert_calibration_run(&state.pool, new()).await? {
        Some(row) => row,
        None => {
            // A row still queued or running with no task of this process
            // behind it (its last write failed, or its task stopped): it
            // can never finish, so it is failed and the new run goes ahead.
            // One server process per database, as the queue assumes.
            let stale = db::fail_unfinished_calibration_runs(&state.pool, STOPPED).await?;
            if stale > 0 {
                log::warn("calibration.stale", "runs left queued or running with no task were marked failed").count("runs", stale).write();
                state.events.publish("calibration.changed", notify::calibration(None, Some("failed"), "run"));
            }
            db::insert_calibration_run(&state.pool, new()).await?.ok_or_else(|| ApiError::new(StatusCode::CONFLICT, ALREADY))?
        }
    };
    state.events.publish("calibration.changed", notify::calibration(Some(id), Some("queued"), "run"));
    note.target(format!("calibration run {id}"));
    tokio::spawn(run(state.clone(), id, config, active));
    let mut answer = run_json(&row);
    answer["notice"] = json!(COST_NOTICE);
    Ok((StatusCode::ACCEPTED, Json(answer)))
}

const ALREADY: &str = "A calibration run is already queued or running: wait for it to finish.";
const STOPPED: &str = "This calibration run stopped before it could record how it ended: start it again.";

/// The calibration run this process is running, if any. Held by the run's
/// task: let go when the task ends, however it ends (a panic included).
pub type Calibrating = Arc<std::sync::Mutex<Option<Uuid>>>;

struct Active {
    slot: Calibrating,
}

impl Active {
    fn claim(slot: &Calibrating, id: Uuid) -> Option<Active> {
        let mut held = slot.lock().unwrap_or_else(|e| e.into_inner());
        if held.is_some() {
            return None;
        }
        *held = Some(id);
        Some(Active { slot: slot.clone() })
    }
}

impl Drop for Active {
    fn drop(&mut self) {
        *self.slot.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

/// A run's last write, tried three times; false when it never went in.
async fn write_end<F, Fut>(id: Uuid, what: &'static str, write: F) -> bool
where
    F: Fn() -> Fut,
    Fut: std::future::Future<Output = sqlx::Result<bool>>,
{
    for attempt in 1..=3 {
        match write().await {
            Ok(changed) => return changed,
            Err(e) => {
                log::error("calibration.write_failed", "how a run ended could not be written").id("run", id).word("status", what).attempt(attempt as u32).reason(e).write();
                tokio::time::sleep(std::time::Duration::from_secs(attempt)).await;
            }
        }
    }
    false
}

/// Runs the evaluation set for calibration run `id`, off the async
/// runtime, and stores its points or why it failed. It goes on only if the
/// run was still queued (claimed conditionally), and its end is written
/// only over `running`, so a run failed meanwhile is never turned back.
/// `_active` is held to the end. A run whose last write never goes in stays
/// `running` with no task, and the next start marks it failed.
async fn run(state: Arc<ReviewerState>, id: Uuid, mut config: Config, _active: Active) {
    let publish = |status: &str| state.events.publish("calibration.changed", notify::calibration(Some(id), Some(status), "run"));
    match db::set_calibration_running(&state.pool, id).await {
        Ok(true) => publish("running"),
        Ok(false) => {
            log::warn("calibration.not_run", "a run was no longer queued, so it does not run").id("run", id).write();
            return;
        }
        Err(e) => {
            log::error("calibration.write_failed", "a run could not be marked running, so it does not run").id("run", id).reason(e).write();
            let _ = write_end(id, "failed", || db::fail_calibration_run(&state.pool, id, "The run could not be started: the database did not answer.", None)).await;
            publish("failed");
            return;
        }
    }
    let dir = state.eval_dir.clone();
    config.cli.on_limits = Some(super::limits::sink(&state, &config.model, Default::default()));
    config.cli.limits_known = Some(super::limits::last_read(&state));
    let result = tokio::task::spawn_blocking(move || evaluate::evaluate(&dir, &[], &config, &|c| log::info("calibration.case_done", "a case of the evaluation set was done").id("run", id).case(&c.name).write())).await;
    let (status, written) = match result {
        Ok(Ok(report)) if report.points.is_empty() => {
            let usage = model::calibration_usage(&report);
            ("failed", write_end(id, "failed", || db::fail_calibration_run(&state.pool, id, "The run finished but no finding was checked by the decision model, so it gives no points.", Some(usage.clone()))).await)
        }
        Ok(Ok(report)) => {
            let (summary, usage) = (model::calibration_summary(&report.points), model::calibration_usage(&report));
            ("done", write_end(id, "finished", || db::finish_calibration_run(&state.pool, id, &report.points, summary.clone(), usage.clone())).await)
        }
        Ok(Err(e)) => {
            let why = format!("The evaluation set could not be run: {e:#}");
            ("failed", write_end(id, "failed", || db::fail_calibration_run(&state.pool, id, &why, None)).await)
        }
        Err(e) => {
            let why = format!("The run stopped unexpectedly: {e}");
            ("failed", write_end(id, "failed", || db::fail_calibration_run(&state.pool, id, &why, None)).await)
        }
    };
    if written {
        publish(status);
    } else {
        log::error("calibration.write_failed", "how a run ended was not written (it was failed meanwhile, or the database did not answer)").id("run", id).write();
    }
}

/// `POST /api/calibration/runs/import`: a stored run's `eval.json`, kept
/// as a run of the current decision model (source `import`). A run stored
/// before points were recorded is scored again with the server's
/// evaluation set to make them (no model).
pub async fn import(State(state): AppState, note: Note, ApiJson(report): ApiJson<EvalReport>) -> Result<(StatusCode, Json<Value>), ApiError> {
    let now = config_now(&state, false).await?;
    if let Some(e) = not_the_decision_model(&now) {
        return Err(e);
    }
    let dir = state.eval_dir.clone();
    let stored = report.clone();
    let points = tokio::task::spawn_blocking(move || evaluate::points_of(&stored, &dir))
        .await
        .map_err(|e| ApiError::internal("reading the stored run", e))?
        .map_err(|e| ApiError::bad_request(format!("This run has no points and could not be scored again with the evaluation set at {}: {e:#}", state.eval_dir.display())))?;
    let model_name = now.classifier.model.clone();
    model::check_import(&report, points.len(), &model_name).map_err(ApiError::bad_request)?;
    let id = Uuid::new_v4();
    let row = db::insert_calibration_run(
        &state.pool,
        db::NewCalibrationRun {
            id,
            status: "done",
            source: "import",
            provider: &report.provider,
            review_model: &report.model,
            decision_model: &model_name,
            points: Some(&points),
            summary: Some(model::calibration_summary(&points)),
            usage: Some(model::calibration_usage(&report)),
        },
    )
    .await?
    .ok_or_else(|| ApiError::internal("storing the run", "the insert was refused"))?;
    state.events.publish("calibration.changed", notify::calibration(Some(id), Some("done"), "run"));
    note.target(format!("calibration run {id}"));
    let mut answer = run_json(&row);
    answer["calibration"] = calibration_of(&row);
    Ok((StatusCode::CREATED, Json(answer)))
}

/// `PUT /api/calibration/lines`: stores the lines as the current decision
/// model's profile; reviews started from now on use them.
pub async fn put_lines(State(state): AppState, note: Note, ApiJson(new): ApiJson<NewLines>) -> Result<Json<Value>, ApiError> {
    let (confirm, reject) = model::check_lines(&new).map_err(ApiError::bad_request)?;
    let now = config_now(&state, false).await?;
    db::set_decision_profile(&state.pool, &now.classifier.model, confirm, reject).await?;
    note.target(&now.classifier.model);
    note.detail(format!("confirm at {confirm}, reject below {reject}"));
    note.happened();
    state.events.publish("calibration.changed", notify::calibration(None, None, "lines"));
    calibration_json_with(&state, &now).await.map(Json)
}

/// `DELETE /api/calibration/lines`: back to the instruction file's lines.
pub async fn delete_lines(State(state): AppState, note: Note) -> Result<Json<Value>, ApiError> {
    let now = config_now(&state, false).await?;
    db::delete_decision_profile(&state.pool, &now.classifier.model).await?;
    note.target(&now.classifier.model);
    note.happened();
    state.events.publish("calibration.changed", notify::calibration(None, None, "lines"));
    calibration_json_with(&state, &now).await.map(Json)
}

/// `PUT /api/calibration/runs/{id}/points/{key}`: a person labels a point
/// of a finished run; the answer is the run's calibration worked out again.
pub async fn label_point(State(state): AppState, note: Note, Path((id, key)): Path<(String, String)>, ApiJson(new): ApiJson<NewLabel>) -> Result<Json<Value>, ApiError> {
    let id = Uuid::parse_str(&id).map_err(|_| ApiError::not_found("calibration run"))?;
    let label = model::check_label(&new).map_err(ApiError::bad_request)?;
    match db::relabel_point(&state.pool, id, &key, label, model::calibration_summary).await? {
        None => Err(ApiError::not_found("finished calibration run")),
        Some(None) => Err(ApiError::not_found("point")),
        Some(Some(_)) => {
            note.target(format!("calibration run {id}"));
            note.detail(format!("point {key}"));
            note.happened();
            state.events.publish("calibration.changed", notify::calibration(Some(id), Some("done"), "labels"));
            let row = db::calibration_run(&state.pool, id).await?.ok_or_else(|| ApiError::not_found("calibration run"))?;
            Ok(Json(calibration_of(&row)))
        }
    }
}
