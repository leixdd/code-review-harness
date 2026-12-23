//! `reviewer-server`: the HTTP API, the queue's workers and the web page.

use anyhow::{bail, Result};
use clap::Parser;
use reviewer::pipeline::{self, jobs, CheckChoice, CheckLines, ClassifierConfig, Config, ContextSetting, Globals, Job, JobChoice, JobSettings, KeySources};
use reviewer::platform::log;
use reviewer::platform::prompts::DEFAULT_DIR;
use reviewer::platform::provider::{parse_cli_effort, CliSettings, Provider, DEFAULT_CLASSIFIER_MODEL, DEFAULT_CLASSIFIER_PRICE, DEFAULT_CLI_TIMEOUT_SECS};
use reviewer::shared::ceiling::{self, Ceiling};
use reviewer::shared::github::{self, TokenSource, DEFAULT_API_URL};
use reviewer::shared::vulns;
use reviewer::modules::accounts;
use reviewer::modules::code_reviewer::WebhookSecrets;
use reviewer::modules::notifications::{Channels, Pace};
use reviewer::server::guard::{Front, PublicUrl};
use reviewer::server::{self, Enabled, Settings, DEFAULT_MODULES};
use reviewer::tools::read_context::DEFAULT_BUDGET_CHARS;
use reviewer::tools::split_diff::DEFAULT_BATCH_CHARS;
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(clap::Subcommand, Debug)]
enum Command {
    /// Accounts, on the server's machine: the first admin is made here.
    #[command(subcommand)]
    Account(accounts::command::Command),
}

#[derive(Parser, Debug)]
#[command(name = "reviewer-server", version, about = "The reviewer's API, workers and web page")]
struct Args {
    /// Without a command, the server runs.
    #[command(subcommand)]
    command: Option<Command>,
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
    /// The address people open when it is not this machine's own, as https://reviews.example.com: a proxy with TLS in front. With https the cookies are sent over https only.
    #[arg(long, env = "REVIEWER_PUBLIC_URL")]
    public_url: Option<String>,
    /// A proxy of yours is in front and adds the caller's address as the last of X-Forwarded-For. Never set it otherwise: anyone could then write any address there.
    #[arg(long, env = "REVIEWER_BEHIND_PROXY", default_value = "off", value_parser = pipeline::parse_on_off, action = clap::ArgAction::Set)]
    behind_proxy: bool,
    /// The web shell's folder; `none` serves only /api (for a front end deployed elsewhere, or a desktop app).
    #[arg(long, env = "REVIEWER_WEB_DIR", default_value = "web")]
    web_dir: PathBuf,
    /// Seconds between looks at the repositories with automatic review on (at least 15).
    #[arg(long, env = "REVIEWER_POLL_SECS", default_value_t = 60)]
    poll_secs: u64,
    /// Minutes between reads of the +1/-1 reactions on posted review comments (the insights module); 0: never.
    #[arg(long, env = "REVIEWER_REACTIONS_MINS", default_value_t = 60)]
    reactions_mins: u64,
    /// Reviews posted in the last this many days have their reactions read (1 to 90).
    #[arg(long, env = "REVIEWER_REACTIONS_DAYS", default_value_t = 14)]
    reactions_days: i64,
    /// Minutes between reads of whether reviewed pull requests are open, merged or closed (the insights module); 0: never.
    #[arg(long, env = "REVIEWER_PULL_STATES_MINS", default_value_t = 60)]
    pull_states_mins: u64,
    /// GitHub's API (GitHub Enterprise's, or a stand-in).
    #[arg(long, env = "REVIEWER_GITHUB_API_URL", default_value = DEFAULT_API_URL)]
    github_api_url: String,
    /// A GitHub token; else GITHUB_TOKEN, GH_TOKEN, then the GitHub CLI's login on this machine (gh auth token).
    #[arg(long, env = "REVIEWER_GITHUB_TOKEN", hide_env_values = true)]
    github_token: Option<String>,

