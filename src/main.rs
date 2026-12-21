//! The `reviewer` CLI: review a git checkout against a base, a diff file
//! or a GitHub pull request, and write `review.json` and `review.md`; with
//! `--post`, post the review to the pull request.

use anyhow::{bail, Context, Result};
use clap::Parser;
use reviewer::pipeline::{self, evaluate, Config, Progress, Request, Source, Stage};
use reviewer::platform::prompts::DEFAULT_DIR;
use reviewer::platform::usage::Usage;
use reviewer::platform::provider::{CliSettings, Provider, StoredProvider, DEFAULT_CLI_TIMEOUT_SECS};
use reviewer::shared::github::{self, DEFAULT_API_URL};
use reviewer::shared::vulns;
use reviewer::shared::types::{Status, Verdict};
use reviewer::tools::{report, score_review};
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

    #[command(flatten)]
    provider: ModelArgs,
}

/// The provider's settings, shared with the server.
#[derive(clap::Args, Debug, Clone)]
pub struct ModelArgs {
    /// Where the model calls go: api (an OpenAI-compatible API, paid per call), claude-cli (Claude Code headless on this machine's login) or opencode-cli (OpenCode headless on this machine's login).
    #[arg(long, env = "REVIEWER_PROVIDER", default_value = "api")]
    provider: Provider,
    /// The chat model. With api: any model the server at --llm-url offers (default deepseek/deepseek-v4.1-flash). With a command-line agent: passed as its --model only when set.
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
    /// An OpenAI-compatible API: Novita by default; OpenRouter, Gemini's OpenAI endpoint or a local server work the same way.
    #[arg(long, env = "REVIEWER_LLM_URL", default_value = "https://api.novita.ai/openai/v1")]
    llm_url: String,
    /// The API key (REVIEWER_API_KEY, else NOVITA_API_KEY). Never put it in a committed file.
    #[arg(long, env = "REVIEWER_API_KEY", hide_env_values = true)]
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
    /// Where the packages a change adds are looked up for known vulnerabilities: a comma list of osv (OSV.dev) and kev (CISA's list of vulnerabilities exploited in the wild), or none to turn the check off.
    #[arg(long, env = "REVIEWER_VULN_SOURCES", default_value = "osv,kev")]
    vuln_sources: String,
    /// OSV.dev's API (a mirror, or a stand-in).
    #[arg(long, env = "REVIEWER_OSV_URL", default_value = vulns::DEFAULT_OSV_URL)]
    osv_url: String,
    /// CISA's catalogue of known exploited vulnerabilities, as JSON (a mirror, or a stand-in).
    #[arg(long, env = "REVIEWER_KEV_URL", default_value = vulns::DEFAULT_KEV_URL)]
    kev_url: String,
}

impl ModelArgs {
    /// `need_key`: whether an API key is required (only the API needs one).
    /// `need_github`: whether a GitHub token is looked for (only a pull
    /// request needs one, so `gh` is not asked otherwise).
    fn config(self, need_key: bool, need_github: bool) -> Result<Config> {
        let api_key = self.api_key.or_else(|| std::env::var("NOVITA_API_KEY").ok()).filter(|k| !k.trim().is_empty());
        if need_key && self.provider == Provider::Api && api_key.is_none() {
            bail!("no API key: set REVIEWER_API_KEY (or NOVITA_API_KEY) in the shell");
        }
        Ok(Config {
            provider: self.provider,
            cli: CliSettings::new(self.claude_bin, self.opencode_bin, self.opencode_agent, self.cli_timeout_secs),
            llm_url: self.llm_url,
            api_key: api_key.unwrap_or_default(),
            model: self.provider.model(self.model.as_deref()),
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
            vuln_sources: vulns::parse_sources(&self.vuln_sources).map_err(|e| anyhow::anyhow!("--vuln-sources: {e}"))?,
            osv_url: self.osv_url,
            kev_url: self.kev_url,
            vuln_sources_unreadable: None,
        })
    }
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
    let tokens = format!("{} call(s), {} input and {} output tokens", u.calls, u.prompt_tokens, u.completion_tokens);
    match Provider::from_stored(&usage.provider) {
        StoredProvider::Known(p) => match p.tool() {
            Some(tool) => {
                let reported = usage.reported_cost_usd.map(|c| format!("; ${c:.4} reported by the tool, not a charge")).unwrap_or_default();
                format!("Ran on the {tool} login: no per-call price ({tokens}{reported}).")
            }
            None => format!("Actual cost: ${:.4} ({tokens}).", usage.cost_usd.unwrap_or(0.0)),
        },
        StoredProvider::Unknown(name) => format!("Provider not recognised ({name:?}): cost not shown ({tokens})."),
    }
}

