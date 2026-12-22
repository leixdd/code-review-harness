//! The `reviewer` CLI: review a git checkout against a base, a diff file
//! or a GitHub pull request, and write `review.json` and `review.md`; with
//! `--post`, post the review to the pull request.

use anyhow::{bail, Context, Result};
use clap::Parser;
use reviewer::pipeline::{self, evaluate, jobs, CheckChoice, CheckLines, ClassifierConfig, Config, ContextSetting, Globals, Job, JobChoice, JobSettings, KeySources, LinesSource, Progress, Request, Source, Stage};
use reviewer::platform::prompts::DEFAULT_DIR;
use reviewer::platform::usage::Usage;
use reviewer::platform::provider::{
    parse_cli_effort, CliSettings, Provider, StoredProvider, DEFAULT_CLASSIFIER_MODEL, DEFAULT_CLASSIFIER_PRICE, DEFAULT_CLI_TIMEOUT_SECS,
};
use reviewer::shared::ceiling::{self, Ceiling};
use reviewer::shared::github::{self, DEFAULT_API_URL};
use reviewer::shared::vulns;
use reviewer::shared::types::{ReviewRules, Status, Verdict};
use reviewer::tools::read_context::DEFAULT_BUDGET_CHARS;
use reviewer::tools::{calibrate_checks, report, score_review};
use reviewer::tools::split_diff::DEFAULT_BATCH_CHARS;
use std::path::{Path, PathBuf};

#[derive(Parser, Debug)]
#[command(name = "reviewer", version, about = "Review a code change with an AI model: findings, each checked a second time, as JSON and Markdown")]
struct Args {
    /// A git checkout to review (default: the current folder), unless --diff is given.
    repo: Option<PathBuf>,
    /// The branch, tag or commit to compare against.
    #[arg(long, default_value = "main")]
    base: String,
    /// The branch or commit to review; without it, the working tree (uncommitted edits to tracked files included).
    #[arg(long)]
    head: Option<String>,
    /// Review a unified diff from this file instead of a checkout ("-" for standard input).
    #[arg(long, conflicts_with_all = ["repo", "head"])]
    diff: Option<PathBuf>,
    /// Review a GitHub pull request: owner/name#12 or https://github.com/owner/name/pull/12.
    #[arg(long, conflicts_with_all = ["repo", "head", "diff"])]
    pr: Option<String>,
    /// Post the review to the pull request when it finishes (only with --pr): one review that only comments.
    #[arg(long, requires = "pr")]
    post: bool,
    /// A file of review guidelines for this run; it wins over the repository's own (.reviewer/guidelines.md) and the defaults.
    #[arg(long)]
    guidelines: Option<PathBuf>,
    /// Do not check each finding a second time.
    #[arg(long)]
    no_checks: bool,
    /// Add a short summary of the change (one more model call, beside the review): an overview and a line per file. Its model: --summary-provider and the like; else the review's. In an estimate and --show-prompt it is included too.
    #[arg(long, conflicts_with_all = ["eval", "calibrate"])]
    summary: bool,
    /// Where review.json and review.md are written.
    #[arg(long, default_value = "out")]
    out: PathBuf,
    /// Print what the review would cost and which guidelines it would use, and stop. Nothing is paid for.
    #[arg(long)]
    estimate: bool,
    /// Print the first review request exactly as it would be sent, and stop. No model is called and no key is needed.
    #[arg(long)]
    show_prompt: bool,
    /// Run the evaluation set in this folder (devtools/eval/cases) through the reviewer and score what it caught, missed and invented.
    #[arg(long, conflicts_with_all = ["repo", "head", "diff", "pr", "post", "guidelines", "no_checks", "estimate", "show_prompt"])]
    eval: Option<PathBuf>,
    /// Where eval.json and eval.md are written (only with --eval).
    #[arg(long, requires = "eval", default_value = "out/eval")]
    eval_out: PathBuf,
    /// Only these cases, by folder name, comma-separated (only with --eval).
    #[arg(long, requires = "eval", value_delimiter = ',')]
    eval_only: Vec<String>,
    /// Score a stored run (its eval.json) again with the cases' current expect.json, without calling a model (only with --eval).
    #[arg(long, requires = "eval", conflicts_with = "eval_only")]
    eval_rescore: Option<PathBuf>,
    /// Calibrate the decision model's lines on a stored evaluation run (its eval.json): print its points, the recommended lines and what the lines in force do. No model is called.
    #[arg(long, conflicts_with_all = ["repo", "head", "diff", "pr", "post", "guidelines", "no_checks", "estimate", "show_prompt", "eval"])]
    calibrate: Option<PathBuf>,

    #[command(flatten)]
    provider: ModelArgs,
}