    /// Where the model calls go: api (the default), claude-cli or opencode-cli (a command-line agent on this machine's login).
    #[arg(long, env = "REVIEWER_PROVIDER")]
    provider: Option<Provider>,
    /// The model. With api, deepseek/deepseek-v4.1-flash by default; with a command-line agent, passed only when set.
    #[arg(long, env = "REVIEWER_MODEL")]
    model: Option<String>,
    #[arg(long, env = "REVIEWER_CLAUDE_BIN", default_value = "claude")]
    claude_bin: String,
    #[arg(long, env = "REVIEWER_OPENCODE_BIN", default_value = "opencode")]
    opencode_bin: String,
    /// The OpenCode agent to answer as: define one with every tool denied.
    #[arg(long, env = "REVIEWER_OPENCODE_AGENT")]
    opencode_agent: Option<String>,
    /// Claude Code's --effort (default medium; `default` for none).
    #[arg(long, env = "REVIEWER_CLI_EFFORT", value_parser = parse_cli_effort)]
    cli_effort: Option<String>,
    #[arg(long, env = "REVIEWER_CLI_TIMEOUT_SECS", default_value_t = DEFAULT_CLI_TIMEOUT_SECS)]
    cli_timeout_secs: u64,
    #[arg(long, env = "REVIEWER_LLM_URL")]
    llm_url: Option<String>,
    /// The API key; else REVIEWER_API_KEY, else NOVITA_API_KEY (read through `KeySources`).
    #[arg(long)]
    api_key: Option<String>,
    #[arg(long, env = "REVIEWER_LLM_INPUT_PRICE", default_value_t = 0.30)]
    llm_input_price: f64,
    #[arg(long, env = "REVIEWER_LLM_OUTPUT_PRICE", default_value_t = 1.20)]
    llm_output_price: f64,
    #[arg(long, env = "REVIEWER_PROMPTS_DIR", default_value = DEFAULT_DIR)]
    prompts_dir: PathBuf,
    #[arg(long, env = "REVIEWER_BATCH_CHARS", default_value_t = DEFAULT_BATCH_CHARS)]
    batch_chars: usize,
    /// OSV.dev's API (a mirror, or a stand-in). Which sources a review uses is a setting (the Settings page).
    #[arg(long, env = "REVIEWER_OSV_URL", default_value = vulns::DEFAULT_OSV_URL)]
    osv_url: String,
    /// CISA's catalogue of known exploited vulnerabilities, as JSON (a mirror, or a stand-in).
    #[arg(long, env = "REVIEWER_KEV_URL", default_value = vulns::DEFAULT_KEV_URL)]
    kev_url: String,
    /// decision, chat or auto (see the CLI's --check-with).
    #[arg(long, env = "REVIEWER_CHECK_WITH")]
    check_with: Option<CheckChoice>,
    #[arg(long, env = "REVIEWER_CLASSIFIER_URL")]
    classifier_url: Option<String>,
    /// The decision model's key; else REVIEWER_CLASSIFIER_KEY (see `KeySources::classifier_key` for the order).
    #[arg(long)]
    classifier_key: Option<String>,
    #[arg(long, env = "REVIEWER_CLASSIFIER_MODEL")]
    classifier_model: Option<String>,
    #[arg(long, env = "REVIEWER_CLASSIFIER_PRICE", default_value_t = DEFAULT_CLASSIFIER_PRICE)]
    classifier_price: f64,
    /// Give the reviewer unchanged code from the repository beside the diff (the definitions the change is in and uses): on or off.
    #[arg(long, env = "REVIEWER_CONTEXT", default_value = "on", value_parser = pipeline::parse_on_off, action = clap::ArgAction::Set)]
    context: bool,
    /// The most characters of that context per batch.
    #[arg(long, env = "REVIEWER_CONTEXT_CHARS", default_value_t = DEFAULT_BUDGET_CHARS)]
    context_chars: usize,
    /// The most one review may cost in US dollars, where the review's model has a price per call: 0.50, or off. Unset, the Settings page's (at first $1). A repository's own is over it.
    #[arg(long, env = "REVIEWER_MAX_COST", value_parser = |s: &str| ceiling::parse_cost(s, "--max-cost"))]
    max_cost: Option<f64>,
    /// The same in input tokens, for reviews on a login, which has no price per call. Unset, the Settings page's (at first 1,000,000).
    #[arg(long, env = "REVIEWER_MAX_INPUT_TOKENS", value_parser = |s: &str| ceiling::parse_tokens(s, "--max-input-tokens"))]
    max_input_tokens: Option<u64>,
    /// The decision check's confirm line for every review, over the decision model's profile and the instruction file (95% or 0.95). Give --reject-at with it.
    /// Else REVIEWER_CONFIRM_AT (both lines from the flags, or both from the environment).
    #[arg(long)]
    confirm_at: Option<String>,
    /// The decision check's reject line (30% or 0.3), below the confirm line. Give --confirm-at with it.
    /// Else REVIEWER_REJECT_AT.
    #[arg(long)]
    reject_at: Option<String>,
    /// The evaluation set a calibration run reviews (the Calibration page's "Run the evaluation set now").
    #[arg(long, env = "REVIEWER_EVAL_DIR", default_value = "devtools/eval/cases")]
    eval_dir: PathBuf,

