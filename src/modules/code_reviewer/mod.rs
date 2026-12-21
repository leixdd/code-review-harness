//! The code reviewer module: ask for a review of a change, watch it run,
//! read its findings.
//!
//! Routes (under `/api`): `GET /repos` (the checkouts a review may name),
//! `POST /estimates` (what a review would cost and which guidelines it
//! would use, without calling a model), `POST /reviews`, `GET /reviews`,
//! `GET /reviews/{id}`, `GET /reviews/{id}/report` (Markdown).
//! Tables: `reviews` (migrations 1000-1999). Page: `/reviews`.
//! It offers other modules nothing yet, and uses none.
//!
//! The logic is the pipeline's; this module queues reviews in Postgres,
//! runs them on its workers and answers the API. The page stays thin.

mod api;
mod db;
pub mod model;
mod worker;

use crate::pipeline::Config;
use crate::server::module::Module;
use crate::shared::types::Material;
use anyhow::{Context, Result};
use axum::routing::{get, post};
use axum::Router;
use sqlx::migrate::Migrator;
use sqlx::PgPool;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::Notify;

/// What the shell needs to switch the module on.
pub static MODULE: Module = Module {
    id: "code_reviewer",
    material: Material::Code,
    order: 1,
    name: "Code reviewer",
    pages: &["/reviews", "/reviews/{*rest}"],
    migrations: &MIGRATIONS,
    bridges: &[],
};

/// Its tables: `migrations/*.sql`, versions 1000-1999.
static MIGRATIONS: Migrator = sqlx::migrate!("src/modules/code_reviewer/migrations");

/// The module's own state.
pub struct ReviewerState {
    pub pool: PgPool,
    pub config: Config,
    /// Checkouts a review may name: the folders directly in here.
    pub repos_dir: PathBuf,
    /// Pasted diffs wait here until their review ends.
    pub diffs_dir: PathBuf,
    /// Wakes a worker when a review is queued.
    pub queued: Notify,
}

pub fn router(state: Arc<ReviewerState>) -> Router {
    Router::new()
        .route("/repos", get(api::list_repos))
        .route("/estimates", post(api::estimate))
        .route("/reviews", post(api::create).get(api::list))
        .route("/reviews/{id}", get(api::one))
        .route("/reviews/{id}/report", get(api::report))
        .layer(axum::extract::DefaultBodyLimit::max(model::MAX_BODY_BYTES))
        .with_state(state)
}

/// Makes the module's folders, requeues what a previous process left
/// running, and starts the workers.
pub async fn start(pool: PgPool, config: Config, data_dir: &Path, repos_dir: &Path, workers: usize) -> Result<Arc<ReviewerState>> {
    let diffs_dir = data_dir.join("diffs");
    tokio::fs::create_dir_all(&diffs_dir).await.with_context(|| format!("creating {}", diffs_dir.display()))?;
    tokio::fs::create_dir_all(repos_dir).await.with_context(|| format!("creating {}", repos_dir.display()))?;
    let requeued = db::requeue_running(&pool).await?;
    if requeued > 0 {
        eprintln!("Requeued {requeued} review(s) left running by a previous process");
    }
    let state = Arc::new(ReviewerState { pool, config, repos_dir: repos_dir.to_path_buf(), diffs_dir, queued: Notify::new() });
    for _ in 0..workers.max(1) {
        tokio::spawn(worker::run(state.clone()));
    }
    Ok(state)
}