/// The provider's settings, shared with the server.
#[derive(clap::Args, Debug, Clone)]
pub struct ModelArgs {
    /// Where the model calls go: api (an OpenAI-compatible API, paid per call), claude-cli (Claude Code headless on this machine's login) or opencode-cli (OpenCode headless on this machine's login).
    #[arg(long, env = "REVIEWER_PROVIDER")]
    provider: Option<Provider>,
    /// The chat model. With api: any model the server at --llm-url offers (default deepseek/deepseek-v4.1-flash). With claude-cli: passed as its --model (default opus). With opencode-cli: passed as its --model only when set.
    #[arg(long, env = "REVIEWER_MODEL")]
    model: Option<String>,
    /// The Claude Code program (for --provider claude-cli).
    #[arg(long, env = "REVIEWER_CLAUDE_BIN", default_value = "claude")]
    claude_bin: String,
    /// The OpenCode program (for --provider opencode-cli).
    #[arg(long, env = "REVIEWER_OPENCODE_BIN", default_value = "opencode")]
    opencode_bin: String,
    /// The OpenCode agent to answer as (for --provider opencode-cli): define one with every tool denied.
    #[arg(long, env = "REVIEWER_OPENCODE_AGENT")]
    opencode_agent: Option<String>,
    /// Seconds one call to a command-line agent may take before it is stopped.
    #[arg(long, env = "REVIEWER_CLI_TIMEOUT_SECS", default_value_t = DEFAULT_CLI_TIMEOUT_SECS)]
    cli_timeout_secs: u64,
    /// Claude Code's effort (its --effort): low, medium, high, xhigh, max, or default for none (default medium). Not passed to OpenCode.
    #[arg(long, env = "REVIEWER_CLI_EFFORT", value_parser = parse_cli_effort)]
    cli_effort: Option<String>,
    /// An OpenAI-compatible API: Novita by default; OpenRouter, Gemini's OpenAI endpoint or a local server work the same way.
    #[arg(long, env = "REVIEWER_LLM_URL")]
    llm_url: Option<String>,
    /// The API key; else REVIEWER_API_KEY, else NOVITA_API_KEY (read through `KeySources`, not by the flag parser). Never put it in a committed file.
    #[arg(long)]
    api_key: Option<String>,
    /// US dollars per million input tokens, when the provider's model list gives no price.
    #[arg(long, env = "REVIEWER_LLM_INPUT_PRICE", default_value_t = 0.30)]
    llm_input_price: f64,
    /// US dollars per million output tokens, when the provider's model list gives no price.
    #[arg(long, env = "REVIEWER_LLM_OUTPUT_PRICE", default_value_t = 1.20)]
    llm_output_price: f64,
    /// A copy of the instructions for the models; else each tool's own folder.
    #[arg(long, env = "REVIEWER_PROMPTS_DIR", default_value = DEFAULT_DIR)]
    prompts_dir: PathBuf,
    /// The size of one review request's diff, in characters.
    #[arg(long, env = "REVIEWER_BATCH_CHARS", default_value_t = DEFAULT_BATCH_CHARS)]
    batch_chars: usize,
    /// GitHub's API (GitHub Enterprise's, or a stand-in).
    #[arg(long, env = "REVIEWER_GITHUB_API_URL", default_value = DEFAULT_API_URL)]
    github_api_url: String,
    /// A GitHub token; else GITHUB_TOKEN, GH_TOKEN, then the GitHub CLI's login (gh auth token).
    #[arg(long, env = "REVIEWER_GITHUB_TOKEN", hide_env_values = true)]
    github_token: Option<String>,
    /// Where the packages a change adds are looked up for known vulnerabilities: a comma list of osv (OSV.dev) and kev (CISA's list of vulnerabilities exploited in the wild), or none to turn the check off; else REVIEWER_VULN_SOURCES; else osv,kev.
    #[arg(long)]
    vuln_sources: Option<String>,
    /// OSV.dev's API (a mirror, or a stand-in); else REVIEWER_OSV_URL; else OSV.dev's own.
    #[arg(long)]
    osv_url: Option<String>,
    /// CISA's catalogue of known exploited vulnerabilities, as JSON (a mirror, or a stand-in); else REVIEWER_KEV_URL; else CISA's own.
    #[arg(long)]
    kev_url: Option<String>,
    /// Which model takes the second look at each finding: decision (Novita's decision model: a yes/no and a probability, far cheaper), chat (the chat model) or auto (decision whenever there is a key for it, whatever the provider; else chat).
    #[arg(long, env = "REVIEWER_CHECK_WITH")]
    check_with: Option<CheckChoice>,
    /// The decision endpoint (default Novita's).
    #[arg(long, env = "REVIEWER_CLASSIFIER_URL")]
    classifier_url: Option<String>,
    /// The decision model's key; else REVIEWER_CLASSIFIER_KEY; else NOVITA_API_KEY when the decision endpoint is on api.novita.ai; else the API key when the provider is api and the endpoint is on --llm-url's host.
    #[arg(long)]
    classifier_key: Option<String>,
    /// The decision model.
    #[arg(long, env = "REVIEWER_CLASSIFIER_MODEL")]
    classifier_model: Option<String>,
    /// US dollars per million input tokens of the decision model (its output is not billed).
    #[arg(long, env = "REVIEWER_CLASSIFIER_PRICE", default_value_t = DEFAULT_CLASSIFIER_PRICE)]
    classifier_price: f64,
    /// Give the reviewer unchanged code from the repository beside the diff (the rest of the definitions the change is in, the definitions of names it uses, the files that import a dependency it adds): on or off. A pasted diff has no repository, so no context.
    #[arg(long, env = "REVIEWER_CONTEXT", default_value = "on", value_parser = pipeline::parse_on_off, action = clap::ArgAction::Set)]
    context: bool,
    /// Do not ask for exact fixes the author can apply with one click; fixes are in words only (as a repository's "Offer one-click fixes" switched off).
    #[arg(long)]
    no_one_click_fixes: bool,
    /// The most characters of that context per batch.
    #[arg(long, env = "REVIEWER_CONTEXT_CHARS", default_value_t = DEFAULT_BUDGET_CHARS)]
    context_chars: usize,
    /// The decision check's confirm line, in place of the instruction file's: a percentage (95%) or a fraction (0.95); else REVIEWER_CONFIRM_AT. Give --reject-at with it.
    #[arg(long)]
    confirm_at: Option<String>,
    /// The decision check's reject line, below the confirm line: 30% or 0.3; else REVIEWER_REJECT_AT. Give --confirm-at with it.
    #[arg(long)]
    reject_at: Option<String>,

    /// The most one review may cost in US dollars, where the review's model has a price per call: 0.50, or off (the default). The riskiest files are reviewed first, and what does not fit is listed as not reviewed (exit code 2). The evaluation set never has a ceiling.
    #[arg(long, env = "REVIEWER_MAX_COST", value_parser = |s: &str| ceiling::parse_cost(s, "--max-cost"))]
    max_cost: Option<f64>,
    /// The same in input tokens, for a review on a login (claude-cli, opencode-cli), which has no price per call: 500000, or off (the default).
    #[arg(long, env = "REVIEWER_MAX_INPUT_TOKENS", value_parser = |s: &str| ceiling::parse_tokens(s, "--max-input-tokens"))]
    max_input_tokens: Option<u64>,

    #[command(flatten)]
    jobs: JobArgs,
}

/// Each model job's own provider, model, effort and base URL (decision
/// 0032). Each flag, else its variable (`REVIEWER_REVIEW_MODEL`), wins over
/// the old global one (`--model`, `REVIEWER_MODEL`); unset, the global one
/// applies where it applied before. A job's key comes only from the
/// environment (`REVIEWER_REVIEW_API_KEY`, `REVIEWER_CHECK_API_KEY`,
/// `REVIEWER_SUMMARY_API_KEY`) and is
/// only sent to the base URL the environment gives the job.
#[derive(clap::Args, Debug, Clone, Default)]
pub struct JobArgs {
    /// The review job's provider: api, claude-cli or opencode-cli; else REVIEWER_REVIEW_PROVIDER; else --provider.
    #[arg(long)]
    review_provider: Option<String>,
    /// The review job's model; else REVIEWER_REVIEW_MODEL; else --model where it applies; else the provider's default.
    #[arg(long)]
    review_model: Option<String>,
    /// The review job's effort: on api minimal, low, medium, high or default; on claude-cli low, medium, high, xhigh, max or default; else REVIEWER_REVIEW_EFFORT.
    #[arg(long)]
    review_effort: Option<String>,
    /// The review job's base URL (api only; https, or http to 127.0.0.1/localhost); else REVIEWER_REVIEW_BASE_URL; else --llm-url.
    #[arg(long)]
    review_base_url: Option<String>,
    /// The check job's provider: auto, decision, chat (the review's model), api, claude-cli or opencode-cli; else REVIEWER_CHECK_PROVIDER; else --check-with.
    #[arg(long)]
    check_provider: Option<String>,
    /// The check job's model; else REVIEWER_CHECK_MODEL.
    #[arg(long)]
    check_model: Option<String>,
    /// The check job's effort (as --review-effort; none for decision or opencode-cli); else REVIEWER_CHECK_EFFORT.
    #[arg(long)]
    check_effort: Option<String>,
    /// The check job's base URL (api or decision); else REVIEWER_CHECK_BASE_URL.
    #[arg(long)]
    check_base_url: Option<String>,
    /// The summary job's provider (only with --summary): chat (the review's model), api, claude-cli or opencode-cli; else REVIEWER_SUMMARY_PROVIDER; else chat.
    #[arg(long)]
    summary_provider: Option<String>,
    /// The summary job's model; else REVIEWER_SUMMARY_MODEL.
    #[arg(long)]
    summary_model: Option<String>,
    /// The summary job's effort (as --review-effort; none for opencode-cli); else REVIEWER_SUMMARY_EFFORT.
    #[arg(long)]
    summary_effort: Option<String>,
    /// The summary job's base URL (api only); else REVIEWER_SUMMARY_BASE_URL.
    #[arg(long)]
    summary_base_url: Option<String>,
}

