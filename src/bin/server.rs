//! `reviewer-server`: the HTTP API, the queue's workers and the web page.

use anyhow::{bail, Result};
use clap::Parser;
use reviewer::pipeline::Config;
use reviewer::platform::prompts::DEFAULT_DIR;
use reviewer::server::{self, Enabled, Settings, DEFAULT_MODULES};
use reviewer::tools::split_diff::DEFAULT_BATCH_CHARS;
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(name = "reviewer-server", version, about = "The reviewer's API, workers and web page")]
struct Args {
    #[arg(long, env = "DATABASE_URL", hide_env_values = true)]
    database_url: String,
    /// The modules switched on (a comma list).
    #[arg(long, env = "REVIEWER_MODULES", default_value = DEFAULT_MODULES)]
    modules: String,
    /// The folder that holds the modules' folders (each module's web files are in <dir>/<id>/ui/web/).
    #[arg(long, env = "REVIEWER_MODULES_DIR", default_value = "src/modules")]
    modules_dir: PathBuf,
    /// The server's own files.
    #[arg(long, env = "REVIEWER_DATA_DIR", default_value = "data")]
    data_dir: PathBuf,
    /// The folder that holds the git checkouts a review may name (default: <data>/repos).
    #[arg(long, env = "REVIEWER_REPOS_DIR")]
    repos_dir: Option<PathBuf>,
    #[arg(long, env = "REVIEWER_BIND", default_value = "127.0.0.1:8090")]
    bind: String,
    /// Reviews run at once.
    #[arg(long, env = "REVIEWER_WORKERS", default_value_t = 1)]
    workers: usize,
    #[arg(long, env = "REVIEWER_WEB_DIR", default_value = "web")]
    web_dir: PathBuf,

    #[arg(long, env = "REVIEWER_MODEL", default_value = "deepseek/deepseek-v4.1-flash")]
    model: String,
    #[arg(long, env = "REVIEWER_LLM_URL", default_value = "https://api.novita.ai/openai/v1")]
    llm_url: String,
    /// The API key (REVIEWER_API_KEY, else NOVITA_API_KEY).
    #[arg(long, env = "REVIEWER_API_KEY", hide_env_values = true)]
    api_key: Option<String>,
    #[arg(long, env = "REVIEWER_LLM_INPUT_PRICE", default_value_t = 0.30)]
    llm_input_price: f64,
    #[arg(long, env = "REVIEWER_LLM_OUTPUT_PRICE", default_value_t = 1.20)]
    llm_output_price: f64,
    #[arg(long, env = "REVIEWER_PROMPTS_DIR", default_value = DEFAULT_DIR)]
    prompts_dir: PathBuf,
    #[arg(long, env = "REVIEWER_BATCH_CHARS", default_value_t = DEFAULT_BATCH_CHARS)]
    batch_chars: usize,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    let Some(api_key) = args.api_key.or_else(|| std::env::var("NOVITA_API_KEY").ok()).filter(|k| !k.trim().is_empty()) else {
        bail!("no API key: set REVIEWER_API_KEY (or NOVITA_API_KEY) in the shell");
    };
    let config = Config {
        llm_url: args.llm_url,
        api_key,
        model: args.model,
        input_price: args.llm_input_price,
        output_price: args.llm_output_price,
        prompts_dir: args.prompts_dir,
        batch_chars: args.batch_chars,
    };
    let settings = Settings {
        database_url: args.database_url,
        repos_dir: args.repos_dir.unwrap_or_else(|| args.data_dir.join("repos")),
        data_dir: args.data_dir,
        bind: args.bind,
        workers: args.workers.clamp(1, 16),
        web_dir: args.web_dir,
        modules: Enabled::parse(&args.modules)?,
        modules_dir: args.modules_dir,
    };
    server::serve(settings, config).await
}
