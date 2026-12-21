//! The costs module's handlers. Each checks the request, reads through the
//! function the shell handed over and the module's own table, and answers
//! what `model` works out. Saving the budget publishes `costs.changed`,
//! then checks the month (which may publish `costs.budget`).

use super::model::{self, Month};
use super::{check, db, forget_pause, this_month, CostsState};
use crate::server::http::{ApiError, ApiJson};
use axum::extract::{Query, State};
use axum::Json;
use chrono::Utc;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;

type AppState = State<Arc<CostsState>>;
type Params = Query<HashMap<String, String>>;

fn upstream(context: &str, e: anyhow::Error) -> ApiError {
    ApiError::internal(context, format!("{e:#}"))
}

/// `GET /api/costs?month=YYYY-MM`: one month (the current one by default).
pub async fn month(State(state): AppState, Query(q): Params) -> Result<Json<model::MonthCosts>, ApiError> {
    let month = model::month_asked(q.get("month").map(String::as_str), Utc::now()).map_err(ApiError::bad_request)?;
    let Some(finished_since) = &state.reviews else { return Ok(Json(model::month_costs(&[], month, false, false))) };
    let (records, more) = finished_since(month.start()).await.map_err(|e| upstream("reading the reviews", e))?;
    Ok(Json(model::month_costs(&records, month, true, more)))
}

/// `GET /api/costs/months`: the last 12 months, oldest first.
pub async fn months(State(state): AppState) -> Result<Json<Value>, ApiError> {
    let now = Utc::now();
    let (records, more) = match &state.reviews {
        Some(finished_since) => finished_since(Month::of(now).back(model::MONTHS - 1).start()).await.map_err(|e| upstream("reading the reviews", e))?,
        None => (Vec::new(), false),
    };
    Ok(Json(json!({
        "timezone": "UTC",
        "reviews_available": state.reviews.is_some(),
        "truncated": more,
        "months": model::months(&records, now),
        "reported_note": model::REPORTED_NOTE,
    })))
}

/// `GET /api/costs/budget`: the budget, this month against it, the
/// projection and whether automatic review is paused.
pub async fn budget(State(state): AppState) -> Result<Json<model::BudgetJson>, ApiError> {
    let now = Utc::now();
    let current = this_month(&state, now).await.map_err(|e| upstream("reading the budget", e))?;
    Ok(Json(model::budget_json(&current.budget, now, &current.spent, state.reviews.is_some(), current.truncated)))
}

/// `PUT /api/costs/budget` `{budget_usd?, warn_at_percent?, on_exceed?}`:
/// the keys given change; `budget_usd: null` removes the budget.
pub async fn update_budget(State(state): AppState, ApiJson(body): ApiJson<Value>) -> Result<Json<model::BudgetJson>, ApiError> {
    let (current, _) = db::read(&state.pool).await?;
    let next = model::apply_update(&current, &body).map_err(ApiError::bad_request)?;
    db::save(&state.pool, &next).await?;
    forget_pause(&state);
    let now = Utc::now();
    state.events.publish("costs.changed", json!({"month": Month::of(now).name()}));
    let checked = check(&state).await.map_err(|e| upstream("checking the month against the budget", e))?;
    Ok(Json(model::budget_json(&checked.budget, now, &checked.spent, state.reviews.is_some(), checked.truncated)))
}