    /// The server's log on standard error: `text` (readable lines) or `json` (one object per line).
    #[arg(long, env = "REVIEWER_LOG_FORMAT", default_value = "text")]
    log_format: log::Format,
    /// The least serious lines logged: error, warn, info or debug (debug has a line for each request).
    #[arg(long, env = "REVIEWER_LOG_LEVEL", default_value = "info")]
    log_level: log::Level,
    /// The metrics also count reviews by repository, for so many of them, the rest as `other`; 0: not at all.
    #[arg(long, env = "REVIEWER_METRICS_REPOSITORIES", default_value_t = 0)]
    metrics_repositories: usize,
    /// Seconds after a notification in which what else happens is gathered into the channel's next one.
    #[arg(long, env = "REVIEWER_NOTIFY_GATHER_SECS", default_value_t = 300, value_parser = clap::value_parser!(u32).range(0..=86_400))]
    notify_gather_secs: u32,
    /// The most notifications a channel gets in an hour.
    #[arg(long, env = "REVIEWER_NOTIFY_HOURLY", default_value_t = 6, value_parser = clap::value_parser!(u32).range(1..=100))]
    notify_hourly: u32,
    /// Seconds before a notification that was not taken is tried again; four times as long before each next of 5 tries.
    #[arg(long, env = "REVIEWER_NOTIFY_RETRY_SECS", default_value_t = 30, value_parser = clap::value_parser!(u32).range(1..=600))]
    notify_retry_secs: u32,

    /// Each job's own provider, model, effort and base URL (see the CLI's
    /// --review-provider): over the old global ones and the Settings page's
    /// stored "Models per job". Else REVIEWER_REVIEW_PROVIDER and so on.
    #[arg(long)]
    review_provider: Option<String>,
    #[arg(long)]
    review_model: Option<String>,
    #[arg(long)]
    review_effort: Option<String>,
    #[arg(long)]
    review_base_url: Option<String>,
    #[arg(long)]
    check_provider: Option<String>,
    #[arg(long)]
    check_model: Option<String>,
    #[arg(long)]
    check_effort: Option<String>,
    #[arg(long)]
    check_base_url: Option<String>,
    /// The reply job's, for repositories whose rules answer replies to review comments: the model that answers them (REVIEWER_REPLY_PROVIDER, ...).
    #[arg(long)]
    reply_provider: Option<String>,
    #[arg(long)]
    reply_model: Option<String>,
    #[arg(long)]
    reply_effort: Option<String>,
    #[arg(long)]
    reply_base_url: Option<String>,
    /// The summary job's, for repositories whose rules add a summary of the change (as the CLI's).
    #[arg(long)]
    summary_provider: Option<String>,
    #[arg(long)]
    summary_model: Option<String>,
    #[arg(long)]
    summary_effort: Option<String>,
    #[arg(long)]
    summary_base_url: Option<String>,
}

