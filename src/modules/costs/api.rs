//! The costs module's handlers. Each checks the request, reads through the
//! function the shell handed over (a month page by page) and the module's
//! own table, and answers what `model` works out. Saving the budget
//! publishes `costs.changed`, then checks the month (which may publish
//! `costs.budget`); the answer is the saved budget even when the check
//! cannot be made.

use super::model::{self, Month, Spend};
use super::{db, read_month, read_replies, save_and_check, CostsState};
use crate::platform::log;
use crate::server::access::Note;
use crate::server::http::{ApiError, ApiJson};
use axum::extract::{Query, State};
use axum::Json;
use chrono::Utc;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;

type AppState = State<Arc<CostsState>>;
type Params = Query<HashMap<String, String>>;

fn upstream(context: &'static str, e: anyhow::Error) -> ApiError {
    ApiError::internal(context, e)
}

/// `GET /api/costs?month=YYYY-MM`: one month (the current one by default).
pub async fn month(State(state): AppState, Query(q): Params) -> Result<Json<model::MonthCosts>, ApiError> {
    let month = model::month_asked(q.get("month").map(String::as_str), Utc::now()).map_err(ApiError::bad_request)?;
    let replies = read_replies(&state, month, month).await.map_err(|e| upstream("reading the replies", e))?;
    match read_month(&state, month).await.map_err(|e| upstream("reading the reviews", e))? {
        Some((records, complete)) => Ok(Json(model::month_costs(&records, &replies, month, true, !complete))),
        None => Ok(Json(model::month_costs(&[], &[], month, false, false))),
    }
}

/// `GET /api/costs/months`: the last 12 months, oldest first, each read
/// whole or marked as not.
pub async fn months(State(state): AppState) -> Result<Json<Value>, ApiError> {
    let now = Utc::now();
    let mut records = Vec::new();
    let mut cut = Vec::new();
    let replies = read_replies(&state, Month::of(now).back(model::MONTHS - 1), Month::of(now)).await.map_err(|e| upstream("reading the replies", e))?;
    for n in (0..model::MONTHS).rev() {
        let m = Month::of(now).back(n);
        if let Some((list, complete)) = read_month(&state, m).await.map_err(|e| upstream("reading the reviews", e))? {
            records.extend(list);
            if !complete {
                cut.push(m);
            }
        }
    }
    Ok(Json(json!({
        "timezone": "UTC",
        "reviews_available": state.reviews.is_some(),
        "truncated": !cut.is_empty(),
        "months": model::months(&records, &replies, now, &cut),
        "reported_note": model::REPORTED_NOTE,
    })))
}

/// `GET /api/costs/budget`: the budget, this month against it, the
/// projection and whether automatic review is paused. The month's spend not
/// read is answered as `state: "unknown"` with the reason, never as $0.
pub async fn budget(State(state): AppState) -> Result<Json<model::BudgetJson>, ApiError> {
    let now = Utc::now();
    let (budget, _) = db::read(&state.pool).await?;
    let spend = super::spend(&state, Month::of(now)).await;
    Ok(Json(model::budget_json(&budget, now, &spend, state.reviews.is_some())))
}

/// `PUT /api/costs/budget` `{budget_usd?, warn_at_percent?, on_exceed?}`:
/// the keys given change, in one statement; `budget_usd: null` removes the
/// budget.
pub async fn update_budget(State(state): AppState, note: Note, ApiJson(body): ApiJson<Value>) -> Result<Json<model::BudgetJson>, ApiError> {
    let update = model::parse_update(&body).map_err(ApiError::bad_request)?;
    let (saved, checked) = save_and_check(&state, &update).await?;
    note.target("monthly budget");
    note.detail(format!("{}, warn at {}%, {}", saved.monthly_usd.map(|m| format!("${m:.2}")).unwrap_or_else(|| "none".into()), saved.warn_at_percent, saved.on_exceed.name()));
    let now = Utc::now();
    let spend = match checked {
        Ok(current) => current.spend,
        Err(e) => {
            log::error("costs.not_checked", "the budget was saved, but the month could not be checked").reason(e).write();
            Spend::Failed("The budget was saved, but the month could not be checked against it: see the server's log.".into())
        }
    };
    Ok(Json(model::budget_json(&saved, now, &spend, state.reviews.is_some())))
}