impl JobArgs {
    /// The jobs' own layer: each flag, else its variable read through `env`.
    pub fn read(self, env: &dyn Fn(&str) -> Option<String>) -> std::collections::BTreeMap<Job, JobChoice> {
        let mut m = std::collections::BTreeMap::new();
        m.insert(Job::Review, jobs::job_from_env(Job::Review, JobChoice::new(self.review_provider, self.review_model, self.review_effort, self.review_base_url), env));
        m.insert(Job::Check, jobs::job_from_env(Job::Check, JobChoice::new(self.check_provider, self.check_model, self.check_effort, self.check_base_url), env));
        m.insert(Job::Summary, jobs::job_from_env(Job::Summary, JobChoice::new(self.summary_provider, self.summary_model, self.summary_effort, self.summary_base_url), env));
        m
    }
}

impl ModelArgs {
    /// `need_key`: whether an API key is required (only the API needs one).
    /// `need_github`: whether a GitHub token is looked for (only a pull
    /// request needs one, so `gh` is not asked otherwise).
    fn config(self, need_key: bool, need_github: bool) -> Result<Config> {
        self.config_in(need_key, need_github, &|name| std::env::var(name).ok())
    }

    /// `config`, with the keys' environment read through `env`.
    fn config_in(self, need_key: bool, need_github: bool, env: &dyn Fn(&str) -> Option<String>) -> Result<Config> {
        let keys = KeySources::read(self.api_key, self.classifier_key, env);
        let given = |v: Option<String>| v.filter(|u| !u.trim().is_empty());
        let globals = Globals {
            provider: self.provider,
            model: given(self.model),
            llm_url: given(self.llm_url),
            cli_effort: self.cli_effort.clone(),
            api_effort: given(env("REVIEWER_REASONING_EFFORT")),
            check_with: self.check_with,
            classifier_url: given(self.classifier_url),
            classifier_model: given(self.classifier_model),
        };
        // The vulnerability lookups: the flag, else the environment given.
        let from = |flag: Option<String>, name: &str, default: &str| flag.or_else(|| env(name)).filter(|v| !v.trim().is_empty()).unwrap_or_else(|| default.to_string());
        let vuln_sources = from(self.vuln_sources, "REVIEWER_VULN_SOURCES", "osv,kev");
        let osv_url = from(self.osv_url, "REVIEWER_OSV_URL", vulns::DEFAULT_OSV_URL);
        let kev_url = from(self.kev_url, "REVIEWER_KEV_URL", vulns::DEFAULT_KEV_URL);
        let check_lines = check_lines(self.confirm_at, self.reject_at, env)?;
        let classifier = ClassifierConfig {
            check_with: CheckChoice::Auto,
            url: None,
            api_key: None,
            model: DEFAULT_CLASSIFIER_MODEL.to_string(),
            price: self.classifier_price,
        };
        let mut config = Config {
            provider: Provider::Api,
            cli: CliSettings::new(self.claude_bin, self.opencode_bin, self.opencode_agent, self.cli_timeout_secs, self.cli_effort),
            llm_url: globals.llm_url().to_string(),
            api_key: String::new(),
            model: String::new(),
            input_price: self.llm_input_price,
            output_price: self.llm_output_price,
            prompts_dir: self.prompts_dir,
            batch_chars: self.batch_chars,
            github_api_url: self.github_api_url,
            github_token: match self.github_token.filter(|t| !t.trim().is_empty()) {
                Some(t) => Some(t),
                None if need_github => github::resolve_token().map(|(t, _)| t),
                None => None,
            },
            classifier,
            vuln_sources: vulns::parse_sources(&vuln_sources).map_err(|e| anyhow::anyhow!("--vuln-sources: {e}"))?,
            osv_url,
            kev_url,
            vuln_sources_unreadable: None,
            context: ContextSetting { on: self.context, budget_chars: self.context_chars, cache: None },
            check_lines,
            jobs: JobSettings { globals, env: self.jobs.read(env), saved: Default::default(), keys, resolved: Vec::new() },
            // The CLI has no database: the guidelines are the files.
            guidelines: None,
            // Nor what a repository's team dismissed (decision 0035).
            learnings: None,
            rules: self.no_one_click_fixes.then(|| ReviewRules { one_click_fixes: false, ..ReviewRules::default() }),
            // `--summary`: put in by `main`.
            summary: false,
            ceiling: Ceiling { max_cost: self.max_cost, max_input_tokens: self.max_input_tokens },
        };
        // Each job resolved: its provider, model, effort, base URL and key.
        pipeline::apply_jobs(&mut config, need_key)?;
        if need_key {
            pipeline::check_settings(&config)?;
        }
        Ok(config)
    }
}

/// The decision check's lines: both from the flags, or both from the
/// environment, never one from each (`CheckLines::from_flags_or_env`).
fn check_lines(confirm: Option<String>, reject: Option<String>, env: &dyn Fn(&str) -> Option<String>) -> Result<Option<CheckLines>> {
    CheckLines::from_flags_or_env(confirm, reject, env).map_err(|e| anyhow::anyhow!("{e}"))
}

fn read(path: &PathBuf, what: &str) -> Result<String> {
    if path.as_os_str() == "-" {
        return std::io::read_to_string(std::io::stdin()).context("reading standard input");
    }
    std::fs::read_to_string(path).with_context(|| format!("reading the {what} {}", path.display()))
}