#[tokio::main]
async fn main() -> Result<()> {
    let mut args = Args::parse();
    if let Some(Command::Account(command)) = args.command.take() {
        return server::account_command(&args.database_url, command).await;
    }
    let json = args.log_format == log::Format::Json;
    server::start_log(args.log_level, args.log_format);
    let ended = run(args).await;
    if let (Err(e), true) = (&ended, json) {
        // As text the reason is printed for people as `main` answers it.
        log::error("stop.failed", "the server did not start, or stopped").setting("reason", &format!("{e:#}")).write();
        log::flush();
        std::process::exit(1);
    }
    log::flush();
    ended
}

async fn run(args: Args) -> Result<()> {
    let front = Front {
        public_url: args.public_url.filter(|u| !u.trim().is_empty()).map(|u| PublicUrl::parse(&u)).transpose()?,
        behind_proxy: args.behind_proxy,
    };
    let env = |name: &str| std::env::var(name).ok();
    let keys = KeySources::read(args.api_key, args.classifier_key, &env);
    let given = |v: Option<String>| v.filter(|u| !u.trim().is_empty());
    let globals = Globals {
        provider: args.provider,
        model: given(args.model),
        llm_url: given(args.llm_url),
        cli_effort: args.cli_effort.clone(),
        api_effort: given(env("REVIEWER_REASONING_EFFORT")),
        check_with: args.check_with,
        classifier_url: given(args.classifier_url),
        classifier_model: given(args.classifier_model),
    };
    let mut job_env = BTreeMap::new();
    job_env.insert(Job::Review, jobs::job_from_env(Job::Review, JobChoice::new(args.review_provider, args.review_model, args.review_effort, args.review_base_url), &env));
    job_env.insert(Job::Check, jobs::job_from_env(Job::Check, JobChoice::new(args.check_provider, args.check_model, args.check_effort, args.check_base_url), &env));
    job_env.insert(Job::Summary, jobs::job_from_env(Job::Summary, JobChoice::new(args.summary_provider, args.summary_model, args.summary_effort, args.summary_base_url), &env));
    job_env.insert(Job::Reply, jobs::job_from_env(Job::Reply, JobChoice::new(args.reply_provider, args.reply_model, args.reply_effort, args.reply_base_url), &env));
    // Read once at startup; the log says where it came from, never what it is.
    let github = match args.github_token.filter(|t| !t.trim().is_empty()) {
        Some(t) => Some((t, TokenSource::Environment)),
        None => github::resolve_token(),
    };
    match &github {
        Some((_, source)) => log::info("start.github", "GitHub is connected").word("with", source.describe()).write(),
        None => log::warn("start.no_github", "GitHub is not connected (no REVIEWER_GITHUB_TOKEN, GITHUB_TOKEN or GH_TOKEN, and no `gh auth login`): pull requests cannot be reviewed or posted").write(),
    }
    let mut config = Config {
        provider: Provider::Api,
        cli: CliSettings::new(args.claude_bin, args.opencode_bin, args.opencode_agent, args.cli_timeout_secs, args.cli_effort),
        llm_url: globals.llm_url().to_string(),
        api_key: String::new(),
        model: String::new(),
        input_price: args.llm_input_price,
        output_price: args.llm_output_price,
        prompts_dir: args.prompts_dir,
        batch_chars: args.batch_chars,
        github_api_url: args.github_api_url,
        github_token: github.as_ref().map(|(t, _)| t.clone()),
        // Each review uses the Settings page's list, read when it starts.
        vuln_sources: vulns::default_sources(),
        osv_url: args.osv_url,
        kev_url: args.kev_url,
        vuln_sources_unreadable: None,
        classifier: ClassifierConfig { check_with: CheckChoice::Auto, url: None, api_key: None, model: DEFAULT_CLASSIFIER_MODEL.to_string(), price: args.classifier_price },
        // The code reviewer module keeps each file's symbols in its table.
        context: ContextSetting { on: args.context, budget_chars: args.context_chars, cache: None },
        check_lines: CheckLines::from_flags_or_env(args.confirm_at, args.reject_at, &env).map_err(|e| anyhow::anyhow!("{e}"))?,
        jobs: JobSettings { globals, env: job_env, saved: BTreeMap::new(), keys, resolved: Vec::new() },
        // The guidelines module's store, put in by the shell when it is on.
        guidelines: None,
        // The learnings module's store, likewise.
        learnings: None,
        // Set per review from its repository, when it starts.
        rules: None,
        // A repository's rules ask for it.
        summary: false,
        // The environment's own; where it says nothing the Settings page's is
        // taken when a review starts, and a repository's is over both.
        ceiling: Ceiling { max_cost: args.max_cost, max_input_tokens: args.max_input_tokens },
    };
    // The jobs as the environment and the defaults set them. Each review
    // resolves them again with the Settings page's stored "Models per job",
    // when it starts. A value the environment gives that cannot be used
    // stops the server here; a key missing for a default is said, and the
    // reviews that need it fail with the sentence until a key is set or
    // another model is saved.
    pipeline::apply_jobs(&mut config, false)?;
    // A summary's model that cannot be used never stops a review, or the server.
    if let Some(problem) = pipeline::summary_problem(&config) {
        log::warn("start.no_summary", "reviews have no summary of the change until this is put right").setting("problem", &problem).write();
    }
    // Nor does the replies'.
    if let Some(problem) = pipeline::reply::problem(&config) {
        log::warn("start.no_replies", "replies to review comments are not answered until this is put right").setting("problem", &problem).write();
    }
    for j in config.jobs.resolved.iter().filter(|j| !matches!(j.job, Job::Summary | Job::Reply)) {
        if let Some(problem) = &j.problem {
            // Any value of the job the environment set: the operator asked for it.
            let env = jobs::Layer::Env;
            let fixed = j.asked.from == env || j.model.from == env || j.base_url.as_ref().is_some_and(|b| b.from == env);
            // `auto` with no key for the decision model checks with the review's model: not a problem.
            let needed = j.job == Job::Review || j.asked.value != "auto";
            if fixed && needed {
                bail!("{problem}");
            }
            if needed {
                log::warn("start.model_problem", "reviews that use this model fail until it is put right, or another model is saved on the Settings page").setting("problem", problem).write();
            }
        }
    }
    log::info("start.model", "the review's model").setting("model", &config.provider.describe(&config.model)).write();
    if let Some(m) = pipeline::combination(&config) {
        log::info("start.models", "models per job (the Settings page's stored choice applies where the environment sets nothing)").setting("models", &m).write();
    }
    pipeline::check_settings(&config)?;
    log::info("start.checks", "how findings are checked").setting("checks", &pipeline::describe_checks(&config)).write();
    log::info("start.context", "context beyond the diff").word("status", if config.context.on { "on" } else { "off" }).count("chars_per_batch", if config.context.on { config.context.budget_chars } else { 0 }).write();
    let settings = Settings {
        database_url: args.database_url,
        repos_dir: args.repos_dir.unwrap_or_else(|| args.data_dir.join("repos")),
        data_dir: args.data_dir,
        bind: args.bind,
        front,
        web_dir: (args.web_dir.as_os_str() != "none").then_some(args.web_dir),
        poll_secs: args.poll_secs.max(15),
        reactions_mins: args.reactions_mins,
        reactions_days: args.reactions_days.clamp(1, 90),
        pull_states_mins: args.pull_states_mins,
        github_source: github.map(|(_, s)| s),
        // From the environment only: an argument is seen by whoever lists the processes.
        webhook_secrets: WebhookSecrets::from_env(&|name| std::env::var_os(name))?,
        // The addresses and secrets from the environment only, likewise.
        channels: Channels::from_env(&|name| std::env::var_os(name)),
        notify_pace: Pace { gather_secs: args.notify_gather_secs, hourly: args.notify_hourly, retry_secs: args.notify_retry_secs },
        modules: Enabled::parse(&args.modules)?,
        modules_dir: args.modules_dir,
        eval_dir: args.eval_dir,
        metrics_repositories: args.metrics_repositories,
    };
    server::serve(settings, config).await
}
