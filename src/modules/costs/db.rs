//! The costs module's queries: the `cost_budget` table, which it owns (one
//! row). The spend is never stored: it is added up from the records.

use super::model::{Budget, BudgetUpdate, Level, OnExceed};
use sqlx::PgPool;

#[derive(sqlx::FromRow)]
struct Row {
    monthly_usd: Option<f64>,
    warn_at_percent: i32,
    on_exceed: String,
    alert_month: Option<String>,
    alert_level: Option<String>,
}

fn to_budget(r: &Row) -> Budget {
    // A value this build does not know is read as the default: warn.
    Budget { monthly_usd: r.monthly_usd, warn_at_percent: r.warn_at_percent, on_exceed: OnExceed::parse(&r.on_exceed).unwrap_or(OnExceed::Warn) }
}

macro_rules! columns {
    () => {
        "monthly_usd::float8 AS monthly_usd, warn_at_percent, on_exceed, alert_month, alert_level"
    };
}

/// The budget, and the highest level already published for a month.
pub async fn read(pool: &PgPool) -> sqlx::Result<(Budget, Option<(String, Level)>)> {
    let row: Row = sqlx::query_as(concat!("SELECT ", columns!(), " FROM cost_budget WHERE id")).fetch_one(pool).await?;
    let alert = match (&row.alert_month, row.alert_level.as_deref().and_then(Level::parse)) {
        (Some(m), Some(l)) => Some((m.clone(), l)),
        _ => None,
    };
    Ok((to_budget(&row), alert))
}

/// Applies an update in one statement: only the keys given change, so two
/// updates of different keys at once never undo each other.
pub async fn update(pool: &PgPool, u: &BudgetUpdate) -> sqlx::Result<Budget> {
    let row: Row = sqlx::query_as(concat!(
        "UPDATE cost_budget SET monthly_usd = CASE WHEN $1 THEN $2::float8::numeric(14, 2) ELSE monthly_usd END,",
        " warn_at_percent = COALESCE($3, warn_at_percent), on_exceed = COALESCE($4, on_exceed), updated_at = now() WHERE id RETURNING ",
        columns!()
    ))
    .bind(u.budget_usd.is_some())
    .bind(u.budget_usd.flatten())
    .bind(u.warn_at_percent)
    .bind(u.on_exceed.map(|o| o.name()))
    .fetch_one(pool)
    .await?;
    Ok(to_budget(&row))
}

/// Stores the level reached in a month, so a crossing is published once.
pub async fn set_alert(pool: &PgPool, month: &str, level: Level) -> sqlx::Result<()> {
    sqlx::query("UPDATE cost_budget SET alert_month = $1, alert_level = $2 WHERE id").bind(month).bind(level.name()).execute(pool).await?;
    Ok(())
}