/// What a run used, in one line: the cost on the API; on a login, the
/// tokens and the tool's own figure, which is not a charge; for a provider
/// name this build does not know, no cost at all.
fn spent(usage: &Usage) -> String {
    let u = usage.total();
    let given_up = usage.given_up_note().map(|n| format!(" {n}")).unwrap_or_default();
    let d = usage.classifier_total();
    let tokens = format!("{} call(s), {} input and {} output tokens", u.calls, u.prompt_tokens, u.completion_tokens);
    // The decision model's calls, with their cost: said once, whatever the route.
    let decisions = match d.calls + d.failed_calls {
        0 => String::new(),
        n => format!(
            "; the second look used the decision model: {n} call(s), {} input tokens{}",
            d.prompt_tokens,
            usage.classifier_cost_usd.map(|c| format!(", ${c:.5}")).unwrap_or_default()
        ),
    };
    // A check or a summary on a chat model of its own, billed per call.
    let apart = pipeline::billed_apart(usage, 5);
    let other: String = apart.iter().map(|a| format!("; {a}, billed")).collect();
    let said = match Provider::from_stored(&usage.provider) {
        StoredProvider::Known(p) => match p.tool() {
            Some(tool) => {
                let reported = usage.reported_cost_usd.map(|c| format!("; ${c:.4} reported by the tool, not a charge")).unwrap_or_default();
                let billed = if usage.classifier_cost_usd.is_some() { ", billed" } else { "" };
                format!("Ran on the {tool} login: no per-call price ({tokens}{reported}){decisions}{billed}{other}.")
            }
            // `cost_usd` already holds the cost of a job's own chat model:
            // said as part of it, not added again.
            None => {
                let part = apart.iter().map(|a| format!("; of it, {a}")).collect::<String>();
                format!("Actual cost: ${:.4} ({tokens}{decisions}{part}).", usage.cost_usd.unwrap_or(0.0))
            }
        },
        StoredProvider::Unknown(name) => format!("Provider not recognised ({name:?}): cost not shown ({tokens}{decisions})."),
    };
    said + &given_up
}

/// Runs the evaluation set, writes eval.json and eval.md, and prints the
/// summary. The numbers are the result: it exits 0 when the set ran, 2
/// when a case's review was incomplete or failed.
fn run_evaluation(dir: &Path, out: &Path, only: &[String], rescore: Option<&Path>, provider: ModelArgs) -> Result<()> {
    let config = provider.config(rescore.is_none(), false)?;
    let report = match rescore {
        Some(stored) => {
            let stored: score_review::EvalReport = serde_json::from_str(&read(&stored.to_path_buf(), "stored run")?).context("the stored run is not an eval.json")?;
            eprintln!("Scoring the stored run of {} again with the cases in {}; no model is called.", stored.ran_at, dir.display());
            evaluate::rescore(&stored, dir)?
        }
        None => run_set(dir, only, &config)?,
    };
    std::fs::create_dir_all(out).with_context(|| format!("creating {}", out.display()))?;
    let md = score_review::markdown(&report);
    std::fs::write(out.join("eval.json"), serde_json::to_string_pretty(&report)?)?;
    std::fs::write(out.join("eval.md"), &md)?;
    for line in score_review::summary(&report).lines() {
        println!("{line}");
    }
    eprintln!("Wrote {} and {}", out.join("eval.md").display(), out.join("eval.json").display());
    // The decision model took the second look: what its chances say about the lines.
    if !report.points.is_empty() {
        println!();
        // An extra report: if it cannot be made, say so and keep the run's
        // own exit status.
        match calibration_block(&report.points, &config) {
            Ok(block) => print!("{block}"),
            Err(e) => eprintln!("Calibration not shown: {e:#}"),
        }
    }
    if report.totals.incomplete + report.totals.failed > 0 {
        std::process::exit(2);
    }
    Ok(())
}

/// The calibration of a run's points, with what the lines in force do.
fn calibration_block(points: &[calibrate_checks::Point], config: &Config) -> Result<String> {
    let (confirm, reject, source) = pipeline::lines_in_force(config)?;
    let cal = calibrate_checks::calibrate(points);
    let from = match source {
        LinesSource::Flag => "from the flags",
        LinesSource::Env => "from the environment",
        LinesSource::Profile => "from the profile",
        LinesSource::File => "from the instruction file",
        LinesSource::Unknown => "from an unknown source",
    };
    Ok(calibrate_checks::summary(points, &cal, Some((confirm, reject, from))))
}

/// `--calibrate <eval.json>`: the stored run's points calibrated, no model.
fn run_calibration(stored: &Path, provider: ModelArgs) -> Result<()> {
    let config = provider.config(false, false)?;
    print!("{}", calibration_of(stored, &config)?);
    Ok(())
}

/// What `--calibrate` prints for the stored run at `stored`.
fn calibration_of(stored: &Path, config: &Config) -> Result<String> {
    let report: score_review::EvalReport = serde_json::from_str(&read(&stored.to_path_buf(), "stored run")?).context("the stored run is not an eval.json")?;
    if report.points.is_empty() {
        bail!(
            "the stored run {} has no calibration points: it was checked by the chat model, or stored before points were recorded. Score it again to make them (no model is called): reviewer --eval devtools/eval/cases --eval-rescore {} --eval-out <folder>",
            stored.display(),
            stored.display()
        );
    }
    eprintln!("Calibrating on the stored run of {}{}; no model is called.", report.ran_at, report.decision_model.as_deref().map(|m| format!(" (decision model {m})")).unwrap_or_default());
    calibration_block(&report.points, config)
}

fn run_set(dir: &Path, only: &[String], config: &Config) -> Result<score_review::EvalReport> {
    eprintln!("Evaluating the cases in {} on {}...", dir.display(), config.provider.name());
    if let Some(m) = pipeline::combination(config) {
        eprintln!("Models per job: {m}.");
    }
    eprintln!("Context beyond the diff: {} (cases with a repo/ folder).", if config.context.on { "on" } else { "off" });
    eprintln!("One-click fixes: {}.", if config.rules.as_ref().is_none_or(|r| r.one_click_fixes) { "asked for" } else { "not asked for" });
    eprintln!("{}.", pipeline::describe_checks(config));
    evaluate::evaluate(dir, only, config, &|c| {
        let s = &c.score;
        let total = s.found.len() + s.missed.len();
        eprintln!(
            "  {:<34} {:<10} {:<11} found {}/{}, {} false alarm(s), {:.0} s",
            c.name,
            c.kind.name(),
            s.status.name(),
            s.found.len(),
            total,
            s.false_alarms.len(),
            c.secs
        );
    })
}