/// Runs the evaluation set, writes eval.json and eval.md, and prints the
/// summary. The numbers are the result: it exits 0 when the set ran, 2
/// when a case's review was incomplete or failed.
fn run_evaluation(dir: &Path, out: &Path, only: &[String], rescore: Option<&Path>, provider: ModelArgs) -> Result<()> {
    let report = match rescore {
        Some(stored) => {
            let stored: score_review::EvalReport = serde_json::from_str(&read(&stored.to_path_buf(), "stored run")?).context("the stored run is not an eval.json")?;
            eprintln!("Scoring the stored run of {} again with the cases in {}; no model is called.", stored.ran_at, dir.display());
            evaluate::rescore(&stored, dir)?
        }
        None => run_set(dir, only, &provider.config(true, false)?)?,
    };
    std::fs::create_dir_all(out).with_context(|| format!("creating {}", out.display()))?;
    let md = score_review::markdown(&report);
    std::fs::write(out.join("eval.json"), serde_json::to_string_pretty(&report)?)?;
    std::fs::write(out.join("eval.md"), &md)?;
    for line in score_review::summary(&report).lines() {
        println!("{line}");
    }
    eprintln!("Wrote {} and {}", out.join("eval.md").display(), out.join("eval.json").display());
    if report.totals.incomplete + report.totals.failed > 0 {
        std::process::exit(2);
    }
    Ok(())
}