fn main() -> Result<()> {
    let args = Args::parse();
    if let Some(stored) = &args.calibrate {
        return run_calibration(stored, args.provider);
    }
    if let Some(dir) = &args.eval {
        return run_evaluation(dir, &args.eval_out, &args.eval_only, args.eval_rescore.as_deref(), args.provider);
    }
    let source = match (&args.diff, &args.pr) {
        (Some(file), _) => Source::Diff { text: read(file, "diff")?, folder: None },
        (None, Some(pr)) => {
            let (repo, number) = github::parse_pull(pr)?;
            Source::Pull { repo, number, since: None }
        }
        (None, None) => Source::Repo { path: args.repo.clone().unwrap_or_else(|| PathBuf::from(".")), base: args.base.clone(), head: args.head.clone() },
    };
    let is_pull = args.pr.is_some();
    let guidelines = args.guidelines.as_ref().map(|f| read(f, "guidelines")).transpose()?;
    let request = Request { source, guidelines, checks: !args.no_checks };

    if args.show_prompt {
        print!("{}", pipeline::show_prompt(&request, &Config { summary: args.summary, ..args.provider.config(false, is_pull)? })?);
        return Ok(());
    }
    let config = Config { summary: args.summary, ..args.provider.config(!args.estimate, is_pull)? };
    // Asked for by name on this very run: refused at once, not at the end.
    if let Some(problem) = pipeline::summary_problem(&config).filter(|_| args.summary && !args.estimate) {
        bail!("--summary: {problem}");
    }
    // Asked for the decision model by name with no key: refused at once,
    // for an estimate too.
    pipeline::check_settings(&config)?;
    if args.post && config.github_token.is_none() {
        bail!("--post needs a GitHub token: log in with `gh auth login`, or set REVIEWER_GITHUB_TOKEN");
    }
    // A ceiling given that could not hold this review back is refused, not
    // passed over.
    if let Some(problem) = pipeline::ceiling_problem(&config) {
        bail!("{problem}");
    }
    let (estimate, guidelines, context) = pipeline::estimate_with_context(&request, &config)?;
    if let Some(notice) = &guidelines.notice {
        eprintln!("Guidelines: {notice}");
    }
    match &context {
        Some(c) if c.error.is_none() => eprintln!("{} {} definitions indexed in {:.2} s.", c.line(), c.symbols, c.seconds),
        Some(c) => eprintln!("{}", c.line()),
        None if !config.context.on => eprintln!("Context: off."),
        None => {}
    }
    if let Some(m) = pipeline::combination(&config) {
        eprintln!("Models per job: {m}.");
    }
    eprintln!("{}.", pipeline::describe_checks(&config));
    match config.provider.tool() {
        Some(tool) => eprintln!(
            "Estimate: runs on the {tool} login: no per-call price ({} request(s), about {} input tokens; checks about {} tokens).{}",
            estimate.batches,
            estimate.review_input_tokens,
            estimate.check_tokens,
            // The decision model's checks are billed even on a login.
            estimate.checks_billed_usd.map(|b| format!(" The second look uses the decision model, billed per call: about ${b:.5}.")).unwrap_or_default()
        ),
        None => eprintln!(
            "Estimate: ${:.4} ({} request(s), about {} input tokens; checks ${:.4}); up to ${:.4} if every request has to be asked again.",
            estimate.total_usd, estimate.batches, estimate.review_input_tokens, estimate.checks_usd, estimate.up_to_usd
        ),
    }
    if let Some(line) = pipeline::summary_estimate(&estimate, args.summary) {
        eprintln!("{line}");
    }
    if let Some(c) = &estimate.ceiling {
        eprintln!("{}", c.line);
        for f in &c.left_out {
            eprintln!("  would not be reviewed: {} ({})", f.file, f.why);
        }
    }
    if args.estimate {
        eprintln!("Nothing was paid for.");
        return Ok(());
    }

    let result = pipeline::run(
        &request,
        &config,
        &mut |stage| {
            if matches!(stage, Stage::Dependencies | Stage::Reviewing | Stage::Checking | Stage::Summary) {
                eprintln!("{}...", stage.name());
            }
        },
        &|p| match p {
            Progress::Batch { done, total } => eprintln!("  reviewed {done} of {total}"),
            Progress::Check { done, total } if done == total => eprintln!("  checked {total} finding(s)"),
            _ => {}
        },
    );
    let done = match result {
        Ok(done) => done,
        Err(failure) => {
            eprintln!("{}", spent(&failure.usage));
            bail!("the review failed: {}", failure.error);
        }
    };

    std::fs::create_dir_all(&args.out).with_context(|| format!("creating {}", args.out.display()))?;
    std::fs::write(args.out.join("review.json"), serde_json::to_string_pretty(&done)?)?;
    std::fs::write(args.out.join("review.md"), pipeline::report_markdown(&done.review, Some(&done.usage)))?;

    println!("{}", report::headline(&done.review));
    if let Some(s) = &done.review.change_summary {
        match s.no_summary() {
            Some(none) => println!("{none}{}", s.detail.as_ref().map(|d| format!(" ({d})")).unwrap_or_default()),
            None => println!("{}: {}", s.title(), s.overview),
        }
    }
    if let Some(c) = &done.review.context {
        println!("{}", c.line());
    }
    if let Some(line) = reviewer::shared::exact_fix::line(&done.review.exact_fixes) {
        println!("{line}");
    }
    for f in &done.review.findings {
        let check = f.check.as_ref().map(|c| format!(" [{}]", c.verdict.name().replace('_', " "))).unwrap_or_default();
        let doubt = if f.check.as_ref().is_some_and(|c| c.verdict == Verdict::Rejected) { " (likely a false positive)" } else { "" };
        println!("  {:<8} {}:{}  {}{check}{doubt}", f.severity.name(), f.file, f.line, f.title);
    }
    for s in done.review.skipped.iter().filter(|s| !s.by_design) {
        println!("  NOT REVIEWED {}: {}", s.file, s.reason);
    }
    if let Some(cut) = &done.review.cut {
        for f in &cut.left_out {
            println!("  NOT REVIEWED {}: the ceiling was reached ({})", f.file, f.why);
        }
        if cut.left_out.is_empty() {
            println!("{}", cut.line());
        }
        println!("{}", cut.detail());
    }
    if let Some(line) = pipeline::second_look(&done.usage) {
        eprintln!("{line}.");
    }
    eprintln!("{} {:.1} s. Instructions {}.", spent(&done.usage), done.usage.run_secs, done.prompts.fingerprint);
    eprintln!("Wrote {} and {}", args.out.join("review.md").display(), args.out.join("review.json").display());
    if args.post {
        let pull = done.pull.as_ref().context("the review has no pull request to post to")?;
        let posted = pipeline::post(&pipeline::draft(&done.review), pull, &config).context("posting the review to the pull request")?;
        eprintln!("Posted to the pull request: {}", posted.html_url);
        if let Some(note) = posted.note() {
            eprintln!("{note}");
        }
        if posted.one_click > 0 {
            eprintln!("Fixes the author can apply with one click: {}", posted.one_click);
        }
    }
    // A review that is not complete must not look like a pass to a script.
    if done.review.status != Status::Complete {
        std::process::exit(2);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pull_request_is_reviewed_with_pr_and_posted_only_with_post() {
        let args = Args::try_parse_from(["reviewer", "--pr", "ann/shop#12", "--post"]).unwrap();
        assert_eq!((args.pr.as_deref(), args.post), (Some("ann/shop#12"), true));
        assert!(Args::try_parse_from(["reviewer", "--post"]).is_err(), "--post needs --pr");
        assert!(Args::try_parse_from(["reviewer", "--pr", "ann/shop#12", "--diff", "x.diff"]).is_err());
        assert!(Args::try_parse_from(["reviewer", "checkout", "--pr", "ann/shop#12"]).is_err());
        assert!(!Args::try_parse_from(["reviewer", "--pr", "ann/shop#12"]).unwrap().post);
    }

    #[test]
    fn the_evaluation_set_is_its_own_source() {
        let args = Args::try_parse_from(["reviewer", "--eval", "devtools/eval/cases", "--eval-only", "a,b", "--eval-out", "x"]).unwrap();
        assert_eq!((args.eval.unwrap(), args.eval_only, args.eval_out), (PathBuf::from("devtools/eval/cases"), vec!["a".to_string(), "b".to_string()], PathBuf::from("x")));
        assert_eq!(Args::try_parse_from(["reviewer", "--eval", "c"]).unwrap().eval_out, PathBuf::from("out/eval"));
        for clash in [&["--diff", "x.diff"][..], &["--pr", "a/b#1"], &["checkout"], &["--no-checks"], &["--estimate"]] {
            let argv: Vec<&str> = ["reviewer", "--eval", "c"].iter().chain(clash).copied().collect();
            assert!(Args::try_parse_from(argv).is_err(), "{clash:?}");
        }
        assert!(Args::try_parse_from(["reviewer", "--eval-only", "a"]).is_err(), "--eval-only needs --eval");
        assert!(Args::try_parse_from(["reviewer", "--eval", "c", "--eval-rescore", "out/eval/eval.json"]).unwrap().eval_rescore.is_some());
        assert!(Args::try_parse_from(["reviewer", "--eval-rescore", "x.json"]).is_err());
    }

    #[test]
    fn a_command_line_agent_needs_no_key_and_claude_code_defaults_to_opus() {
        let args = Args::try_parse_from(["reviewer", "--provider", "claude-cli", "--estimate", "--model", "", "--check-with", "auto"]).unwrap();
        let config = args.provider.config_in(true, false, &|_| None).unwrap();
        assert_eq!((config.provider, config.model.as_str(), config.cli.claude_bin.as_str()), (Provider::ClaudeCli, "opus", "claude"));
        let args = Args::try_parse_from(["reviewer", "--provider", "opencode-cli", "--model", "anthropic/claude-x", "--opencode-agent", "review", "--cli-timeout-secs", "30", "--check-with", "auto"]).unwrap();
        let config = args.provider.config_in(true, false, &|_| None).unwrap();
        assert_eq!((config.model.as_str(), config.cli.opencode_agent.as_deref(), config.cli.timeout.as_secs()), ("anthropic/claude-x", Some("review"), 30));
        assert!(Args::try_parse_from(["reviewer", "--provider", "gpt-cli"]).is_err());
        let usage = Usage { provider: "claude-cli".into(), reported_cost_usd: Some(0.5), ..Usage::new("") };
        assert!(spent(&usage).starts_with("Ran on the Claude Code login: no per-call price") && spent(&usage).contains("reported by the tool, not a charge"));
        assert!(spent(&Usage::new("m")).starts_with("Actual cost: $0.0000"));
        // An unknown or empty stored name is never shown as an API charge.
        for name in ["", "gemini-cli"] {
            let usage = Usage { provider: name.into(), cost_usd: Some(0.25), ..Usage::new("m") };
            let line = spent(&usage);
            assert!(line.starts_with("Provider not recognised") && line.contains("cost not shown") && !line.contains('$'), "{line}");
        }
        // Usage stored before providers (no name) is still the API.
        let old: Usage = serde_json::from_str(r#"{"version":1,"chat_model":"m","by_tool":{},"stages":{},"run_secs":1.0,"prices":null,"cost_usd":0.25}"#).unwrap();
        assert_eq!(spent(&old), "Actual cost: $0.2500 (0 call(s), 0 input and 0 output tokens).");
    }

    /// The flags given and nothing from the shell for the keys: every
    /// setting the test depends on is named on the command line or in
    /// `env`, so it passes the same in any shell.
    fn config_with(args: &[&str], env: &[(&str, &str)]) -> Result<Config> {
        let mut all = vec!["reviewer", "--estimate"];
        for (flag, value) in [("--provider", "api"), ("--llm-url", "https://api.novita.ai/openai/v1"), ("--check-with", "auto"), ("--model", "")] {
            if !args.contains(&flag) {
                all.extend([flag, value]);
            }
        }
        all.extend_from_slice(args);
        let env: Vec<(String, String)> = env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let lookup = move |name: &str| env.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone());
        Args::try_parse_from(all).unwrap().provider.config_in(true, false, &lookup)
    }

    #[test]
    fn the_check_is_chosen_with_check_with_and_auto_follows_the_key() {
        use reviewer::pipeline::Checker;
        let checker = |args: &[&str], env: &[(&str, &str)]| pipeline::checker(&config_with(args, env).unwrap());
        // On Novita's API its key serves the decision model too.
        let c = config_with(&["--api-key", "k"], &[]).unwrap();
        assert_eq!((pipeline::checker(&c), c.classifier.url(), c.classifier.model.as_str(), c.classifier.price), (Checker::Decision, "https://api.novita.ai/v3/autotrust/v1/decide", "autotrust/jev-27b-vl", 0.03));
        assert_eq!(c.classifier.api_key.as_deref(), Some("k"));
        assert_eq!(config_with(&[], &[("REVIEWER_API_KEY", "env-k")]).unwrap().classifier.api_key.as_deref(), Some("env-k"));
        // Another API server's key never goes to Novita; NOVITA_API_KEY does.
        let openrouter = ["--api-key", "k", "--llm-url", "https://openrouter.ai/api/v1"];
        assert_eq!(checker(&openrouter, &[]), Checker::Chat);
        assert_eq!(config_with(&openrouter, &[("NOVITA_API_KEY", "n")]).unwrap().classifier.api_key.as_deref(), Some("n"));
        assert_eq!(config_with(&[&openrouter[..], &["--classifier-key", "c"]].concat(), &[]).unwrap().classifier.api_key.as_deref(), Some("c"));
        assert_eq!(config_with(&openrouter, &[("REVIEWER_CLASSIFIER_KEY", "c-env")]).unwrap().classifier.api_key.as_deref(), Some("c-env"));
        // Claude Code: REVIEWER_API_KEY has no stated owner there; NOVITA_API_KEY is used.
        assert_eq!(checker(&["--provider", "claude-cli"], &[("REVIEWER_API_KEY", "k")]), Checker::Chat);
        let c = config_with(&["--provider", "claude-cli", "--cli-effort", "medium"], &[("NOVITA_API_KEY", "n")]).unwrap();
        assert_eq!((pipeline::checker(&c), c.model.as_str(), c.cli.effort.as_deref()), (Checker::Decision, "opus", Some("medium")));
        assert_eq!(checker(&["--provider", "opencode-cli", "--classifier-key", "c"], &[]), Checker::Decision);
        assert_eq!(checker(&["--api-key", "k", "--check-with", "chat"], &[]), Checker::Chat);
        // An explicit decision with no usable key is refused, also on a login.
        let e = config_with(&["--provider", "claude-cli", "--check-with", "decision"], &[("REVIEWER_API_KEY", "k")]).unwrap_err();
        assert!(e.to_string().contains("needs a key for the decision model"), "{e}");
        assert!(Args::try_parse_from(["reviewer", "--check-with", "maybe"]).is_err());
        assert!(Args::try_parse_from(["reviewer", "--cli-effort", "extreme"]).is_err());
        assert_eq!(config_with(&["--provider", "claude-cli", "--cli-effort", "high", "--model", "sonnet"], &[]).unwrap().model, "sonnet");
    }

    #[test]
    fn each_job_takes_its_own_flags_over_its_variables_over_the_old_names() {
        // The defaults, pinned: Novita's flash model for the review, auto for the check.
        let c = config_with(&["--api-key", "k"], &[]).unwrap();
        assert_eq!(pipeline::combination(&c).unwrap(), "review: api deepseek/deepseek-v4.1-flash (effort low) at api.novita.ai · check: decision autotrust/jev-27b-vl at api.novita.ai");
        // The job's variable over the old name, its flag over its variable.
        let env = [("REVIEWER_REVIEW_MODEL", "env-model"), ("REVIEWER_CHECK_PROVIDER", "chat")];
        let c = config_with(&["--api-key", "k", "--model", "old"], &env).unwrap();
        assert_eq!((c.model.as_str(), pipeline::checker(&c)), ("env-model", pipeline::Checker::Chat));
        let c = config_with(&["--api-key", "k", "--model", "old", "--review-model", "flag-model", "--review-effort", "high"], &env).unwrap();
        assert_eq!((c.model.as_str(), c.jobs.get(Job::Review).unwrap().effort.value.as_deref()), ("flag-model", Some("high")));
        // Under Claude Code: opus at medium; the review's own effort goes to Claude Code.
        let c = config_with(&["--review-provider", "claude-cli", "--review-effort", "xhigh"], &[]).unwrap();
        assert_eq!((c.provider, c.model.as_str(), c.cli.effort.as_deref()), (Provider::ClaudeCli, "opus", Some("xhigh")));
        // The check on another API with its own key; the review's key is not sent there.
        let args = ["--api-key", "ka", "--llm-url", "http://127.0.0.1:9001/v1", "--check-provider", "api", "--check-base-url", "http://127.0.0.1:9002/v1"];
        let e = config_with(&args, &[]).unwrap_err().to_string();
        assert!(e.contains("Set REVIEWER_CHECK_BASE_URL=http://127.0.0.1:9002/v1 and REVIEWER_CHECK_API_KEY"), "{e}");
        let c = config_with(&args, &[("REVIEWER_CHECK_API_KEY", "kb")]).unwrap();
        assert_eq!((c.api_key.as_str(), pipeline::own_check_chat(&c).unwrap().key.as_deref()), ("ka", Some("kb")));
        // Refusals, each a sentence; the estimate needs no key.
        assert!(config_with(&["--review-provider", "decision"], &[]).unwrap_err().to_string().contains("cannot write findings"));
        assert!(config_with(&["--api-key", "k", "--check-provider", "opencode-cli", "--check-effort", "high"], &[]).unwrap_err().to_string().contains("takes no effort"));
        assert!(config_with(&["--llm-url", "https://openrouter.ai/api/v1"], &[]).unwrap_err().to_string().starts_with("no API key for openrouter.ai:443 (the review job): set REVIEWER_API_KEY"));
        let estimate = Args::try_parse_from(["reviewer", "--estimate", "--provider", "api"]).unwrap().provider.config_in(false, false, &|_| None).unwrap();
        assert_eq!(estimate.api_key, "");
    }

    #[test]
    fn the_decision_models_cost_is_said_once() {
        let mut api = Usage::new("m");
        api.classifier_tool("check-finding").add_reply(Some(650), Some(1));
        api.price(reviewer::platform::usage::Prices { input_per_m: 0.3, output_per_m: 1.2, from: "settings".into() });
        api.price_classifier(0.03);
        assert_eq!(spent(&api), "Actual cost: $0.0000 (0 call(s), 0 input and 0 output tokens; the second look used the decision model: 1 call(s), 650 input tokens, $0.00002).");
        let mut login = Usage { provider: "claude-cli".into(), ..Usage::new("opus") };
        login.classifier_tool("check-finding").add_reply(Some(4000), None);
        login.on_login();
        login.price_classifier(0.03);
        let line = spent(&login);
        assert_eq!(line, "Ran on the Claude Code login: no per-call price (0 call(s), 0 input and 0 output tokens); the second look used the decision model: 1 call(s), 4000 input tokens, $0.00012, billed.");
        assert_eq!(line.matches('$').count(), 1);
    }

    #[test]
    fn the_second_looks_own_chat_model_is_said_on_the_api_and_on_a_login() {
        use reviewer::platform::usage::{Prices, TokenUsage};
        let api_price = || Prices { input_per_m: 1.0, output_per_m: 2.0, from: "settings".into() };
        // On the API: in the total, said as a part of it.
        let mut api = Usage::new("m");
        api.tool("review-changes").add_reply(Some(TokenUsage { prompt_tokens: 1000, completion_tokens: 0 }));
        api.tool("check-finding").add_reply(Some(TokenUsage { prompt_tokens: 1000, completion_tokens: 0 }));
        api.price_tool("check-finding", Prices { input_per_m: 10.0, output_per_m: 0.0, from: "provider".into() });
        api.price(api_price());
        assert_eq!(spent(&api), "Actual cost: $0.0110 (2 call(s), 2000 input and 0 output tokens; of it, the second look's own chat model: $0.01000).");
        // On a login: the only charge, said as billed.
        let mut login = Usage { provider: "claude-cli".into(), ..Usage::new("opus") };
        login.tool("check-finding").add_reply(Some(TokenUsage { prompt_tokens: 1000, completion_tokens: 0 }));
        login.price_tool("check-finding", api_price());
        login.on_login();
        assert!(spent(&login).ends_with("; the second look's own chat model: $0.00100, billed."), "{}", spent(&login));
    }

    #[test]
    fn the_summary_is_off_unless_asked_for_and_has_its_own_model_flags() {
        assert!(!Args::try_parse_from(["reviewer"]).unwrap().summary && Args::try_parse_from(["reviewer", "--summary"]).unwrap().summary);
        assert!(Args::try_parse_from(["reviewer", "--summary", "--eval", "cases"]).is_err());
        let c = config_with(&["--provider", "claude-cli", "--summary-provider", "claude-cli", "--summary-model", "haiku", "--summary-effort", "low"], &[]).unwrap();
        assert!(pipeline::combination(&c).unwrap().ends_with(" · summary: claude-cli haiku (effort low)"));
        // One that cannot be used stops no other run.
        let c = config_with(&["--provider", "claude-cli", "--summary-model", "haiku"], &[]).unwrap();
        assert!(pipeline::summary_problem(&c).unwrap().contains("REVIEWER_SUMMARY_PROVIDER"));
        // It is said apart from the second look's own model.
        use reviewer::platform::usage::{Prices, TokenUsage};
        let mut login = Usage { provider: "claude-cli".into(), ..Usage::new("opus") };
        login.tool("summarize-changes").add_reply(Some(TokenUsage { prompt_tokens: 1000, completion_tokens: 0 }));
        login.price_tool("summarize-changes", Prices { input_per_m: 1.0, output_per_m: 2.0, from: "settings".into() });
        login.on_login();
        assert!(spent(&login).ends_with("; the summary's own chat model: $0.00100, billed."), "{}", spent(&login));
    }

    #[test]
    fn the_vulnerability_sources_default_to_both_and_none_turns_them_off() {
        let sources = |args: &[&str], env: &[(&str, &str)]| config_with(&[&["--api-key", "k"][..], args].concat(), env).map(|c| c.vuln_sources);
        assert_eq!(sources(&[], &[]).unwrap(), ["osv", "kev"]);
        assert_eq!(sources(&["--vuln-sources", "osv"], &[]).unwrap(), ["osv"]);
        assert_eq!(sources(&[], &[("REVIEWER_VULN_SOURCES", "kev")]).unwrap(), ["kev"]);
        assert_eq!(sources(&["--vuln-sources", "osv"], &[("REVIEWER_VULN_SOURCES", "none")]).unwrap(), ["osv"]);
        assert!(sources(&["--vuln-sources", "none"], &[]).unwrap().is_empty());
        let e = sources(&["--vuln-sources", "osv,nvd"], &[]).unwrap_err().to_string();
        assert!(e.contains("\"nvd\" is not a known vulnerability source; the known ones are osv, kev."), "{e}");
        let c = config_with(&["--api-key", "k"], &[("REVIEWER_KEV_URL", "http://mirror/kev.json")]).unwrap();
        assert_eq!((c.osv_url.as_str(), c.kev_url.as_str()), ("https://api.osv.dev", "http://mirror/kev.json"));
    }

    #[test]
    fn the_decision_lines_come_from_both_flags_or_both_variables() {
        let lines = |args: &[&str], env: &[(&str, &str)]| config_with(&[&["--api-key", "k"][..], args].concat(), env).map(|c| c.check_lines);
        assert_eq!(lines(&[], &[]).unwrap(), None);
        let l = lines(&["--confirm-at", "95%", "--reject-at", "0.3"], &[]).unwrap().unwrap();
        assert_eq!((l.confirm_at, l.reject_at, l.source), (0.95, 0.3, LinesSource::Flag));
        let l = lines(&[], &[("REVIEWER_CONFIRM_AT", "90%"), ("REVIEWER_REJECT_AT", "20%")]).unwrap().unwrap();
        assert_eq!((l.confirm_at, l.reject_at, l.source), (0.9, 0.2, LinesSource::Env));
        // Flags win over the environment, whole: never one of each.
        let l = lines(&["--confirm-at", "80%", "--reject-at", "10%"], &[("REVIEWER_CONFIRM_AT", "90%"), ("REVIEWER_REJECT_AT", "20%")]).unwrap().unwrap();
        assert_eq!((l.confirm_at, l.reject_at, l.source), (0.8, 0.1, LinesSource::Flag));
        let e = |args: &[&str], env: &[(&str, &str)]| lines(args, env).unwrap_err().to_string();
        assert!(e(&["--confirm-at", "80%"], &[("REVIEWER_REJECT_AT", "20%")]).contains("are not mixed with a flag"));
        assert!(e(&[], &[("REVIEWER_CONFIRM_AT", "90%")]).starts_with("set both REVIEWER_CONFIRM_AT and REVIEWER_REJECT_AT"));
        // An empty flag is a mistake, said; an empty variable is unset.
        assert_eq!(e(&["--confirm-at", "", "--reject-at", "20%"], &[("REVIEWER_CONFIRM_AT", "90%")]), "--confirm-at is empty: give a line such as 95% or 0.95");
        assert_eq!(lines(&[], &[("REVIEWER_CONFIRM_AT", " "), ("REVIEWER_REJECT_AT", "")]).unwrap(), None);
        assert!(e(&["--confirm-at", "95", "--reject-at", "30%"], &[]).contains("\"--confirm-at: 95\" is not a chance"));
        assert_eq!(e(&["--confirm-at", "30%", "--reject-at", "40%"], &[]), "--reject-at (40%) must be lower than --confirm-at (30%)");
        assert!(e(&[], &[("REVIEWER_CONFIRM_AT", "120%"), ("REVIEWER_REJECT_AT", "40%")]).contains("from 0% to 100%"));
        assert!(Args::try_parse_from(["reviewer", "--calibrate", "x.json", "--eval", "c"]).is_err());
        assert!(Args::try_parse_from(["reviewer", "--calibrate", "x.json", "--confirm-at", "90%", "--reject-at", "20%"]).is_ok());
    }

    #[test]
    fn calibrate_prints_a_stored_runs_points_and_refuses_a_run_without_them() {
        let dir = std::env::temp_dir().join(format!("reviewer-calibrate-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let baseline = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("devtools/eval/baselines/2026-12-21-claude-cli-sonnet.json")).unwrap();
        let mut report: score_review::EvalReport = serde_json::from_str(&baseline).unwrap();
        // No points (a chat-checked run): refused with how to make them.
        std::fs::write(dir.join("none.json"), serde_json::to_string(&report).unwrap()).unwrap();
        let config = config_with(&["--api-key", "k"], &[]).unwrap();
        let e = calibration_of(&dir.join("none.json"), &config).unwrap_err().to_string();
        assert!(e.contains("has no calibration points") && e.contains("--eval-rescore"), "{e}");
        assert!(calibration_of(&dir.join("missing.json"), &config).is_err());
        // With points: the summary, the recommendation, the lines in force and where they come from.
        let point = |id: &str, p: f64, label| calibrate_checks::Point { case: "c".into(), finding_id: id.into(), file: "a.rs".into(), line: 1, severity: reviewer::shared::types::Severity::Minor, title: "t".into(), probability: p, label, relabelled: false };
        report.points = vec![point("f-1", 0.99, calibrate_checks::Label::Real), point("f-2", 0.947, calibrate_checks::Label::False)];
        std::fs::write(dir.join("points.json"), serde_json::to_string(&report).unwrap()).unwrap();
        let out = calibration_of(&dir.join("points.json"), &config).unwrap();
        assert!(out.starts_with("Calibration: 2 points") && out.contains("Recommended: confirm at 95%"), "{out}");
        assert!(out.contains("At the lines in force (confirmed at 70%, rejected at 30%; from the instruction file)"), "{out}");
        let flagged = config_with(&["--api-key", "k"], &[("REVIEWER_CONFIRM_AT", "96%"), ("REVIEWER_REJECT_AT", "50%")]).unwrap();
        assert!(calibration_of(&dir.join("points.json"), &flagged).unwrap().contains("(confirmed at 96%, rejected at 50%; from the environment)"));
        // Lines that cannot be used: the block fails, and an evaluation run only says so (it keeps its own exit status).
        let broken = Config { check_lines: Some(CheckLines { confirm_at: 0.2, reject_at: 0.5, source: LinesSource::Flag }), ..config };
        assert!(calibration_block(&report.points, &broken).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