fn run_set(dir: &Path, only: &[String], config: &Config) -> Result<score_review::EvalReport> {
    eprintln!("Evaluating the cases in {} on {}...", dir.display(), config.provider.name());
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
    if let Some(dir) = &args.eval {
        return run_evaluation(dir, &args.eval_out, &args.eval_only, args.eval_rescore.as_deref(), args.provider);
    }
    let source = match (&args.diff, &args.pr) {
        (Some(file), _) => Source::Diff { text: read(file, "diff")? },
        (None, Some(pr)) => {
            let (repo, number) = github::parse_pull(pr)?;
            Source::Pull { repo, number }
        }
        (None, None) => Source::Repo { path: args.repo.clone().unwrap_or_else(|| PathBuf::from(".")), base: args.base.clone(), head: args.head.clone() },
    };
    let is_pull = args.pr.is_some();
    let guidelines = args.guidelines.as_ref().map(|f| read(f, "guidelines")).transpose()?;
    let request = Request { source, guidelines, checks: !args.no_checks };

    if args.show_prompt {
        print!("{}", pipeline::show_prompt(&request, &args.provider.config(false, is_pull)?)?);
        return Ok(());
    }
    let config = args.provider.config(!args.estimate, is_pull)?;
    if args.post && config.github_token.is_none() {
        bail!("--post needs a GitHub token: log in with `gh auth login`, or set REVIEWER_GITHUB_TOKEN");
    }
    let (estimate, guidelines) = pipeline::estimate(&request, &config)?;
    if let Some(notice) = &guidelines.notice {
        eprintln!("Guidelines: {notice}");
    }
    match config.provider.tool() {
        Some(tool) => eprintln!(
            "Estimate: runs on the {tool} login: no per-call price ({} request(s), about {} input tokens; checks about {} tokens).",
            estimate.batches, estimate.review_input_tokens, estimate.check_tokens
        ),
        None => eprintln!(
            "Estimate: ${:.4} ({} request(s), about {} input tokens; checks ${:.4}); up to ${:.4} if every request has to be asked again.",
            estimate.total_usd, estimate.batches, estimate.review_input_tokens, estimate.checks_usd, estimate.up_to_usd
        ),
    }
    if args.estimate {
        eprintln!("Nothing was paid for.");
        return Ok(());
    }

    let result = pipeline::run(
        &request,
        &config,
        &mut |stage| {
            if matches!(stage, Stage::Dependencies | Stage::Reviewing | Stage::Checking) {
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
    std::fs::write(args.out.join("review.md"), report::markdown(&done.review))?;

    println!("{}", report::headline(&done.review));
    for f in &done.review.findings {
        let check = f.check.as_ref().map(|c| format!(" [{}]", c.verdict.name().replace('_', " "))).unwrap_or_default();
        let doubt = if f.check.as_ref().is_some_and(|c| c.verdict == Verdict::Rejected) { " (likely a false positive)" } else { "" };
        println!("  {:<8} {}:{}  {}{check}{doubt}", f.severity.name(), f.file, f.line, f.title);
    }
    for s in done.review.skipped.iter().filter(|s| !s.by_design) {
        println!("  NOT REVIEWED {}: {}", s.file, s.reason);
    }
    eprintln!("{} {:.1} s. Instructions {}.", spent(&done.usage), done.usage.run_secs, done.prompts.fingerprint);
    eprintln!("Wrote {} and {}", args.out.join("review.md").display(), args.out.join("review.json").display());
    if args.post {
        let pull = done.pull.as_ref().context("the review has no pull request to post to")?;
        let posted = pipeline::post(&pipeline::draft(&done.review), pull, &config).context("posting the review to the pull request")?;
        if posted.inline {
            eprintln!("Posted to the pull request: {}", posted.html_url);
        } else {
            eprintln!("Posted to the pull request, with the line comments in the summary (GitHub would not take them on lines): {}", posted.html_url);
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
    fn a_command_line_agent_needs_no_key_and_gets_no_default_model() {
        let args = Args::try_parse_from(["reviewer", "--provider", "claude-cli", "--estimate"]).unwrap();
        let config = args.provider.config(true, false).unwrap();
        assert_eq!((config.provider, config.model.as_str(), config.cli.claude_bin.as_str()), (Provider::ClaudeCli, "", "claude"));
        let args = Args::try_parse_from(["reviewer", "--provider", "opencode-cli", "--model", "anthropic/claude-x", "--opencode-agent", "review", "--cli-timeout-secs", "30"]).unwrap();
        let config = args.provider.config(true, false).unwrap();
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

    #[test]
    fn the_vulnerability_sources_default_to_both_and_none_turns_them_off() {
        let config = |extra: &[&str]| {
            let mut argv = vec!["reviewer", "--provider", "claude-cli"];
            argv.extend_from_slice(extra);
            Args::try_parse_from(argv).unwrap().provider.config(false, false)
        };
        assert_eq!(config(&[]).unwrap().vuln_sources, ["osv", "kev"]);
        assert_eq!(config(&["--vuln-sources", "osv"]).unwrap().vuln_sources, ["osv"]);
        assert!(config(&["--vuln-sources", "none"]).unwrap().vuln_sources.is_empty());
        let e = config(&["--vuln-sources", "osv,nvd"]).unwrap_err().to_string();
        assert!(e.contains("\"nvd\" is not a known vulnerability source; the known ones are osv, kev."), "{e}");
        assert_eq!(config(&[]).unwrap().osv_url, "https://api.osv.dev");
    }
}
