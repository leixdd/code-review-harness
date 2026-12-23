//! Layer 3, the run: the tools put together in order. Fetch the diff,
//! split it, take secrets out, choose the guidelines, review each batch,
//! check each finding, and put the review together with what it used.
//! The CLI and the code reviewer module's workers both run this. A pull
//! request is fetched from its git host; posting the review back to it is
//! a separate step (`post`) the caller takes after the run.
//!
//! A run never reports more than it did: a batch whose request failed is
//! listed as not reviewed and the review is `incomplete`; a diff with
//! nothing reviewable is `nothing_to_review`. Only `complete` with no
//! findings means the code came back clean.

mod at_limit;
mod batches;
mod budget;
pub mod evaluate;
mod exact_fixes;
mod follow_up;
pub mod jobs;
pub mod record;
pub mod reply;
#[cfg(test)]
mod reply_cases;
mod summary;
#[cfg(test)]
mod fix_cases;
#[cfg(test)]
mod summary_cases;

/// The tests' settings: no keys, nothing resolved (for other modules' tests).
#[cfg(test)]
pub fn tests_config() -> Config {
    tests::config()
}

use budget::Rate;
pub use jobs::{CheckChoice, Globals, Job, JobChoice, JobModel, JobSettings, KeySources};

use crate::config::{guidelines, run_prompts};
use crate::platform::limits::the_limit;
use crate::platform::log::{self, instead, ours, Named, Reason, Told, Why};
use crate::platform::prompts::{chance, Prompts, PromptsUsed};
use crate::platform::provider::{
    host_of, limit_reached, origin_of, reasoning_effort, ChatModel, Classifier, CliChat, CliSettings, JobProvider, NovitaClassifier, OpenAiCompatChat, Provider, Route, DEFAULT_CLASSIFIER_MODEL,
    DEFAULT_CLASSIFIER_PRICE, DEFAULT_CLASSIFIER_URL, NOVITA_HOST,
};
use crate::platform::usage::{ChatUsage, ClassifierUsage, LinesUsed, Prices, Usage};
use crate::shared::ceiling::{Ceiling, Cut, Limit, RankedFile};
use crate::shared::git;
use crate::shared::limit_stop::LimitStop;
use crate::shared::learnings::{self, Learning, LearningsApplied};
use crate::shared::github::{GitHost, GitHubApi};
use crate::shared::globs::{self, Globs};
use crate::shared::sources::{Checkout, Folder, HostTree, Remembering, SourceFiles};
use crate::shared::symbols::{Index, MemoryCache, SymbolCache};
use crate::shared::types::{ContextUsed, DiffFile, Finding, GuidelinesSource, GuidelinesUsed, Review, ReviewRules, Since, Skipped, Status, DEPENDENCY_SOURCE, short_sha};
use crate::shared::vulns::{self, VulnSource};
use crate::tools::detect_stack::{self, Manifests};
use crate::tools::estimate::{self, CeilingEstimate, Estimate};
use crate::tools::split_diff::{self, Facts, Plan};
use crate::tools::post_review;
use crate::tools::check_finding::{CheckUsage, CheckWith, Contexts};
use crate::tools::{check_finding, fetch_diff, fetch_pull_request, index_repository, match_learnings, read_context, review_changes, scan_dependencies, scan_secrets};
pub use summary::TRIVIAL_LINES;
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};


/// The provider and the run's settings.
#[derive(Debug, Clone)]
pub struct Config {
    /// Where the model calls go: the API (the default) or a command-line
    /// agent on the machine's own login.
    pub provider: Provider,
    /// How a command-line agent is run (only for those providers).
    pub cli: CliSettings,
    pub llm_url: String,
    /// Needed only for the API.
    pub api_key: String,
    /// The model; empty for a command-line agent's own default.
    pub model: String,
    /// US dollars per million tokens, used when the provider's model list
    /// gives no price.
    pub input_price: f64,
    pub output_price: f64,
    pub prompts_dir: PathBuf,
    pub batch_chars: usize,
    /// GitHub's API (`REVIEWER_GITHUB_API_URL`): GitHub's own, GitHub
    /// Enterprise's or a stand-in.
    pub github_api_url: String,
    /// The GitHub token (`shared::github::resolve_token`); without one only
    /// public repositories can be read and nothing can be posted.
    pub github_token: Option<String>,
    /// The sources of known vulnerabilities a change's new dependencies are
    /// looked up in (`osv`, `kev`; `shared::vulns::KNOWN_SOURCES`); empty
    /// turns the check off.
    pub vuln_sources: Vec<String>,
    /// OSV.dev's API (`REVIEWER_OSV_URL`) and CISA's catalogue
    /// (`REVIEWER_KEV_URL`): theirs, a mirror or a stand-in.
    pub osv_url: String,
    pub kev_url: String,
    /// Set when the list of sources could not be read (the server's
    /// settings): the dependency check does not run, and the dependency
    /// files are listed as not checked with this reason. Never replaced by
    /// a default list, which could switch on a check someone switched off.
    pub vuln_sources_unreadable: Option<String>,
    /// The decision model and which model takes the second look.
    pub classifier: ClassifierConfig,
    /// The context beyond the diff (`--context`, `REVIEWER_CONTEXT`).
    pub context: ContextSetting,
    /// The decision check's lines in place of the instruction file's
    /// (`check_finding/prompts/settings.md`): from a flag (`--confirm-at`,
    /// `--reject-at`) or the decision model's profile on the server. None:
    /// the file's.
    pub check_lines: Option<CheckLines>,
    /// Each model job's provider, model, effort and base URL, in layers,
    /// and the keys the environment gives (decision 0032). `apply_jobs`
    /// resolves them into the fields above; empty (the tests'), the fields
    /// above are used as they are.
    pub jobs: JobSettings,
    /// Where the guidelines the owner keeps on the server are read when a
    /// run starts (the guidelines module's store, put here by the shell;
    /// decision 0031). `None`: the files alone, as on the CLI.
    pub guidelines: Option<Arc<dyn guidelines::Store>>,
    /// Where a repository's learnings (what its team turned down) are read
    /// for a pull request's review (the learnings module's store, put here
    /// by the shell; decision 0035). `None`: none, as on the CLI.
    pub learnings: Option<Arc<dyn learnings::Store>>,
    /// The review rules of the pull request's connected repository, read
    /// when the review starts (decision 0034); `None`: no rules (the CLI,
    /// a checkout, a pasted diff).
    pub rules: Option<ReviewRules>,
    /// Whether a summary of the change is added (`--summary`; decision
    /// 0038); a repository's rules ask for one with their own switch.
    pub summary: bool,
    /// What one review may use (`--max-cost`, `--max-input-tokens`; the
    /// server's default; decision 0041), a repository's own over it; empty:
    /// no ceiling, and the requests are byte for byte as before there was one.
    pub ceiling: Ceiling,
}

/// Whether the reviewer is given unchanged code from the repository beside
/// the diff (backlog B-02, decision 0027), and how much.
#[derive(Clone)]
pub struct ContextSetting {
    /// On by default; off reviews the diff alone, as before.
    pub on: bool,
    /// The most characters of context per batch (`--context-chars`).
    pub budget_chars: usize,
    /// Where each file's names and definitions are kept by content id (the
    /// server's table); `None`: in memory, for this run only. A local
    /// checkout always uses memory.
    pub cache: Option<Arc<dyn SymbolCache>>,
}

impl Default for ContextSetting {
    fn default() -> ContextSetting {
        ContextSetting { on: true, budget_chars: read_context::DEFAULT_BUDGET_CHARS, cache: None }
    }
}

impl std::fmt::Debug for ContextSetting {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ContextSetting").field("on", &self.on).field("budget_chars", &self.budget_chars).field("cache", &self.cache.as_ref().map(|_| "<shared>")).finish()
    }
}

/// `on` or `off` (also yes/no, true/false), as `--context` and
/// `REVIEWER_CONTEXT` take it.
pub fn parse_on_off(s: &str) -> Result<bool, String> {
    match s.trim().to_ascii_lowercase().as_str() {
        "on" | "yes" | "true" | "1" => Ok(true),
        "off" | "no" | "false" | "0" => Ok(false),
        other => Err(format!("`{other}` is not on or off")),
    }
}

pub use crate::platform::usage::LinesSource;

/// The decision check's lines given in place of the file's: confirmed at
/// or above `confirm_at`, rejected at or below `reject_at` (fractions;
/// reject below confirm). The reasoning band is always the file's.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CheckLines {
    pub confirm_at: f64,
    pub reject_at: f64,
    /// `Flag`, `Env` or `Profile`.
    pub source: LinesSource,
}

impl CheckLines {
    /// The lines from two texts in the strict format the settings file
    /// takes (`95%` or `0.95`; a bare `95` is refused), the reject line
    /// below the confirm line. Each error is a sentence naming `names`.
    pub fn parse(confirm: &str, reject: &str, names: (&str, &str), source: LinesSource) -> Result<CheckLines, String> {
        let confirm_at = chance(confirm, names.0)?;
        let reject_at = chance(reject, names.1)?;
        if let Some(why) = check_finding::lines_problem(confirm_at, reject_at, names.1, names.0) {
            return Err(why);
        }
        Ok(CheckLines { confirm_at, reject_at, source })
    }

    /// The lines given when a program starts: both from the flags
    /// (`--confirm-at`, `--reject-at`) when either flag is given, else both
    /// from the environment (`REVIEWER_CONFIRM_AT`, `REVIEWER_REJECT_AT`,
    /// read through `env`), never one from each; none when neither is set.
    /// A flag given empty is an error; an empty variable counts as unset.
    pub fn from_flags_or_env(confirm: Option<String>, reject: Option<String>, env: &dyn Fn(&str) -> Option<String>) -> Result<Option<CheckLines>, String> {
        if confirm.is_some() || reject.is_some() {
            return match (confirm, reject) {
                (Some(c), _) if c.trim().is_empty() => Err("--confirm-at is empty: give a line such as 95% or 0.95".into()),
                (_, Some(r)) if r.trim().is_empty() => Err("--reject-at is empty: give a line such as 30% or 0.3".into()),
                (Some(c), Some(r)) => CheckLines::parse(&c, &r, ("--confirm-at", "--reject-at"), LinesSource::Flag).map(Some),
                _ => Err("give both --confirm-at and --reject-at, or neither (the environment's REVIEWER_CONFIRM_AT and REVIEWER_REJECT_AT are not mixed with a flag)".into()),
            };
        }
        let var = |name: &str| env(name).filter(|v| !v.trim().is_empty());
        match (var("REVIEWER_CONFIRM_AT"), var("REVIEWER_REJECT_AT")) {
            (None, None) => Ok(None),
            (Some(c), Some(r)) => CheckLines::parse(&c, &r, ("REVIEWER_CONFIRM_AT", "REVIEWER_REJECT_AT"), LinesSource::Env).map(Some),
            _ => Err("set both REVIEWER_CONFIRM_AT and REVIEWER_REJECT_AT, or neither to use the profile's or the instruction file's lines".into()),
        }
    }
}

/// The decision check's settings a run uses: the file's (the run's
/// instructions), with the lines of `config.check_lines` in their place
/// when given; and where the lines came from.
pub fn decision_settings(config: &Config, prompts: &Prompts) -> Result<(check_finding::DecisionSettings, LinesSource)> {
    let file = check_finding::settings(prompts);
    match &config.check_lines {
        Some(l) => Ok((check_finding::with_lines(file, l.confirm_at, l.reject_at).map_err(|e| instead("the second look's lines cannot be used", &[], e.to_string()))?, l.source)),
        None => Ok((file, LinesSource::File)),
    }
}

/// The lines in force with these settings, read without calling a model:
/// `(confirm_at, reject_at, source)`.
pub fn lines_in_force(config: &Config) -> Result<(f64, f64, LinesSource)> {
    let prompts = run_prompts::load(&config.prompts_dir);
    let (s, source) = decision_settings(config, &prompts)?;
    Ok((s.confirm_at, s.reject_at, source))
}

/// The instruction file's lines (the default when there is no flag and no
/// profile): `(confirm_at, reject_at)`.
pub fn file_lines(config: &Config) -> (f64, f64) {
    let s = check_finding::settings(&run_prompts::load(&config.prompts_dir));
    (s.confirm_at, s.reject_at)
}

/// The second look's lines in words, for the report and the page:
/// "Second look: decision model autotrust/jev-27b-vl, confirmed at 95%,
/// rejected at 30% (profile)". None when the run did not use the decision
/// model or its usage was stored before the lines were recorded.
pub fn second_look(usage: &Usage) -> Option<String> {
    let l = usage.decision_lines.as_ref()?;
    let pct = |p: f64| format!("{}%", (p * 1000.0).round() / 10.0);
    let model = if usage.classifier_model.is_empty() { String::new() } else { format!(" {}", usage.classifier_model) };
    Some(format!("Second look: decision model{model}, confirmed at {}, rejected at {} ({})", pct(l.confirm_at), pct(l.reject_at), l.source))
}

/// The model that checks, once `auto` is resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Checker {
    Decision,
    Chat,
}

impl Checker {
    pub fn name(self) -> &'static str {
        match self {
            Checker::Decision => "decision",
            Checker::Chat => "chat",
        }
    }
}

/// The decision model's settings.
#[derive(Debug, Clone, PartialEq)]
pub struct ClassifierConfig {
    pub check_with: CheckChoice,
    /// The decision endpoint (`REVIEWER_CLASSIFIER_URL`); `None` for
    /// Novita's.
    pub url: Option<String>,
    /// The key for it (`classifier_key`); `None`: no key, so `auto` checks
    /// with the chat model.
    pub api_key: Option<String>,
    /// `REVIEWER_CLASSIFIER_MODEL`.
    pub model: String,
    /// US dollars per million input tokens (`REVIEWER_CLASSIFIER_PRICE`).
    pub price: f64,
}

impl Default for ClassifierConfig {
    fn default() -> ClassifierConfig {
        ClassifierConfig { check_with: CheckChoice::Auto, url: None, api_key: None, model: DEFAULT_CLASSIFIER_MODEL.to_string(), price: DEFAULT_CLASSIFIER_PRICE }
    }
}

impl ClassifierConfig {
    /// The endpoint the decision model is asked at.
    pub fn url(&self) -> &str {
        self.url.as_deref().unwrap_or(DEFAULT_CLASSIFIER_URL)
    }
}

/// Which model takes the second look with these settings. `auto` is the
/// decision model whenever it has a key, whatever the chat provider (the
/// owner's decision of 2026-12-21: also under Claude Code and OpenCode),
/// and the chat model when it has none.
pub fn checker(config: &Config) -> Checker {
    match config.classifier.check_with {
        CheckChoice::Decision => Checker::Decision,
        CheckChoice::Chat => Checker::Chat,
        CheckChoice::Auto if config.classifier.api_key.is_some() => Checker::Decision,
        CheckChoice::Auto => Checker::Chat,
    }
}

/// Checks the settings before anything runs: the decision model asked for
/// by name (`--check-with decision`) with no key for it is an error, never
/// a classifier with an empty key. Both binaries call it at startup.
pub fn check_settings(config: &Config) -> Result<()> {
    if config.classifier.check_with == CheckChoice::Decision && config.classifier.api_key.is_none() {
        bail!(
            "--check-with decision (REVIEWER_CHECK_WITH) needs a key for the decision model at {}: set REVIEWER_CLASSIFIER_KEY{}, or check with the chat model (--check-with chat or auto)",
            host_of(config.classifier.url()),
            if host_of(config.classifier.url()) == NOVITA_HOST { " or NOVITA_API_KEY" } else { "" }
        );
    }
    Ok(())
}

/// Where the second look sends the finding and the lines it points at,
/// when that is not where the reviews already go: the decision endpoint's
/// host; a check job's own API's host (its base URL, else the API's) when
/// the review is not on that API at the same host and port; a check job's
/// own command-line agent ("the Claude Code login") when the review is not
/// on that agent. `None` when the check runs on the review's own model.
pub fn check_sent_to(config: &Config) -> Option<String> {
    if let Some(c) = own_check_chat(config) {
        return match c.chat()?.route() {
            Route::Api => {
                let url = c.base_url.as_ref().map(|u| u.value.as_str()).unwrap_or(config.llm_url.as_str());
                let same = config.provider == Provider::Api && origin_of(url) == origin_of(&config.llm_url);
                (!same).then(|| host_of(url))
            }
            Route::Login(_) => {
                let p = c.chat()?;
                (p != config.provider).then(|| format!("the {} login", p.tool().unwrap_or(p.name())))
            }
        };
    }
    (checker(config) == Checker::Decision).then(|| host_of(config.classifier.url()))
}

/// Which model takes the second look and where it sends what it checks,
/// in words, for the startup lines and the settings.
pub fn describe_checks(config: &Config) -> String {
    if let Some(c) = own_check_chat(config) {
        return match check_sent_to(config) {
            Some(to) => format!("second look: {} (the finding and the lines it points at are sent to {to})", c.used().line()),
            None => format!("second look: {} (on the review's own provider: nothing else leaves)", c.used().line()),
        };
    }
    match (check_sent_to(config), config.classifier.check_with) {
        (Some(host), _) => format!("second look: the decision model at {host} (the finding and the lines it points at are sent there)"),
        (None, CheckChoice::Chat) => "second look: chat (asked for; nothing leaves the chat provider)".to_string(),
        (None, _) => "second look: chat (no key for the decision model)".to_string(),
    }
}

/// The decision model, when these settings check with it; an error when
/// they ask for it and there is no key.
pub fn classifier(config: &Config) -> Result<Option<Box<dyn Classifier>>> {
    check_settings(config)?;
    Ok(match (checker(config), &config.classifier.api_key) {
        (Checker::Decision, Some(key)) => Some(Box::new(NovitaClassifier { url: config.classifier.url().to_string(), api_key: key.clone(), model: config.classifier.model.clone() })),
        _ => None,
    })
}

/// The models a run uses (the seam the tests use): the chat model, and the
/// decision model when the checks use it.
#[derive(Clone, Copy)]
pub struct Models<'a> {
    pub chat: &'a dyn ChatModel,
    /// `Some`: the findings are checked with it; `None`: with `chat`.
    pub classifier: Option<&'a dyn Classifier>,
    /// A chat model of the check job's own (another provider, model or
    /// effort than the review's), used when `classifier` is `None`;
    /// `None`: the checks use `chat`.
    pub check_chat: Option<&'a dyn ChatModel>,
    /// The same for the summary of the change.
    pub summary_chat: Option<&'a dyn ChatModel>,
}

impl<'a> Models<'a> {
    /// The chat model and the decision model, the checks on either.
    pub fn new(chat: &'a dyn ChatModel, classifier: Option<&'a dyn Classifier>) -> Models<'a> {
        Models { chat, classifier, check_chat: None, summary_chat: None }
    }
}

/// Resolves the jobs (`JobSettings::resolve`) into the settings the run
/// reads: the review job into `provider`, `model`, `llm_url`, `api_key` and
/// Claude Code's effort; the check job into `classifier` (the decision
/// model, or `chat`/`auto` as before) or a chat model of its own. With
/// `need_keys`, a job a run cannot do without a key for is refused with its
/// sentence; without (the estimate, the prompt preview), it is not. Run
/// again whenever a layer changes (the server, when each review starts):
/// it reads only the layers.
pub fn apply_jobs(config: &mut Config, need_keys: bool) -> Result<()> {
    let resolved = config.jobs.resolve().map_err(|e| instead("the models set per job cannot be used", &[], e.to_string()))?;
    let find = |job: Job| resolved.iter().find(|m| m.job == job).ok_or_else(|| ours("the {} job was not resolved", &[&job.name()]));
    let (review, check) = (find(Job::Review)?, find(Job::Check)?);
    let provider = review.chat().ok_or_else(|| anyhow!("the review job needs a chat model"))?;
    if need_keys {
        if let Some(p) = &review.problem {
            return Err(cannot_run("review", p));
        }
    }
    config.provider = provider;
    config.model = review.model.value.clone();
    if let Some(u) = &review.base_url {
        config.llm_url = u.value.clone();
    }
    config.api_key = review.key.clone().unwrap_or_default();
    if provider == Provider::ClaudeCli {
        config.cli.effort = Some(review.effort.value.clone().unwrap_or_else(|| "default".into()));
    }
    let asked = check.asked.value.as_str();
    match check.provider.value {
        JobProvider::Decision => {
            if need_keys && asked != "auto" {
                if let Some(p) = &check.problem {
                    return Err(cannot_run("check", p));
                }
            }
            config.classifier.check_with = if asked == "auto" { CheckChoice::Auto } else { CheckChoice::Decision };
            config.classifier.url = check.base_url.as_ref().map(|u| u.value.clone());
            config.classifier.model = check.model.value.clone();
            config.classifier.api_key = check.key.clone();
        }
        JobProvider::Chat(_) => {
            if need_keys {
                if let (Some(p), false) = (&check.problem, check_follows_review(check)) {
                    return Err(cannot_run("check", p));
                }
            }
            config.classifier.check_with = if asked == "auto" { CheckChoice::Auto } else { CheckChoice::Chat };
            config.classifier.api_key = None;
        }
    }
    config.jobs.resolved = resolved;
    Ok(())
}

/// Whether the check job runs on the review's own model (`chat`, or `auto`
/// with no key for the decision model).
fn check_follows_review(check: &JobModel) -> bool {
    matches!(check.asked.value.as_str(), "chat" | "auto") && check.chat().is_some()
}

/// The check job when it has a chat model of its own.
pub fn own_check_chat(config: &Config) -> Option<&JobModel> {
    config.jobs.get(Job::Check).filter(|c| c.chat().is_some() && !check_follows_review(c))
}

/// The chat model of a job: the API at its base URL with its key and
/// effort, or a command-line agent with its effort.
pub fn chat_model_for(job: &JobModel, config: &Config) -> Option<Box<dyn ChatModel>> {
    let provider = job.chat()?;
    Some(match provider.route() {
        Route::Api => Box::new(OpenAiCompatChat {
            base_url: job.base_url.as_ref().map(|u| u.value.clone()).unwrap_or_else(|| config.llm_url.clone()),
            api_key: job.key.clone().unwrap_or_default(),
            model: job.model.value.clone(),
            effort: job.effort.value.clone(),
        }),
        Route::Login(flavour) => {
            let mut cli = config.cli.clone();
            cli.effort = Some(job.effort.value.clone().unwrap_or_else(|| "default".into()));
            Box::new(CliChat::new(flavour, &cli, &job.model.value))
        }
    })
}

/// Whether the settings or the repository's rules ask for a summary of the
/// change (decision 0038).
fn wants_summary(config: &Config) -> bool {
    config.summary || config.rules.as_ref().is_some_and(|r| r.summary)
}

/// The summary's job when it has a chat model of its own; `None`: the
/// review's.
fn own_summary_chat(config: &Config) -> Option<&JobModel> {
    config.jobs.get(Job::Summary).filter(|j| j.asked.value != "chat")
}

/// Why the summary's job cannot run, in words; a problem it only shares
/// with the review, whose model it follows, is the review's to say.
pub fn summary_problem(config: &Config) -> Option<String> {
    let shared = config.jobs.get(Job::Review).and_then(|r| r.problem.clone());
    config.jobs.get(Job::Summary)?.problem.clone().filter(|p| own_summary_chat(config).is_some() || Some(p) != shared.as_ref())
}

/// The summary's own chat model, when one is wanted and it has one that
/// can run.
fn summary_chat(config: &Config) -> Option<Box<dyn ChatModel>> {
    let job = own_summary_chat(config).filter(|j| wants_summary(config) && j.problem.is_none())?;
    chat_model_for(job, config)
}

/// A job that cannot run, with its sentence (it can quote the settings).
fn cannot_run(job: &'static str, problem: &str) -> anyhow::Error {
    instead("the {} job cannot run on the model set for it: a key or its program is missing, or a setting is refused (the Settings page says which)", &[&job], problem)
}

/// The check job's own chat model, when it has one; an error (its
/// sentence) when it has no key.
pub fn check_chat(config: &Config) -> Result<Option<Box<dyn ChatModel>>> {
    match own_check_chat(config) {
        Some(c) => match &c.problem {
            Some(p) => Err(cannot_run("check", p)),
            None => Ok(chat_model_for(c, config)),
        },
        None => Ok(None),
    }
}

/// The models of the run in one line ("review: api m (effort low) ·
/// check: decision d at api.novita.ai"), once the jobs are resolved.
pub fn combination(config: &Config) -> Option<String> {
    (!config.jobs.resolved.is_empty()).then(|| jobs::combination(&config.jobs.resolved))
}

impl Config {
    /// GitHub as these settings name it.
    pub fn github(&self) -> GitHubApi {
        GitHubApi { api_url: self.github_api_url.clone(), token: self.github_token.clone() }
    }
}

/// What to review.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Source {
    /// A git checkout: `head` against `base`, or the working tree when
    /// there is no head.
    Repo { path: PathBuf, base: String, head: Option<String> },
    /// Unified diff text; `folder`, when given (an evaluation case's
    /// `repo/`), holds the files as they are after the change, read as
    /// context. `folder` is never read from or written to JSON
    /// (`serde(skip)`): only code sets it (the evaluation set), so no
    /// request, stored or sent to the API, can make the reviewer read a
    /// folder.
    Diff {
        text: String,
        #[serde(skip)]
        folder: Option<PathBuf>,
    },
    /// A pull request on GitHub: `repo` is `owner/name`. With `since`, a
    /// follow-up: only the commits since an earlier review's head, its
    /// findings matched against the earlier ones (`Review.follow_up`).
    /// `since` is never read from or written to JSON (`serde(skip)`), as
    /// `folder` is not: only code sets it (the code reviewer's worker, from
    /// a review it has checked), so no request can name the range or the
    /// earlier findings.
    Pull {
        repo: String,
        number: u64,
        #[serde(skip)]
        since: Option<Since>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub source: Source,
    /// Guidelines for this review; they win over the repository's own and
    /// the defaults.
    pub guidelines: Option<String>,
    /// Whether each finding is checked a second time.
    pub checks: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Fetching,
    Splitting,
    /// Indexing the repository's names and definitions and reading the
    /// context beyond the diff; reported only when it runs.
    Indexing,
    /// Looking the packages the change adds up for known vulnerabilities;
    /// reported only when the lookup runs.
    Dependencies,
    Reviewing,
    Checking,
    /// Asking the decision model whether findings are the same kind as
    /// something the repository's team dismissed; reported only when it asks.
    Learnings,
    /// Waiting for the summary of the change, which is written beside the
    /// stages above; reported only when they were done first.
    Summary,
    Reporting,
}

impl Stage {
    pub fn name(self) -> &'static str {
        match self {
            Stage::Fetching => "fetching",
            Stage::Splitting => "splitting",
            Stage::Indexing => "indexing",
            Stage::Dependencies => "dependencies",
            Stage::Reviewing => "reviewing",
            Stage::Checking => "checking",
            Stage::Learnings => "learnings",
            Stage::Summary => "summary",
            Stage::Reporting => "reporting",
        }
    }
}

/// What happens within a stage, reported after the fact, for display only.
#[derive(Debug, Clone, PartialEq)]
pub enum Progress {
    Guidelines(GuidelinesUsed),
    Batch { done: usize, total: usize },
    Check { done: usize, total: usize },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunResult {
    pub review: Review,
    pub usage: Usage,
    pub prompts: PromptsUsed,
    /// The pull request reviewed, when it was one.
    #[serde(default)]
    pub pull: Option<PullInfo>,
}

/// The pull request a review was of: where to post it, and the commit the
/// review is of.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PullInfo {
    pub repo: String,
    pub number: u64,
    pub head_sha: String,
    pub html_url: String,
}

pub use exact_fixes::{edit_fix, no_fix};
pub use post_review::{held_back_line, with_held_back, Draft, DraftComment, DraftFix, HeldComment, Posted, Section, MAX_SECTION_CHARS};

/// A run that failed, with what it used up to the failure.
#[derive(Debug)]
pub struct RunFailure {
    pub error: String,
    /// The same, as the log may say it.
    pub why: Why,
    pub usage: Box<Usage>,
    pub prompts: Box<PromptsUsed>,
}

/// Everything decided before a model is called.
struct Prepared {
    scope: String,
    /// The changed files, redacted, until they are planned (`Prepared::plan`).
    changed: Vec<DiffFile>,
    ignore: Globs,
    /// What is known of them beside their paths, for the order of risk.
    facts: Facts,
    secrets: Vec<Finding>,
    /// The packages the change adds or moves to a new version.
    dependencies: scan_dependencies::Extracted,
    guidelines: String,
    guidelines_used: GuidelinesUsed,
    pull: Option<PullInfo>,
    /// Where the files for the context beyond the diff come from, if anywhere.
    files: Option<FilesFrom>,
    /// A follow-up review's earlier findings and the diff between the heads.
    follow: Option<follow_up::Pending>,
    /// What a summary of the change is written from, when one is asked for.
    summary: Option<summary::Input>,
    /// Files whose lines no one-click fix can replace as they are.
    not_plain: std::collections::BTreeSet<String>,
}

impl Prepared {
    /// Under a ceiling the summary may use a part of it
    /// (`budget::SUMMARY_SHARE`): of a change too large for that it is shown
    /// less, so that the files have the rest. Before `plan` takes the files.
    fn fit_summary(&mut self, limit: Limit, rates: &budget::Rates, prompts: &Prompts) {
        if let Some(s) = &mut self.summary {
            if let Some(room) = s.request_chars(prompts).and_then(|chars| rates.summary_room(limit, chars, s.shown_chars())) {
                s.shrink(&self.changed, &self.ignore, room);
            }
        }
    }

    /// The changed files as batches, and, when the review has a ceiling,
    /// riskiest first, each with why it comes where it does. Without one the
    /// diff's order is kept.
    fn plan(&mut self, config: &Config) -> (Plan, Vec<RankedFile>) {
        let files = std::mem::take(&mut self.changed);
        let (files, ranked) = if ceiling_of(config).is_some() { split_diff::rank(files, &self.facts) } else { (files, Vec::new()) };
        (split_diff::plan(files, config.batch_chars, &self.ignore), ranked)
    }
}

/// Where a review's files come from, for its context beyond the diff.
#[derive(Debug, Clone)]
enum FilesFrom {
    /// A checkout at the head reviewed, or its working tree.
    Checkout(Checkout),
    /// A pull request's head commit on the git host.
    Pull { repo: String, sha: String },
    /// A folder with the files after the change (an evaluation case).
    Folder(Folder),
}

impl FilesFrom {
    /// A local checkout's files are indexed in memory, never in a shared cache.
    fn is_local_checkout(&self) -> bool {
        matches!(self, FilesFrom::Checkout(_))
    }
}

/// The `package.json` files that govern the touched paths: the root's and
/// those in the folders above each touched file (a monorepo's apps).
fn manifests(repo: &Path, paths: &[&str]) -> Manifests {
    let mut dirs: Vec<PathBuf> = vec![PathBuf::new()];
    for p in paths {
        let mut dir = Path::new(p).parent();
        while let Some(d) = dir {
            if !d.as_os_str().is_empty() && !dirs.contains(&d.to_path_buf()) {
                dirs.push(d.to_path_buf());
            }
            dir = d.parent();
        }
    }
    let read = |rel: &Path| std::fs::read_to_string(repo.join(rel)).ok().filter(|s| s.len() < 1_000_000);
    Manifests {
        package_jsons: dirs.iter().take(200).filter_map(|d| read(&d.join("package.json"))).collect(),
        cargo_toml: repo.join("Cargo.toml").is_file(),
        python: repo.join("pyproject.toml").is_file() || repo.join("requirements.txt").is_file(),
    }
}

/// Whether pasted text is a diff this tool takes: not too large, and a
/// unified diff (`split_diff::parse` reads a file change from it) unless it
/// is blank. Cheap: no model, no git, nothing stored. `prepare` and the
/// code reviewer's `POST /reviews` both use it, so they refuse alike.
pub fn check_pasted(text: &str) -> Result<()> {
    if text.len() > fetch_diff::MAX_DIFF_BYTES {
        return Err(ours("the diff is over the {} MB this tool takes: review a smaller change", &[&(fetch_diff::MAX_DIFF_BYTES / 1_048_576)]));
    }
    if !text.trim().is_empty() && split_diff::parse(text).is_empty() {
        return Err(ours("the text given is not a unified diff (no file changes could be read from it)", &[]));
    }
    Ok(())
}

/// The pull request's repository a request names, if it names one.
fn repository_of(req: &Request) -> Option<&str> {
    match &req.source {
        Source::Pull { repo, .. } => Some(repo.as_str()),
        _ => None,
    }
}

/// The ceiling in force for a run with these settings: the server's (or
/// the command line's) with the repository's own over it, in dollars when
/// the review's model has a price per call, else in input tokens.
fn ceiling_of(config: &Config) -> Option<Limit> {
    let own = config.rules.as_ref().map_or(Ceiling::default(), |r| Ceiling { max_cost: r.max_cost, max_input_tokens: r.max_input_tokens });
    own.over(config.ceiling).limit(is_priced(config))
}

/// What each job's calls count against the ceiling, as the run's costs are
/// worked out (`settle`). In dollars, a job on a login beside a priced
/// review counts nothing: it costs nothing per call.
fn ceiling_rates(limit: Limit, config: &Config, models: Models, checks: bool) -> budget::Rates {
    let (check_job, summary_job) = (own_check_chat(config), own_summary_chat(config));
    let decides = checker(config) == Checker::Decision;
    let fixes = exact_fixes::wanted(config.rules.as_ref());
    match limit {
        Limit::InputTokens(_) => {
            let of = |job: Option<&JobModel>| Rate::tokens(matches!(job.and_then(JobModel::chat).unwrap_or(config.provider).route(), Route::Login(_)));
            budget::Rates { review: of(None), check: of(check_job), summary: of(summary_job), decision: Rate::tokens(false), decides, checks, fixes }
        }
        Limit::Usd(_) => {
            let usd = |p: Prices| Rate::usd((p.input_per_m, p.output_per_m));
            let review = usd(prices(models.chat, config));
            let of = |job: Option<&JobModel>, own: Option<&dyn ChatModel>| job.zip(own).map_or(review, |(j, own)| usd(job_prices(j, Some(own), config)));
            budget::Rates { review, check: of(check_job, models.check_chat), summary: of(summary_job, models.summary_chat), decision: Rate::usd((config.classifier.price, 0.0)), decides, checks, fixes }
        }
    }
}

/// Whether the review's model has a price per call: then the ceiling is in
/// dollars, else in input tokens.
pub fn is_priced(config: &Config) -> bool {
    matches!(config.provider.route(), Route::Api)
}

/// Why a ceiling in these rules holds nothing back now, in a sentence: it
/// is in the other unit than the one reviews are held to on this server's
/// model, so the server's ceiling applies. `None` when it applies, when it
/// is 0 (none) or when there is none.
pub fn unused_ceiling(rules: &ReviewRules, config: &Config) -> Option<String> {
    let own = Ceiling { max_cost: rules.max_cost, max_input_tokens: rules.max_input_tokens };
    let priced = is_priced(config);
    let set = own.limit(!priced)?;
    if (priced && own.max_cost.is_some()) || (!priced && own.max_input_tokens.is_some()) {
        return None;
    }
    let (why, unit) = match config.provider.tool() {
        Some(tool) => (format!("reviews run on the {tool} login, which has no price per call"), "input tokens"),
        None => ("reviews run on a model priced per call".to_string(), "US dollars"),
    };
    let now = config.ceiling.limit(priced).map_or("there is no ceiling now".to_string(), |l| format!("the server's applies, {l}"));
    Some(format!("This repository's ceiling of {set} holds nothing back: {why}, so {now}. Set the ceiling in {unit} to have its own."))
}

/// Why the ceilings given would not hold this review back though one was
/// asked for: dollars for a login, which has no price per call, or tokens
/// for a priced review; `None` when one does, or none was given.
pub fn ceiling_problem(config: &Config) -> Option<String> {
    let c = &config.ceiling;
    if ceiling_of(config).is_some() || (c.limit(true).is_none() && c.limit(false).is_none()) {
        return None;
    }
    Some(match config.provider.tool() {
        Some(tool) => format!("--max-cost cannot hold this review back: it runs on the {tool} login, which has no price per call. Give --max-input-tokens."),
        None => "--max-input-tokens is for a review on a login; this one is priced per call. Give --max-cost.".to_string(),
    })
}

/// The run's instructions, with the guidelines the owner stored on the
/// server in place (`config.guidelines`, read now, once), and the
/// guidelines stored for `repository`. Stored guidelines that cannot be
/// read fail the run: the built-in ones could say what the owner replaced.
fn instructions(config: &Config, repository: Option<&str>) -> Result<(Prompts, Option<String>)> {
    let stored = match &config.guidelines {
        Some(store) => store.read(repository).map_err(|e| instead("the guidelines stored on this server could not be read, so nothing was sent to a model: {}", &[&e.why()], format!("The guidelines stored on this server could not be read, so nothing was sent to a model: {e:#}")))?,
        None => guidelines::Overrides::default(),
    };
    Ok((run_prompts::load_with(&config.prompts_dir, &stored.defaults), stored.repository))
}

/// The instructions fingerprint of a run: its files' (overrides included),
/// with the repository's stored guidelines folded in when they were used.
fn instructions_fingerprint(used: &PromptsUsed, g: &GuidelinesUsed) -> PromptsUsed {
    let mut used = used.clone();
    if g.source == GuidelinesSource::RepositoryOverride {
        if let Some(t) = g.texts.first() {
            used.fingerprint = crate::platform::prompts::fingerprint_with(&used.fingerprint, "guidelines/repository_override", &t.fingerprint);
            used.overridden.push("guidelines/repository_override".into());
        }
    }
    used
}

/// What the reviewer is told for a change on `stacks` (of `repository`,
/// when it has no `.reviewer/guidelines.md` of its own), built as a review
/// builds its requests, with the stored guidelines read the same way; no
/// change is read and no model is called. The diff's block is left empty:
/// a review puts each part of the change there.
pub fn preview(config: &Config, stacks: &[crate::shared::types::Stack], repository: Option<&str>) -> Result<Preview> {
    let (prompts, stored) = instructions(config, repository)?;
    let (text, used) = guidelines::resolve_with(&prompts, None, None, stored.as_deref(), stacks, repository.is_some());
    let (system, user) = review_changes::request_with_context(&prompts, &[], &text, None, exact_fixes::wanted(config.rules.as_ref()));
    let instructions = instructions_fingerprint(&prompts.used, &used).fingerprint;
    Ok(Preview { system, user, guidelines: used, instructions })
}

/// `preview`'s answer.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Preview {
    pub system: String,
    /// The first request's user message, the diff's block empty.
    pub user: String,
    pub guidelines: GuidelinesUsed,
    /// The instructions fingerprint a review would record.
    pub instructions: String,
}

/// Everything before a model is called. `on_fetched` is called once the
/// change has been fetched, before it is split. `stored`: the guidelines
/// stored on the server for the repository.
fn prepare(req: &Request, config: &Config, prompts: &Prompts, stored: Option<&str>, host: &dyn GitHost, on_fetched: &mut dyn FnMut()) -> Result<Prepared> {
    // What the repository says about itself: its own guidelines (from the
    // base, never the head) and its manifests. None for a pasted diff.
    let mut from_repo: Option<String> = None;
    let mut found_manifests: Option<Manifests> = None;
    let mut has_repo = false;
    let mut checkout: Option<&Path> = None;
    let mut pull = None;
    let mut follow = None;
    let files_from;
    let (diff, scope) = match &req.source {
        Source::Repo { path, base, head } => {
            let fetched = fetch_diff::fetch(path, base, head.as_deref())?;
            files_from = Some(FilesFrom::Checkout(Checkout { repo: path.clone(), revision: head.clone() }));
            has_repo = true;
            checkout = Some(path.as_path());
            from_repo = git::run(path, &["show", &format!("{base}:{}", guidelines::REPO_FILE)]).ok();
            (fetched.diff, fetched.scope)
        }
        Source::Diff { text, folder } => {
            check_pasted(text)?;
            files_from = folder.clone().map(|root| FilesFrom::Folder(Folder::new(root)));
            (text.clone(), "a pasted diff".to_string())
        }
        Source::Pull { repo, number, since } => {
            // The files an earlier review left out are reviewed as the whole
            // pull request changes them, not as the commits since do.
            let from = since.as_ref().filter(|s| s.rest.is_none());
            let fetched = fetch_pull_request::fetch(host, repo, *number, guidelines::REPO_FILE, from.map(|s| s.head.as_str()))?;
            if let Some(s) = since.as_ref().filter(|s| s.rest.is_some() && s.head != fetched.head_sha) {
                return Err(ours("the pull request has new commits since {}: review those first, then the rest", &[&Named(short_sha(&s.head))]));
            }
            follow = follow_up::Pending::new(since.as_ref(), &fetched.covered, &fetched.head_sha);
            if fetched.diff.len() > fetch_diff::MAX_DIFF_BYTES {
                return Err(ours("the pull request's diff is over the {} MB this tool takes: review a smaller change", &[&(fetch_diff::MAX_DIFF_BYTES / 1_048_576)]));
            }
            has_repo = true;
            from_repo = fetched.guidelines;
            found_manifests = Some(Manifests { package_jsons: fetched.package_json.into_iter().collect(), cargo_toml: false, python: false });
            files_from = Some(FilesFrom::Pull { repo: repo.clone(), sha: fetched.head_sha.clone() });
            pull = Some(PullInfo { repo: repo.clone(), number: *number, head_sha: fetched.head_sha, html_url: fetched.pull.html_url });
            (fetched.diff, fetched.scope)
        }
    };
    on_fetched();
    let (mut files, not_plain) = split_diff::parse_whole(&diff);
    // Before anything else sees the diff: what looks like a secret goes.
    let mut secrets = scan_secrets::scan_and_redact(&mut files, 1);
    if let Some(f) = &mut follow {
        f.keep(&files);
    }
    let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
    let manifests = match (checkout, found_manifests) {
        (Some(path), _) => manifests(path, &paths),
        (None, Some(m)) => m,
        (None, None) => Manifests::default(),
    };
    let stacks = detect_stack::detect(&paths, &manifests);
    // The repository's own guidelines come from the base revision, so the
    // change under review cannot rewrite the rules it is reviewed by.
    let (guidelines, guidelines_used) = guidelines::resolve_with(prompts, req.guidelines.as_deref(), from_repo.as_deref(), stored, &stacks, has_repo);
    // The files an earlier review left out, when only those are reviewed.
    // That review looked for secrets and vulnerable packages in every file:
    // what it found elsewhere is its own, and is not found a second time.
    let rest = follow.as_ref().and_then(follow_up::Pending::rest);
    // The rest of a review adds no summary: the review it completes has it.
    let whole = rest.is_none();
    if let Some(rest) = rest {
        files.retain(|f| rest.contains(&f.path));
        secrets.retain(|s| rest.contains(&s.file));
    }
    // Read here, looked up in the run: lock files are not sent to the
    // model, so their packages are taken before batching.
    let dependencies = scan_dependencies::extract(&files);
    // After the scans above: a secret or a vulnerable package in an
    // ignored file is still reported.
    let ignore = config.rules.as_ref().map_or_else(Globs::none, |r| Globs::stored(&r.ignore_paths, globs::Kind::Path));
    let summary = (wants_summary(config) && whole).then(|| summary::Input::new(&files, &ignore, follow.as_ref().and_then(follow_up::Pending::since)));
    let facts = Facts {
        secrets: secrets.iter().map(|f| f.file.clone()).collect(),
        earlier: follow.iter().flat_map(follow_up::Pending::found_in).map(str::to_owned).collect(),
        ..Facts::default()
    };
    Ok(Prepared { scope, changed: files, ignore, facts, secrets, dependencies, guidelines, guidelines_used, pull, files: files_from, follow, summary, not_plain })
}

/// The files a review's context is read from: the ones given (the tests'
/// seam), else the request's own source, if it has one.
fn source_of<'a>(from: &'a FilesFrom, host: &'a dyn GitHost) -> Box<dyn SourceFiles + 'a> {
    match from {
        FilesFrom::Checkout(c) => Box::new(c.clone()),
        FilesFrom::Pull { repo, sha } => Box::new(HostTree::new(host, repo, sha)),
        FilesFrom::Folder(f) => Box::new(f.clone()),
    }
}

/// The context beyond the diff for every batch: the repository indexed
/// (`index_repository`), each batch's context read (`read_context`) and
/// redacted like the diff (`scan_secrets::redact_lines`). A failure to
/// index never fails the review: it goes on without context and the record
/// says why.
struct RunContext {
    index: Option<Index>,
    per_batch: Vec<Option<String>>,
    /// Each batch's pieces read and left out, as `used` adds them up.
    counts: Vec<(u32, u32)>,
    used: ContextUsed,
}

/// A batch that lost a file, with its context read again for the files that
/// stay, within the size it had: nothing is sent for a file that is not
/// reviewed. When it cannot be read again: none.
fn smaller(r: &batches::Request, files: Vec<DiffFile>, index: Option<&Index>, read: Option<&dyn SourceFiles>, chars: impl Fn(&[DiffFile], Option<&str>) -> usize) -> batches::Request {
    let (context, pieces) = match (&r.context, index, read) {
        (Some(had), Some(index), Some(read)) => batch_context(&files, index, read, had.len()),
        _ => (None, (0, 0)),
    };
    let size = budget::Size::new(chars(&files, context.as_deref()), &files);
    batches::Request { n: r.n, files, context, pieces, size }
}

/// Whether a review request of this review was sent and got no answer.
pub fn requests_failed(review: &Review) -> bool {
    stopped_by_limit(review) || review.skipped.iter().any(|s| !s.by_design && s.reason.starts_with(NO_ANSWER))
}

/// Whether the subscription's limit kept files of this review from being
/// reviewed.
pub fn stopped_by_limit(review: &Review) -> bool {
    review.limited.as_ref().is_some_and(|l| l.files > 0)
}

/// How the reason of a file whose review request failed begins.
const NO_ANSWER: &str = "the review request got no usable answer";

/// One batch's context within `budget` characters, redacted, with how many
/// pieces it has and how many were left out.
fn batch_context(batch: &[DiffFile], index: &Index, files: &dyn SourceFiles, budget: usize) -> (Option<String>, (u32, u32)) {
    let mut c = read_context::context(batch, index, files, budget);
    c.redact(|lines| {
        scan_secrets::redact_lines(lines);
    });
    let counts = (c.pieces.len() as u32, c.left_out);
    ((!c.is_empty()).then_some(c.text), counts)
}

fn read_contexts(files: &dyn SourceFiles, batches: &[Vec<DiffFile>], setting: &ContextSetting, local: bool) -> RunContext {
    let started = Instant::now();
    let memory = MemoryCache::default();
    let cache: &dyn SymbolCache = match (&setting.cache, local) {
        (Some(shared), false) => shared.as_ref(),
        _ => &memory,
    };
    match index_repository::index(files, cache, index_repository::Budget::default()) {
        Err(e) => {
            let why: String = format!("{e:#}").lines().next().unwrap_or("").chars().take(300).collect();
            log::warn("context.failed", "the repository could not be indexed, so the review goes on without context").reason(&e).say(|| format!("  the repository could not be indexed, so the review goes on without context: {why}"));
            RunContext { index: None, per_batch: vec![None; batches.len()], counts: Vec::new(), used: ContextUsed { error: Some(why), seconds: started.elapsed().as_secs_f64(), ..ContextUsed::default() } }
        }
        Ok(index) => {
            let mut used = ContextUsed { files_indexed: index.files_indexed, symbols: index.symbols, files_left_out: index.left_out, truncated_tree: index.truncated, ..ContextUsed::default() };
            let mut counts = Vec::new();
            let per_batch = batches
                .iter()
                .map(|batch| {
                    let (text, (pieces, left_out)) = batch_context(batch, &index, files, setting.budget_chars);
                    used.pieces += pieces;
                    used.left_out += left_out;
                    counts.push((pieces, left_out));
                    text
                })
                .collect();
            used.seconds = started.elapsed().as_secs_f64();
            RunContext { index: Some(index), per_batch, counts, used }
        }
    }
}

/// The context for each finding of the reviewer's second look, by its id:
/// the definition its line is in and the definitions used near it, redacted.
fn finding_contexts(findings: &[Finding], sent: &[DiffFile], index: &Index, files: &dyn SourceFiles) -> Contexts {
    let mut out = Contexts::new();
    for f in findings.iter().filter(|f| f.source == review_changes::SOURCE) {
        let mut c = read_context::for_finding(sent, &f.file, f.line, index, files, read_context::FINDING_BUDGET_CHARS);
        c.redact(|lines| {
            scan_secrets::redact_lines(lines);
        });
        if !c.is_empty() {
            out.insert(f.id.clone(), c.text);
        }
    }
    out
}

/// The context a run would use, for the estimate and the prompt preview.
fn preview_context(p: &Prepared, plan: &Plan, config: &Config, host: &dyn GitHost) -> Option<RunContext> {
    let from = p.files.as_ref().filter(|_| config.context.on)?;
    let source = source_of(from, host);
    let remembered = Remembering::new(source.as_ref());
    Some(read_contexts(&remembered, &plan.batches, &config.context, from.is_local_checkout()))
}

/// The model for these settings: the API, or a command-line agent. It
/// follows `config.provider.route()`, as the cost accounting (`settle`)
/// and the estimate do, so the transport and the accounting cannot
/// disagree.
pub fn model(config: &Config) -> Box<dyn ChatModel> {
    if let Some(m) = config.jobs.get(Job::Review).and_then(|r| chat_model_for(r, config)) {
        return m;
    }
    match config.provider.route() {
        Route::Api => Box::new(OpenAiCompatChat { base_url: config.llm_url.clone(), api_key: config.api_key.clone(), model: config.model.clone(), effort: reasoning_effort() }),
        Route::Login(flavour) => Box::new(CliChat::new(flavour, &config.cli, &config.model)),
    }
}

/// Labels the run's usage with its provider and works out its cost, both
/// from the same route the model was chosen by: priced per call on the
/// API, no cost on a login.
fn settle(usage: &mut Usage, models: Models, config: &Config) {
    let llm = models.chat;
    usage.provider = config.provider.name().to_string();
    // What each job used and where each value came from.
    for j in &config.jobs.resolved {
        // No summary was asked of a model: its job is not one of the run's.
        // Replies are never answered in a run.
        if j.job == Job::Reply || (j.job == Job::Summary && !usage.by_tool.contains_key(summary::TOOL)) {
            continue;
        }
        usage.jobs.insert(j.job.name().to_string(), j.used());
    }
    // A check or a summary on a chat model of its own is priced as its own
    // provider is.
    for (job, own, tool) in [(own_check_chat(config), models.check_chat, "check-finding"), (own_summary_chat(config), models.summary_chat, summary::TOOL)] {
        if let (Some(j), Some(own), true) = (job, own, usage.by_tool.contains_key(tool)) {
            // A provider that answered none of its calls is not asked for its
            // prices: that could hold the review up again.
            let answered = usage.by_tool.get(tool).is_some_and(|u| u.calls > 0);
            usage.price_tool(tool, job_prices(j, answered.then_some(own), config));
        }
    }
    match config.provider.route() {
        Route::Api => usage.price(prices(llm, config)),
        Route::Login(_) => usage.on_login(),
    }
    // The decision model is paid per call on any route (input tokens only).
    usage.price_classifier(config.classifier.price);
}

/// The API's prices: its model list's, else the configured ones. Only the
/// API is priced; a login is settled without prices.
fn prices(llm: &dyn ChatModel, config: &Config) -> Prices {
    match llm.token_prices() {
        Some((i, o)) => Prices { input_per_m: i, output_per_m: o, from: "provider".into() },
        None => Prices { input_per_m: config.input_price, output_per_m: config.output_price, from: "settings".into() },
    }
}

/// The prices of a job on a chat model of its own: none on a login; the
/// ones set when `llm` is not to be asked.
fn job_prices(job: &JobModel, llm: Option<&dyn ChatModel>, config: &Config) -> Prices {
    match (job.chat().map(Provider::route), llm) {
        (Some(Route::Api), Some(llm)) => prices(llm, config),
        (Some(Route::Api), None) => Prices { input_per_m: config.input_price, output_per_m: config.output_price, from: "settings".into() },
        _ => Prices { input_per_m: 0.0, output_per_m: 0.0, from: "subscription".into() },
    }
}

/// The characters of each batch's whole request.
fn request_chars(prompts: &Prompts, batches: &[Vec<DiffFile>], guidelines: &str, context: Option<&RunContext>, fixes: bool) -> Vec<usize> {
    let of = |(n, batch): (usize, &Vec<DiffFile>)| {
        let c = context.and_then(|c| c.per_batch.get(n)).and_then(|c| c.as_deref());
        let (system, user) = review_changes::request_with_context(prompts, batch, guidelines, c, fixes);
        system.len() + user.len()
    };
    batches.iter().enumerate().map(of).collect()
}

/// The files the batches hold, each once (a large one is in several).
fn unique_files(batches: &[Vec<DiffFile>]) -> std::collections::HashSet<&str> {
    batches.iter().flatten().map(|f| f.path.as_str()).collect()
}

/// What the run would cost, and which guidelines it would use, without
/// calling a model.
pub fn estimate(req: &Request, config: &Config) -> Result<(Estimate, GuidelinesUsed)> {
    estimate_with_context(req, config).map(|(e, g, _)| (e, g))
}

/// `estimate`, and the context beyond the diff it counted (the repository
/// is indexed to count it; no model is called).
pub fn estimate_with_context(req: &Request, config: &Config) -> Result<(Estimate, GuidelinesUsed, Option<ContextUsed>)> {
    let (prompts, stored) = instructions(config, repository_of(req))?;
    let host = config.github();
    let mut p = prepare(req, config, &prompts, stored.as_deref(), &host, &mut || {})?;
    // What the ceiling's own rates say, before the files are planned.
    let (chat, check, summary) = (model(config), check_chat(config).ok().flatten(), summary_chat(config));
    let models = Models { chat: chat.as_ref(), classifier: None, check_chat: check.as_deref(), summary_chat: summary.as_deref() };
    let ceiling = ceiling_of(config).map(|limit| (limit, ceiling_rates(limit, config, models, req.checks)));
    if let Some((limit, rates)) = &ceiling {
        p.fit_summary(*limit, rates, &prompts);
    }
    // Known vulnerabilities are not looked up here, so a file that adds a
    // vulnerable package may come further back than in the run.
    let (plan, ranked) = p.plan(config);
    let context = preview_context(&p, &plan, config, &host);
    let chars = request_chars(&prompts, &plan.batches, &p.guidelines, context.as_ref(), exact_fixes::wanted(config.rules.as_ref()));
    let decision = checker(config) == Checker::Decision;
    let fixes = exact_fixes::wanted(config.rules.as_ref());
    let mut e = match config.provider.route() {
        Route::Api => {
            let price = prices(model(config).as_ref(), config);
            estimate::estimate_with(&chars, req.checks, (price.input_per_m, price.output_per_m), decision.then_some(config.classifier.price), fixes)
        }
        Route::Login(_) => {
            // The chat calls have no per-call price, so every dollar field
            // is 0; the decision model's checks are billed per call even
            // then, and keep their figure in `checks_billed_usd`.
            let mut e = estimate::estimate_with(&chars, req.checks, (0.0, 0.0), decision.then_some(config.classifier.price), fixes);
            (e.review_usd, e.checks_usd, e.total_usd, e.up_to_usd) = (0.0, 0.0, 0.0, 0.0);
            e.priced = false;
            e.no_price = Some(format!("Runs on the {} login: no per-call price.", config.provider.tool().unwrap_or("command-line agent's")));
            e
        }
    };
    let summary_chars = p.summary.as_ref().and_then(|s| s.request_chars(&prompts)).filter(|_| summary_problem(config).is_none());
    if let Some(chars) = summary_chars {
        // At its own prices; `None`: on a login, nothing billed.
        let priced = match (own_summary_chat(config), summary_chat(config)) {
            (Some(job), Some(own)) => Some(job_prices(job, Some(own.as_ref()), config)).filter(|p| p.from != "subscription"),
            _ => matches!(config.provider.route(), Route::Api).then(|| prices(model(config).as_ref(), config)),
        };
        e.add_summary(chars, priced.map(|p| (p.input_per_m, p.output_per_m)));
    }
    if let Some((limit, rates)) = ceiling {
        let sizes: Vec<budget::Size> = chars.iter().zip(&plan.batches).map(|(c, b)| budget::Size::new(*c, b)).collect();
        let f = budget::forecast(limit, &rates, &plan.batches, &sizes, summary_chars.map_or(0.0, |c| rates.one_summary(c)));
        let last = ranked.into_iter().filter(|r| f.left_out.contains(&r.file)).collect();
        e.ceiling = Some(CeilingEstimate::new(limit, f.outcome, (f.expected, f.most), unique_files(&plan.batches).len(), last));
    }
    Ok((e, p.guidelines_used, context.map(|c| c.used)))
}

/// The first review request exactly as the run would send it. No model is
/// called and no key is needed.
pub fn show_prompt(req: &Request, config: &Config) -> Result<String> {
    show_prompt_with(req, config, &config.github())
}

/// `show_prompt` with the git host given (the seam the tests use).
pub fn show_prompt_with(req: &Request, config: &Config, host: &dyn GitHost) -> Result<String> {
    let (prompts, stored) = instructions(config, repository_of(req))?;
    let mut p = prepare(req, config, &prompts, stored.as_deref(), host, &mut || {})?;
    let (plan, _) = p.plan(config);
    let summary = p.summary.as_ref().and_then(|s| s.request(&prompts)).map(|(system, user)| format!("\n--- summary: system ---\n{system}\n\n--- summary: user ---\n{user}\n")).unwrap_or_default();
    let Some(first) = plan.batches.first() else { return Ok(format!("No review request would be sent: the diff holds no reviewable changes.\n{summary}")) };
    let context = preview_context(&p, &plan, config, host);
    let c = context.as_ref().and_then(|c| c.per_batch[0].as_deref());
    let (system, user) = review_changes::request_with_context(&prompts, first, &p.guidelines, c, exact_fixes::wanted(config.rules.as_ref()));
    let said = context.map(|c| format!(" {}", c.used.line())).unwrap_or_default();
    let fingerprint = instructions_fingerprint(&prompts.used, &p.guidelines_used).fingerprint;
    Ok(format!("Request 1 of {} (instructions {fingerprint}).{said}\n\n--- system ---\n{system}\n\n--- user ---\n{user}\n{summary}", plan.batches.len()))
}

/// A whole review with the model these settings name.
pub fn run(req: &Request, config: &Config, on_stage: &mut dyn FnMut(Stage), on_progress: &(dyn Fn(Progress) + Sync)) -> Result<RunResult, RunFailure> {
    run_with(req, config, model(config).as_ref(), on_stage, on_progress)
}

/// A whole review with the model given (the seam the tests use); a pull
/// request is fetched from GitHub as the settings name it.
pub fn run_with(
    req: &Request,
    config: &Config,
    llm: &dyn ChatModel,
    on_stage: &mut dyn FnMut(Stage),
    on_progress: &(dyn Fn(Progress) + Sync),
) -> Result<RunResult, RunFailure> {
    run_with_host(req, config, llm, &config.github(), on_stage, on_progress)
}

/// A whole review with the chat model and the git host given; the checks
/// use the decision model these settings name, if any (`checker`), and the
/// sources of known vulnerabilities are the settings' (`config.vuln_sources`).
pub fn run_with_host(
    req: &Request,
    config: &Config,
    llm: &dyn ChatModel,
    host: &dyn GitHost,
    on_stage: &mut dyn FnMut(Stage),
    on_progress: &(dyn Fn(Progress) + Sync),
) -> Result<RunResult, RunFailure> {
    let (decision, check) = match classifier(config).and_then(|d| Ok((d, check_chat(config)?))) {
        Ok(d) => d,
        Err(e) => return Err(RunFailure { error: format!("{e:#}"), why: e.why(), usage: Box::new(Usage::new(&config.model)), prompts: Box::new(PromptsUsed::default()) }),
    };
    run_with_models(req, config, Models { chat: llm, classifier: decision.as_deref(), check_chat: check.as_deref(), summary_chat: summary_chat(config).as_deref() }, host, on_stage, on_progress)
}

/// The sources of known vulnerabilities these settings name, or the run's
/// failure (an unknown name).
fn sources_of(config: &Config) -> Result<Vec<Box<dyn VulnSource>>, RunFailure> {
    vulns::build_sources(&config.vuln_sources, &config.osv_url, &config.kev_url)
        .map_err(|e| RunFailure { error: format!("{e:#}"), why: e.why(), usage: Box::new(Usage::new(&config.model)), prompts: Box::new(PromptsUsed::default()) })
}

/// A whole review with the models and the git host given; the sources of
/// known vulnerabilities are the settings'.
pub fn run_with_models(
    req: &Request,
    config: &Config,
    models: Models,
    host: &dyn GitHost,
    on_stage: &mut dyn FnMut(Stage),
    on_progress: &(dyn Fn(Progress) + Sync),
) -> Result<RunResult, RunFailure> {
    let built = sources_of(config)?;
    let sources: Vec<&dyn VulnSource> = built.iter().map(|s| s.as_ref()).collect();
    run_with_models_and_sources(req, config, models, host, &sources, on_stage, on_progress)
}

/// A whole review with the chat model, the git host and the sources of
/// known vulnerabilities given; the checks use the decision model these
/// settings name, if any.
pub fn run_with_sources(
    req: &Request,
    config: &Config,
    llm: &dyn ChatModel,
    host: &dyn GitHost,
    sources: &[&dyn VulnSource],
    on_stage: &mut dyn FnMut(Stage),
    on_progress: &(dyn Fn(Progress) + Sync),
) -> Result<RunResult, RunFailure> {
    let (decision, check) = match classifier(config).and_then(|d| Ok((d, check_chat(config)?))) {
        Ok(d) => d,
        Err(e) => return Err(RunFailure { error: format!("{e:#}"), why: e.why(), usage: Box::new(Usage::new(&config.model)), prompts: Box::new(PromptsUsed::default()) }),
    };
    run_with_models_and_sources(req, config, Models { chat: llm, classifier: decision.as_deref(), check_chat: check.as_deref(), summary_chat: summary_chat(config).as_deref() }, host, sources, on_stage, on_progress)
}

/// A whole review with the models, the git host and the sources of known
/// vulnerabilities given; the context's files are the request's own.
#[allow(clippy::too_many_arguments)]
pub fn run_with_models_and_sources(
    req: &Request,
    config: &Config,
    models: Models,
    host: &dyn GitHost,
    sources: &[&dyn VulnSource],
    on_stage: &mut dyn FnMut(Stage),
    on_progress: &(dyn Fn(Progress) + Sync),
) -> Result<RunResult, RunFailure> {
    run_with_files(req, config, models, host, sources, None, on_stage, on_progress)
}

/// A whole review with everything given: the models, the git host, the
/// sources of known vulnerabilities, and the files the context beyond the
/// diff is read from (`None`: the request's own, if it has any). The seam
/// that composes the others.
#[allow(clippy::too_many_arguments)]
pub fn run_with_files(
    req: &Request,
    config: &Config,
    models: Models,
    host: &dyn GitHost,
    sources: &[&dyn VulnSource],
    files: Option<&dyn SourceFiles>,
    on_stage: &mut dyn FnMut(Stage),
    on_progress: &(dyn Fn(Progress) + Sync),
) -> Result<RunResult, RunFailure> {
    let started = Instant::now();
    let (prompts, stored) = match instructions(config, repository_of(req)) {
        Ok(read) => read,
        Err(e) => return Err(RunFailure { error: format!("{e:#}"), why: e.why(), usage: Box::new(Usage::new(&config.model)), prompts: Box::new(PromptsUsed::default()) }),
    };
    for problem in &prompts.used.problems {
        log::warn("instructions.problem", "an instruction file could not be used as it is").reason(problem).say(|| format!("Instructions: {problem}"));
    }
    let mut usage = Usage::new(&config.model);
    // The guidelines chosen, once they are: a run that fails after that
    // records the fingerprint of what it was told, as a finished one does.
    let mut chosen: Option<GuidelinesUsed> = None;
    // With a ceiling every call goes through the one running total.
    let total = ceiling_of(config).map(|limit| budget::Budget::new(limit, ceiling_rates(limit, config, models, req.checks)));
    // And none is asked any more once its login's limit is reached.
    let met = at_limit::Met::default();
    let own = met.watch(models.chat, models.check_chat.unwrap_or(models.chat), models.summary_chat.unwrap_or(models.chat));
    let watched = Models { chat: own.review(), classifier: models.classifier, check_chat: Some(own.check()), summary_chat: Some(own.summary()) };
    let metered = total.as_ref().map(|b| budget::Metered::new(b, watched.chat, watched.check_chat, watched.summary_chat, watched.classifier));
    let asked = metered.as_ref().map_or(watched, |m| Models { chat: m.review(), classifier: m.classifier(), check_chat: Some(m.check()), summary_chat: Some(m.summary()) });
    let result = stages(req, config, asked, metered.as_ref(), &own, host, sources, files, &prompts, stored.as_deref(), &mut chosen, &mut usage, on_stage, on_progress);
    usage.run_secs = started.elapsed().as_secs_f64();
    settle(&mut usage, models, config);
    match result {
        Ok((review, pull)) => Ok(RunResult { prompts: instructions_fingerprint(&prompts.used, &review.guidelines), review, usage, pull }),
        Err(e) => {
            let used = match &chosen {
                Some(g) => instructions_fingerprint(&prompts.used, g),
                None => prompts.used,
            };
            Err(RunFailure { error: format!("{e:#}"), why: e.why(), usage: Box::new(usage), prompts: Box::new(used) })
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn stages(
    req: &Request,
    config: &Config,
    models: Models,
    metered: Option<&budget::Metered>,
    own: &at_limit::Watched,
    host: &dyn GitHost,
    sources: &[&dyn VulnSource],
    given_files: Option<&dyn SourceFiles>,
    prompts: &Prompts,
    stored: Option<&str>,
    chosen: &mut Option<GuidelinesUsed>,
    usage: &mut Usage,
    on_stage: &mut dyn FnMut(Stage),
    on_progress: &(dyn Fn(Progress) + Sync),
) -> Result<(Review, Option<PullInfo>)> {
    let mut clock = Instant::now();
    // Fetching lasts until the change is in hand, so a fetch that fails
    // fails in `fetching`; splitting starts only after.
    on_stage(Stage::Fetching);
    let mut fetched = || {
        usage.stages.insert(Stage::Fetching.name().to_string(), clock.elapsed().as_secs_f64());
        clock = Instant::now();
        on_stage(Stage::Splitting);
    };
    let mut prepared = prepare(req, config, prompts, stored, host, &mut fetched).context(Told::ours("reading the change", &[]))?;
    *chosen = Some(prepared.guidelines_used.clone());
    on_progress(Progress::Guidelines(prepared.guidelines_used.clone()));
    usage.stages.insert(Stage::Splitting.name().to_string(), clock.elapsed().as_secs_f64());

    // The summary of the change is written beside the review, from here on.
    let budget = metered.map(|m| m.budget);
    if let Some(b) = budget {
        prepared.fit_summary(b.limit, &b.rates, prompts);
    }
    let input = prepared.summary.take();
    // Its room is held before a review request may take it.
    if let (Some(m), Some(chars), None) = (metered, input.as_ref().and_then(|i| i.request_chars(prompts)), summary_problem(config)) {
        m.expect_summary(chars);
    }
    std::thread::scope(|s| {
        let mut summary = input.map(|i| summary::Running::start(s, i, summary_problem(config), models.summary_chat.unwrap_or(models.chat), prompts));
        let review = review_prepared(req, config, models, metered, own, host, sources, given_files, prompts, prepared, &mut summary, usage, on_stage, on_progress);
        // A review that failed part-way is reported at once: the summary is
        // given up, and what it used, if it was done, is counted.
        if let Some(running) = summary {
            running.finish(Duration::ZERO, usage);
        }
        review
    })
}

/// The review of a prepared change: every stage after splitting. `summary`
/// is taken once the rest is done.
#[allow(clippy::too_many_arguments)]
fn review_prepared<'s>(
    req: &Request,
    config: &Config,
    models: Models,
    metered: Option<&budget::Metered>,
    own: &at_limit::Watched,
    host: &dyn GitHost,
    sources: &[&dyn VulnSource],
    given_files: Option<&dyn SourceFiles>,
    prompts: &Prompts,
    mut prepared: Prepared,
    summary: &mut Option<summary::Running<'s>>,
    usage: &mut Usage,
    on_stage: &mut dyn FnMut(Stage),
    on_progress: &(dyn Fn(Progress) + Sync),
) -> Result<(Review, Option<PullInfo>)> {
    let llm = models.chat;
    let budget = metered.map(|m| m.budget);
    let mut clock = Instant::now();
    let mut lap = |usage: &mut Usage, stage: &str| {
        *usage.stages.entry(stage.to_string()).or_default() += clock.elapsed().as_secs_f64();
        clock = Instant::now();
    };
    let mut findings = std::mem::take(&mut prepared.secrets);
    // What could not be looked up, then (`plan`) what is not sent.
    let mut skipped: Vec<Skipped> = Vec::new();
    // Known vulnerabilities in the packages the change adds: no model, and
    // never sent to the second look. A source that cannot be reached makes
    // the review incomplete rather than clean.
    let scan_dependencies::Extracted { found: dependencies, unclear } = std::mem::take(&mut prepared.dependencies);
    let mut files: Vec<&str> = Vec::new();
    for d in &dependencies {
        if !files.contains(&d.file.as_str()) {
            files.push(&d.file);
        }
    }
    let not_checked = |why: &str, skipped: &mut Vec<Skipped>| {
        for file in &files {
            skipped.push(Skipped { file: file.to_string(), reason: format!("known vulnerabilities could not be checked: {why}"), by_design: false });
        }
    };
    if let Some(why) = &config.vuln_sources_unreadable {
        not_checked(why, &mut skipped);
    } else if !sources.is_empty() {
        // What the diff cannot tell: said, not a failure.
        for (file, n) in &unclear {
            let (them, are) = if *n == 1 { ("1 package", "it comes") } else { (&*format!("{n} packages"), "they come") };
            let reason = format!("{them} added or updated here could not be looked up for known vulnerabilities: the diff does not show where {are} from (no source line), so it cannot tell whether {} crates.io", if *n == 1 { "it is from" } else { "they are from" });
            skipped.push(Skipped { file: file.clone(), reason, by_design: true });
        }
        if !dependencies.is_empty() {
            on_stage(Stage::Dependencies);
            let scanned = scan_dependencies::scan(&dependencies, sources);
            findings.extend(scanned.findings);
            for why in &scanned.unreachable {
                not_checked(why, &mut skipped);
            }
            for (file, reason) in scanned.unchecked {
                skipped.push(Skipped { file, reason, by_design: false });
            }
            lap(usage, Stage::Dependencies.name());
        }
    }

    prepared.facts.vulnerable = findings.iter().filter(|f| f.source == DEPENDENCY_SOURCE).map(|f| f.file.clone()).collect();
    let (mut plan, ranked) = prepared.plan(config);
    let Prepared { scope, guidelines, guidelines_used, pull, files: files_from, follow, not_plain, .. } = prepared;
    skipped.splice(0..0, std::mem::take(&mut plan.skipped));

    // The context beyond the diff: the repository indexed, each batch's
    // unchanged code read and redacted. Never a reason for the review to fail.
    let owned_files = match (given_files, &files_from) {
        (None, Some(from)) => Some(source_of(from, host)),
        _ => None,
    };
    let source: Option<&dyn SourceFiles> = given_files.or(owned_files.as_deref());
    let remembered = source.map(Remembering::new);
    let local = files_from.as_ref().is_some_and(FilesFrom::is_local_checkout);
    let mut context = match (&remembered, config.context.on && !plan.batches.is_empty()) {
        (Some(files), true) => {
            on_stage(Stage::Indexing);
            let c = read_contexts(files, &plan.batches, &config.context, local);
            lap(usage, Stage::Indexing.name());
            Some(c)
        }
        _ => None,
    };

    let all_files = unique_files(&plan.batches).len();
    let total = plan.batches.len();
    let ask_fixes = exact_fixes::wanted(config.rules.as_ref());
    let chars_of = |files: &[DiffFile], context: Option<&str>| {
        let (system, user) = review_changes::request_with_context(prompts, files, &guidelines, context, ask_fixes);
        system.len() + user.len()
    };
    let mut own_context = context.as_mut().map(|c| std::mem::take(&mut c.per_batch).into_iter().zip(std::mem::take(&mut c.counts)).collect::<Vec<_>>()).unwrap_or_default().into_iter();
    let requests = std::mem::take(&mut plan.batches)
        .into_iter()
        .enumerate()
        .map(|(n, files)| {
            let (context, pieces) = own_context.next().unwrap_or_default();
            // Only a ceiling asks how large it is.
            let size = budget.map(|_| budget::Size::new(chars_of(&files, context.as_deref()), &files)).unwrap_or_default();
            batches::Request { n, files, context, pieces, size }
        })
        .collect();
    let mut queue = batches::Queue::new(requests);
    let index = context.as_ref().and_then(|c| c.index.as_ref());
    let read = remembered.as_ref().map(|r| r as &dyn SourceFiles);
    let make_smaller = |r: &batches::Request, files: Vec<DiffFile>| smaller(r, files, index, read, chars_of);
    let ask = |llm: &dyn ChatModel, r: &batches::Request, used: &mut ChatUsage| review_changes::review_with_context(llm, prompts, &r.files, &guidelines, r.context.as_deref(), ask_fixes, 0, used);

    let mut dropped = 0;
    let (mut requested, mut answered, mut done) = (0, 0, 0);
    let mut sent: Vec<DiffFile> = Vec::new();
    let mut fixes = Vec::new();
    let mut pieces = (0, 0);
    let mut waited_for_summary = false;
    let mut at_limit: Vec<String> = Vec::new();
    // Once, unless a ceiling lets more in after the findings so far were
    // checked for less than was kept for it.
    loop {
        on_stage(Stage::Reviewing);
        let mut proposed = exact_fixes::Proposed::new();
        let new_from = findings.len();
        // What the summary held may be more than it used: that is worth
        // waiting for, not for long, and once.
        let mut wait = || {
            let Some(running) = summary.as_ref().filter(|r| !waited_for_summary && !r.is_finished()) else {
                return !std::mem::replace(&mut waited_for_summary, true);
            };
            waited_for_summary = true;
            let since = Instant::now();
            while !running.is_finished() && since.elapsed() < summary::WAIT {
                std::thread::sleep(Duration::from_millis(50));
            }
            true
        };
        let results = batches::send(&mut queue, metered, llm, &ask, &make_smaller, &mut wait, &mut || {
            done += 1;
            on_progress(Progress::Batch { done, total });
        });
        for batches::Done { request, result, used } in results {
            requested += 1;
            usage.tool("review-changes").add(&used);
            pieces = (pieces.0 + request.pieces.0, pieces.1 + request.pieces.1);
            match result {
                Ok(reviewed) => {
                    if ask_fixes {
                        let from = findings.len();
                        proposed.extend(reviewed.fixes.into_iter().map(|(n, fix)| (from + n, fix)));
                    }
                    findings.extend(reviewed.findings);
                    dropped += reviewed.dropped;
                    answered += 1;
                }
                Err(e) if limit_reached(&e).is_some() => at_limit.extend(request.files.iter().map(|f| f.path.clone())),
                // Its first answer was no use, and asking again did not fit.
                Err(e) if budget::refused(&e) => {}
                Err(e) => {
                    log::warn("model.batch_failed", "a batch could not be reviewed").word("job", "review").reason(&e).say(|| format!("  a batch could not be reviewed: {e:#}"));
                    let cause: String = format!("{e:#}").lines().next().unwrap_or("").chars().take(160).collect();
                    let reason = format!("{NO_ANSWER} ({cause})");
                    skipped.extend(request.files.iter().map(|f| Skipped { file: f.path.clone(), reason: reason.clone(), by_design: false }));
                }
            }
            sent.extend(request.files);
        }
        if let Some(limit) = &queue.stopped {
            log::warn("review.stopped_at_limit", "the subscription's limit is reached: the rest of the review is not sent").say(|| format!("  {} is reached: the rest of the review is not sent", the_limit(limit.window.as_deref())));
        }
        if queue.stopped.is_some() {
            at_limit.extend(queue.unsent());
        }
        for (n, f) in findings.iter_mut().enumerate() {
            f.id = format!("f-{}", n + 1);
        }
        lap(usage, Stage::Reviewing.name());

        // Which exact fixes may be offered: code decides, before the second look.
        let judged = exact_fixes::judge(proposed, &findings, &sent, &not_plain);
        if let Some(b) = budget {
            b.checking();
        }
        if req.checks && findings[new_from..].iter().any(|f| f.source == review_changes::SOURCE) {
            on_stage(Stage::Checking);
            let mut used = CheckUsage::default();
            let with = match models.classifier {
                Some(c) => CheckWith::Decision(c),
                None => CheckWith::Chat(models.check_chat.unwrap_or(llm)),
            };
            // The lines matter only to the decision model: a chat check never
            // reads them, so lines it could not use never stop it.
            let (decision, lines_from) = match with {
                CheckWith::Decision(_) => decision_settings(config, prompts)?,
                CheckWith::Chat(_) => (check_finding::settings(prompts), LinesSource::File),
            };
            let new = &mut findings[new_from..];
            let contexts = match (index, read) {
                (Some(index), Some(files)) => finding_contexts(new, &sent, index, files),
                _ => Contexts::new(),
            };
            check_finding::check_all_beside(with, prompts, &decision, new, &sent, review_changes::SOURCE, &contexts, &exact_fixes::for_the_check(&judged), &mut used, &|done, total| on_progress(Progress::Check { done, total }));
            match with {
                CheckWith::Decision(_) => {
                    usage.classifier_model = config.classifier.model.clone();
                    usage.decision_lines = Some(LinesUsed { confirm_at: decision.confirm_at, reject_at: decision.reject_at, source: lines_from });
                    usage.classifier_tool("check-finding").add(&used.decision);
                }
                CheckWith::Chat(_) => usage.tool("check-finding").add(&used.chat),
            }
            lap(usage, Stage::Checking.name());
        }
        fixes.extend(judged);
        if queue.is_empty() {
            break;
        }
    }
    let (left_out, stopped) = (queue.left_out, queue.stopped);
    at_limit.retain(|f| !left_out.contains(f));
    at_limit.sort();
    at_limit.dedup();
    // Which limit, for whoever reads the review, and what was not done for it.
    // A file whose other part failed for another reason is listed for that.
    at_limit.retain(|f| !skipped.iter().any(|s| !s.by_design && s.file == *f && s.reason.starts_with(NO_ANSWER)));
    let looks = own.not_checked();
    let not_looked = looks.as_ref().map_or(0, |(n, _)| *n);
    let limited = stopped.filter(|_| !at_limit.is_empty()).or(looks.map(|(_, l)| l)).map(|l| LimitStop { window: l.window, until: l.until, files: at_limit.len() as u32, unchecked: not_looked });
    if let Some(l) = &limited {
        skipped.extend(at_limit.into_iter().map(|file| Skipped { file, reason: l.why(), by_design: false }));
    }
    if let Some(c) = &mut context {
        (c.used.pieces, c.used.left_out) = pieces;
    }
    exact_fixes::only_confirmed(&mut fixes, &findings);

    let unchecked = budget.map_or(0, budget::Budget::checks_refused);

    // A follow-up: which findings were reported before, which earlier lines changed.
    let follow_up = follow.map(|f| f.finish(&findings));
    // What the repository's team turned down before: the same kind is held
    // back. Only for a pull request (a pasted diff, a checkout and an
    // evaluation case name no repository), never a reason to fail.
    let learnings = match (&config.learnings, repository_of(req)) {
        (Some(store), Some(repository)) => {
            let new: Vec<Finding> = findings.iter().filter(|f| !follow_up.as_ref().is_some_and(|u| u.already(&f.id))).cloned().collect();
            let mut used = ClassifierUsage::default();
            let mut asked = false;
            let applied = compare_with_learnings(store.as_ref(), repository, new, models.classifier, prompts, &mut used, &mut || {
                asked = true;
                on_stage(Stage::Learnings);
            });
            if asked {
                usage.classifier_model = config.classifier.model.clone();
                usage.classifier_tool("match-learnings").add(&used);
                lap(usage, Stage::Learnings.name());
            }
            applied
        }
        _ => None,
    };

    // Only what is left of it is waited for, and not for long; a review
    // whose every request failed does not wait. It never fails the review.
    let change_summary = summary.take().map(|running| {
        let limit = if requested > 0 && answered == 0 { Duration::ZERO } else { summary::WAIT };
        let waited = !running.is_finished() && !limit.is_zero();
        if waited {
            on_stage(Stage::Summary);
        }
        let done = running.finish(limit, usage);
        if waited {
            lap(usage, Stage::Summary.name());
        }
        done
    });

    on_stage(Stage::Reporting);
    let failed: Vec<&str> = skipped.iter().filter(|s| !s.by_design).map(|s| s.file.as_str()).collect();
    let mut files_reviewed: Vec<String> = Vec::new();
    for f in &sent {
        if !files_reviewed.contains(&f.path) && !failed.contains(&f.path.as_str()) && !left_out.contains(&f.path) {
            files_reviewed.push(f.path.clone());
        }
    }
    // Something that should have been looked at and was not (a batch, a
    // source of known vulnerabilities) makes it incomplete, even when no
    // batch was sent.
    let status = if !failed.is_empty() || !left_out.is_empty() {
        Status::Incomplete
    } else if total == 0 {
        Status::NothingToReview
    } else {
        Status::Complete
    };
    let cut = budget.filter(|_| !left_out.is_empty() || unchecked > 0).map(|b| {
        let (left, rest): (Vec<RankedFile>, Vec<RankedFile>) = ranked.into_iter().partition(|r| left_out.contains(&r.file));
        let taken: Vec<RankedFile> = rest.into_iter().filter(|r| files_reviewed.contains(&r.file)).collect();
        Cut { limit: b.limit, used: b.used(), estimated: b.estimated(), files: all_files as u32, reviewed: taken.len() as u32, taken, left_out: left, unchecked }
    });
    // What the repository's rules and learnings keep out of the post, worked
    // out once here.
    let held_back = post_review::hold_back(&findings, follow_up.as_ref(), config.rules.as_ref(), learnings.as_ref());
    let review = Review {
        status,
        scope,
        files_reviewed,
        findings,
        skipped,
        dropped,
        checked: req.checks,
        guidelines: guidelines_used,
        context: context.map(|c| c.used),
        follow_up,
        learnings,
        rules: config.rules.clone(),
        held_back,
        change_summary,
        cut,
        limited,
        exact_fixes: fixes,
    };
    Ok((review, pull))
}

/// A text with what looks like a secret taken out, as in the diff.
fn redacted(text: &str) -> String {
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    scan_secrets::redact_lines(&mut lines);
    lines.join("\n")
}

/// The findings compared with the repository's learnings, both redacted
/// first (`match_learnings`); `None` when there was nothing to compare.
/// Learnings that cannot be read hold nothing back, and the review says so.
fn compare_with_learnings(store: &dyn learnings::Store, repository: &str, mut findings: Vec<Finding>, model: Option<&dyn Classifier>, prompts: &Prompts, used: &mut ClassifierUsage, on_ask: &mut dyn FnMut()) -> Option<LearningsApplied> {
    findings.retain(match_learnings::eligible);
    if findings.is_empty() {
        return None;
    }
    let known = match store.read(repository) {
        Ok(known) if known.is_empty() => return None,
        Ok(known) => known,
        Err(e) => {
            // The details stay in the server's own log: the review may be posted.
            log::error("learnings.read_failed", "the repository's learnings could not be read").reason(&e).say(|| format!("  the repository's learnings could not be read: {e:#}"));
            return Some(LearningsApplied { error: Some("the server's database gave no answer".into()), ..Default::default() });
        }
    };
    for f in &mut findings {
        (f.title, f.comment) = (redacted(&f.title), redacted(&f.comment));
    }
    let known: Vec<Learning> = known.into_iter().map(|l| Learning { title: redacted(&l.title), comment: redacted(&l.comment), reason: redacted(&l.reason), ..l }).collect();
    Some(match_learnings::compare_all(model, prompts, &findings, &known, used, on_ask))
}

/// A finished review as Markdown (`report::markdown`), with the second
/// look's lines said under the guidelines when the decision model checked.
pub fn report_markdown(review: &Review, usage: Option<&Usage>) -> String {
    let md = crate::tools::report::markdown(review);
    // The models each job used, then the second look's lines, each a
    // paragraph after the guidelines' line.
    let md = match usage.and_then(models_used) {
        Some(line) => after_guidelines(&md, &line),
        None => md,
    };
    match usage.and_then(second_look) {
        Some(line) => after_guidelines(&md, &line),
        None => md,
    }
}

/// The models a run's jobs used, one line, in job order (`Job::ALL`, then
/// any other recorded name): "review: api m (effort low) · check: decision
/// d at api.novita.ai". What tells one combination from another; `None` for
/// usage stored before they were recorded.
pub fn usage_combination(usage: &Usage) -> Option<String> {
    if usage.jobs.is_empty() {
        return None;
    }
    let known: Vec<&str> = Job::ALL.iter().map(|j| j.name()).collect();
    let mut names: Vec<&str> = known.iter().copied().filter(|n| usage.jobs.contains_key(*n)).collect();
    names.extend(usage.jobs.keys().map(String::as_str).filter(|n| !known.contains(n)));
    Some(names.iter().map(|n| format!("{n}: {}", usage.jobs[*n].line())).collect::<Vec<_>>().join(" · "))
}

/// The jobs that ran on a chat model of their own, billed per call, each
/// with its cost: "the second look's own chat model: $0.01000".
pub fn billed_apart(usage: &Usage, decimals: usize) -> Vec<String> {
    [("check-finding", "the second look's"), (summary::TOOL, "the summary's")]
        .into_iter()
        .filter(|(tool, _)| usage.tool_prices.get(*tool).is_some_and(|p| p.from != "subscription"))
        .filter_map(|(tool, whose)| Some(format!("{whose} own chat model: ${:.decimals$}", usage.billed_for(tool)?)))
        .collect()
}

/// The summary's part of an estimate in a sentence; `None` when none was
/// asked for (`asked`, or a repository's rules).
pub fn summary_estimate(e: &Estimate, asked: bool) -> Option<String> {
    let Some(s) = &e.summary else {
        return asked.then(|| "Summary of the change: no model would be asked (nothing to show it, or its model cannot be used).".to_string());
    };
    let billed = match (s.billed_usd, e.priced) {
        (Some(usd), true) => format!("${usd:.5}, in the figures above"),
        (Some(usd), false) => format!("billed per call: about ${usd:.5}"),
        (None, _) => "on a login: no per-call price".to_string(),
    };
    Some(format!("Summary of the change: one more request, about {} input tokens ({billed}).", s.input_tokens))
}

/// `usage_combination` of the jobs that make and check findings: what
/// reviews are compared by. A summary of the change bears on none.
pub(crate) fn finding_models(usage: &Usage) -> Option<String> {
    let mut u = usage.clone();
    u.jobs.remove(Job::Summary.name());
    usage_combination(&u)
}

/// The models each job used and where each value came from, in words:
/// "Models: review: api m (effort low) at api.novita.ai (all default);
/// check: decision d at api.novita.ai (provider: environment, model:
/// default, effort: default, base url: saved)". None for usage stored
/// before they were recorded.
pub fn models_used(usage: &Usage) -> Option<String> {
    if usage.jobs.is_empty() {
        return None;
    }
    let word = |f: &str| match f {
        "env" => "environment",
        "saved" => "saved",
        "default" => "default",
        _ => "unknown",
    };
    let mut parts = Vec::new();
    let known: Vec<&str> = Job::ALL.iter().map(|j| j.name()).collect();
    let others = usage.jobs.keys().map(String::as_str).filter(|n| !known.contains(n));
    for job in known.iter().copied().chain(others) {
        let Some(u) = usage.jobs.get(job) else { continue };
        let froms: Vec<&str> = u.from.values().map(String::as_str).collect();
        let from = match froms.first() {
            None => "where from not recorded".to_string(),
            Some(first) if froms.iter().all(|f| f == first) => format!("all {}", word(first)),
            Some(_) => {
                ["provider", "model", "effort", "base_url"].iter().filter_map(|k| u.from.get(*k).map(|f| format!("{}: {}", k.replace('_', " "), word(f)))).collect::<Vec<_>>().join(", ")
            }
        };
        let asked = u.asked.as_deref().map(|a| format!(", asked as {a}")).unwrap_or_default();
        parts.push(format!("{job}: {} ({from}{asked})", u.line()));
    }
    Some(format!("Models: {}", parts.join("; ")))
}

/// `md` with `line.` as a paragraph of its own after its guidelines' line.
fn after_guidelines(md: &str, line: &str) -> String {
    // As a paragraph of its own right after the line that starts with
    // "Guidelines: " (wherever it is, the first line included); at the end
    // when there is none.
    let start = if md.starts_with("Guidelines: ") { Some(0) } else { md.find("\nGuidelines: ").map(|g| g + 1) };
    let at = start.and_then(|g| md[g..].find('\n').map(|n| g + n + 1)).unwrap_or(md.len());
    let lead = if at == md.len() && !md.ends_with('\n') { "\n\n" } else { "\n" };
    format!("{}{lead}{line}.\n{}", &md[..at], &md[at..])
}

/// The words a finished review would be posted to its pull request with
/// (a summary and one comment per finding not rejected). Nothing is sent.
pub fn draft(review: &Review) -> Draft {
    post_review::draft(review)
}

/// Posts a finished review to its pull request, as drafted or as a person
/// edited the draft: one review that only comments, against the commit
/// that was reviewed. `run` never posts; the caller decides.
pub fn post(draft: &Draft, pull: &PullInfo, config: &Config) -> Result<Posted> {
    post_with(draft, pull, &config.github())
}

/// `post` with the git host given (the seam the tests use).
pub fn post_with(draft: &Draft, pull: &PullInfo, host: &dyn GitHost) -> Result<Posted> {
    post_review::send(host, &pull.repo, pull.number, &pull.head_sha, draft)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::ceiling::Outcome;
    use crate::platform::provider::ChatReply;
    use crate::platform::usage::TokenUsage;
    use crate::shared::types::{CheckedBy, GuidelinesSource, Severity, Verdict};
    use crate::tools::estimate::decision_check_input_tokens;
    use std::sync::Mutex;

    const DIFF: &str = "diff --git a/app/page.tsx b/app/page.tsx
--- a/app/page.tsx
+++ b/app/page.tsx
@@ -1,2 +1,4 @@
 export default function Page() {
+  const key = \"AKIAIOSFODNN7ABCDEFG\";
+  return <div dangerouslySetInnerHTML={{__html: q}} />;
 }
diff --git a/package-lock.json b/package-lock.json
--- a/package-lock.json
+++ b/package-lock.json
@@ -1 +1 @@
-a
+b
";

    pub(crate) fn config() -> Config {
        Config { provider: Provider::Api, cli: CliSettings::default(), llm_url: String::new(), api_key: String::new(), model: "test".into(), input_price: 1.0, output_price: 2.0, prompts_dir: "/nonexistent/prompts".into(), batch_chars: 24_000, github_api_url: "http://127.0.0.1:9".into(), github_token: None, classifier: ClassifierConfig::default(), vuln_sources: vec![], osv_url: "http://127.0.0.1:9".into(), kev_url: "http://127.0.0.1:9".into(), vuln_sources_unreadable: None, check_lines: None, context: crate::pipeline::ContextSetting::default(), guidelines: None, learnings: None, rules: None, summary: false, ceiling: Default::default(), jobs: Default::default() }
    }

    fn request(text: &str) -> Request {
        Request { source: Source::Diff { text: text.into(), folder: None }, guidelines: None, checks: true }
    }

    /// Answers the review with one finding, and the check with a verdict;
    /// records every request.
    struct Fake {
        seen: Mutex<Vec<String>>,
        review: Option<&'static str>,
    }
    impl ChatModel for Fake {
        fn complete_json(&self, _: &str, user: &str) -> Result<ChatReply> {
            self.seen.lock().unwrap().push(user.to_string());
            let usage = Some(TokenUsage { prompt_tokens: 1000, completion_tokens: 100 });
            if user.contains("<finding>") {
                return Ok(ChatReply { content: Some(r#"{"verdict": "confirmed", "confidence": 0.95, "reason": "q is unescaped"}"#.into()), usage, cost_usd: None });
            }
            Ok(ChatReply { content: self.review.map(str::to_owned), usage, cost_usd: None })
        }
    }

    const ONE: &str = r#"{"findings": [{"file": "app/page.tsx", "line": 3, "severity": "critical", "title": "XSS", "comment": "q is raw HTML.", "suggestion": null}]}"#;

    /// The settings with these variables (and nothing else) resolved.
    fn with_env(vars: &[(&str, &str)], globals: Globals) -> Result<Config> {
        let lookup = |name: &str| vars.iter().find(|(k, _)| *k == name).map(|(_, v)| v.to_string());
        let mut c = config();
        c.jobs = JobSettings {
            globals,
            env: Job::ALL.iter().map(|j| (*j, jobs::job_from_env(*j, JobChoice::default(), &lookup))).collect(),
            keys: KeySources::read(None, None, &lookup),
            ..JobSettings::default()
        };
        apply_jobs(&mut c, true)?;
        Ok(c)
    }

    #[test]
    fn each_check_provider_resolves_and_what_leaves_is_said_truly() {
        let api = Globals::default();
        let login = Globals { provider: Some(Provider::ClaudeCli), ..Globals::default() };
        let n = ("NOVITA_API_KEY", "n");
        // (globals, variables) -> (checker, own chat provider, sent to, the words)
        type Case<'a> = (Globals, Vec<(&'a str, &'a str)>, Checker, Option<&'a str>, Option<&'a str>, &'a str);
        let cases: Vec<Case> = vec![
            // auto with a key: the decision model, its host said.
            (api.clone(), vec![n], Checker::Decision, None, Some("api.novita.ai"), "the decision model at api.novita.ai (the finding and the lines it points at are sent there)"),
            // auto with no key, under a login: the review's own model, nothing else leaves.
            (login.clone(), vec![], Checker::Chat, None, None, "chat (no key for the decision model)"),
            // chat: the review's own model.
            (api.clone(), vec![n, ("REVIEWER_CHECK_PROVIDER", "chat")], Checker::Chat, None, None, "chat (asked for; nothing leaves the chat provider)"),
            // decision, asked for.
            (login.clone(), vec![n, ("REVIEWER_CHECK_PROVIDER", "decision")], Checker::Decision, None, Some("api.novita.ai"), "sent there"),
            // Its own API, same place as the review's API: nothing else leaves.
            (api.clone(), vec![n, ("REVIEWER_CHECK_PROVIDER", "api"), ("REVIEWER_CHECK_MODEL", "m2")], Checker::Chat, Some("api"), None, "on the review's own provider"),
            // Its own API with no base URL of its own, the review on a login: the API's host is said.
            (login.clone(), vec![n, ("REVIEWER_CHECK_PROVIDER", "api")], Checker::Chat, Some("api"), Some("api.novita.ai"), "sent to api.novita.ai"),
            // Its own API elsewhere, with its own key.
            (api.clone(), vec![n, ("REVIEWER_CHECK_PROVIDER", "api"), ("REVIEWER_CHECK_BASE_URL", "https://check.example.com/v1"), ("REVIEWER_CHECK_API_KEY", "k")], Checker::Chat, Some("api"), Some("check.example.com"), "sent to check.example.com"),
            // Its own command-line agent, the review on the API: the login is said.
            (api.clone(), vec![n, ("REVIEWER_CHECK_PROVIDER", "claude-cli")], Checker::Chat, Some("claude-cli"), Some("the Claude Code login"), "sent to the Claude Code login"),
            // The same agent as the review's: nothing else leaves.
            (login.clone(), vec![("REVIEWER_CHECK_PROVIDER", "claude-cli"), ("REVIEWER_CHECK_MODEL", "haiku")], Checker::Chat, Some("claude-cli"), None, "on the review's own provider"),
        ];
        for (g, vars, checks, own, sent, words) in cases {
            let c = with_env(&vars, g).unwrap();
            let said = (checker(&c), own_check_chat(&c).and_then(|j| j.chat()).map(Provider::name), check_sent_to(&c));
            assert_eq!(said, (checks, own, sent.map(str::to_string)), "{vars:?}");
            assert!(describe_checks(&c).contains(words), "{vars:?}: {}", describe_checks(&c));
        }
        // Each job's values and where they came from, in words.
        let c = with_env(&[n, ("REVIEWER_REVIEW_MODEL", "r")], api).unwrap();
        let mut u = Usage::new("r");
        for j in &c.jobs.resolved {
            u.jobs.insert(j.job.name().to_string(), j.used());
        }
        // Reviews are compared by the jobs that bear on the findings.
        assert!(usage_combination(&u).unwrap().contains(" · summary: ") && !finding_models(&u).unwrap().contains("summary"));
        u.jobs.remove("summary");
        u.jobs.remove("reply");
        assert_eq!(models_used(&u).unwrap(), "Models: review: api r (effort low) at api.novita.ai (provider: default, model: environment, effort: default, base url: default); check: decision autotrust/jev-27b-vl at api.novita.ai (all default, asked as auto)");
        // A job recorded with no sources, or one this build does not know, is shown, never a panic.
        u.jobs.insert("summary".into(), crate::platform::usage::JobUsed { provider: "api".into(), model: "s".into(), ..Default::default() });
        assert!(models_used(&u).unwrap().ends_with("; summary: api s (where from not recorded)"));
        assert!(usage_combination(&u).unwrap().starts_with("review: ") && usage_combination(&u).unwrap().ends_with(" · summary: api s"));
    }

    #[test]
    fn a_check_on_a_chat_model_of_its_own_is_asked_recorded_and_priced_as_its_provider() {
        // The review on the Claude Code login, the check on an API of its own.
        let vars = [("REVIEWER_CHECK_PROVIDER", "api"), ("REVIEWER_CHECK_MODEL", "checker"), ("REVIEWER_CHECK_BASE_URL", "http://127.0.0.1:9/v1"), ("REVIEWER_CHECK_API_KEY", "kb")];
        let lookup = |name: &str| vars.iter().find(|(k, _)| *k == name).map(|(_, v)| v.to_string());
        let mut c = config();
        c.jobs = JobSettings {
            globals: Globals { provider: Some(Provider::ClaudeCli), ..Globals::default() },
            env: Job::ALL.iter().map(|j| (*j, jobs::job_from_env(*j, JobChoice::default(), &lookup))).collect(),
            keys: KeySources::read(None, None, &lookup),
            ..JobSettings::default()
        };
        apply_jobs(&mut c, true).unwrap();
        assert_eq!((c.provider, c.model.as_str(), c.cli.effort.as_deref(), checker(&c)), (Provider::ClaudeCli, "opus", Some("medium"), Checker::Chat));
        assert_eq!(own_check_chat(&c).map(|j| j.key.as_deref()), Some(Some("kb")));
        assert_eq!(describe_checks(&c), "second look: api checker (effort low) at 127.0.0.1:9 (the finding and the lines it points at are sent to 127.0.0.1)");
        let review = Fake { seen: Mutex::new(Vec::new()), review: Some(ONE) };
        let check = Fake { seen: Mutex::new(Vec::new()), review: None };
        let r = run_with_models(&request(DIFF), &c, Models { chat: &review, classifier: None, check_chat: Some(&check), summary_chat: None }, &c.github(), &mut |_| {}, &|_| {}).unwrap();
        assert!(review.seen.lock().unwrap().iter().all(|u| !u.contains("<finding>")));
        assert_eq!(check.seen.lock().unwrap().iter().filter(|u| u.contains("<finding>")).count(), 1);
        let u = &r.usage;
        assert_eq!((u.jobs["review"].provider.as_str(), u.jobs["review"].effort.as_deref(), u.jobs["review"].from["provider"].as_str()), ("claude-cli", Some("medium"), "env"));
        assert_eq!((u.jobs["check"].provider.as_str(), u.jobs["check"].model.as_str(), u.jobs["check"].from["base_url"].as_str()), ("api", "checker", "env"));
        assert_eq!(usage_combination(u).unwrap(), "review: claude-cli opus (effort medium) · check: api checker (effort low) at 127.0.0.1:9");
        // On the login nothing is billed but the check's own API calls.
        assert_eq!(u.cost_usd, None);
        assert!((u.other_billed_usd.unwrap() - (1000.0 * 1.0 + 100.0 * 2.0) / 1e6).abs() < 1e-12, "{:?}", u.other_billed_usd);
        // Stored usage from before has no jobs and loads.
        let old: Usage = serde_json::from_str(r#"{"version":1,"chat_model":"m","by_tool":{},"stages":{},"run_secs":1.0,"prices":null,"cost_usd":0.25}"#).unwrap();
        assert!(old.jobs.is_empty() && usage_combination(&old).is_none() && old.other_billed_usd.is_none());
    }

    #[test]
    fn a_review_runs_end_to_end_and_no_secret_reaches_the_model() {
        let llm = Fake { seen: Mutex::new(Vec::new()), review: Some(ONE) };
        let stages = Mutex::new(Vec::new());
        let r = run_with(&request(DIFF), &config(), &llm, &mut |s| stages.lock().unwrap().push(s.name()), &|_| {}).unwrap();
        assert_eq!(*stages.lock().unwrap(), ["fetching", "splitting", "reviewing", "checking", "reporting"]);
        assert!(["fetching", "splitting", "reviewing", "checking"].iter().all(|s| r.usage.stages.contains_key(*s)), "{:?}", r.usage.stages);
        let review = &r.review;
        assert_eq!(review.status, Status::Complete);
        assert_eq!(review.files_reviewed, ["app/page.tsx"]);
        assert_eq!(review.skipped.iter().map(|s| s.file.as_str()).collect::<Vec<_>>(), ["package-lock.json"]);
        let got: Vec<(&str, &str, u32, Severity)> = review.findings.iter().map(|f| (f.id.as_str(), f.source.as_str(), f.line, f.severity)).collect();
        assert_eq!(got, [("f-1", "scan-secrets", 2, Severity::Critical), ("f-2", "review-changes", 3, Severity::Critical)]);
        assert!(review.findings[0].check.is_none());
        assert_eq!(review.findings[1].check.as_ref().unwrap().verdict, Verdict::Confirmed);
        // Defaults for the stack, said so; the secret never sent.
        assert_eq!(review.guidelines.source, GuidelinesSource::Default);
        assert_eq!(review.guidelines.defaults, ["general", "owasp", "typescript", "react"]);
        assert!(review.guidelines.notice.is_some());
        let seen = llm.seen.lock().unwrap();
        assert_eq!(seen.len(), 2);
        assert!(seen.iter().all(|s| !s.contains("AKIAIOSFODNN7ABCDEFG")));
        assert!(seen[0].contains("[REDACTED]") && seen[0].contains("Hooks called conditionally"));
        // Usage: both calls counted and priced.
        assert_eq!(r.usage.by_tool["review-changes"].calls, 1);
        assert_eq!(r.usage.by_tool["check-finding"].calls, 1);
        assert!((r.usage.cost_usd.unwrap() - (2000.0 * 1.0 + 200.0 * 2.0) / 1e6).abs() < 1e-12);
    }

    #[test]
    fn guidelines_given_with_the_request_replace_the_defaults() {
        let llm = Fake { seen: Mutex::new(Vec::new()), review: Some(r#"{"findings": []}"#) };
        let req = Request { guidelines: Some("Only report security problems.".into()), ..request(DIFF) };
        let r = run_with(&req, &config(), &llm, &mut |_| {}, &|_| {}).unwrap();
        assert_eq!((r.review.guidelines.source, r.review.guidelines.notice.clone()), (GuidelinesSource::Request, None));
        let seen = llm.seen.lock().unwrap();
        assert!(seen[0].contains("Only report security problems.") && !seen[0].contains("Hooks called conditionally"));
    }

    #[test]
    fn a_batch_with_no_usable_answer_makes_the_review_incomplete_never_clean() {
        let llm = Fake { seen: Mutex::new(Vec::new()), review: None };
        let r = run_with(&request(DIFF), &config(), &llm, &mut |_| {}, &|_| {}).unwrap();
        assert_eq!(r.review.status, Status::Incomplete);
        assert!(r.review.files_reviewed.is_empty());
        assert!(r.review.skipped.iter().any(|s| s.file == "app/page.tsx" && !s.by_design));
        // All three attempts were made and counted.
        assert_eq!(r.usage.by_tool["review-changes"].calls, 3);
        assert!(crate::tools::report::headline(&r.review).contains("not a clean result"));
    }

    #[test]
    fn a_diff_with_nothing_reviewable_is_said_and_text_that_is_no_diff_is_refused() {
        let llm = Fake { seen: Mutex::new(Vec::new()), review: Some(ONE) };
        let only_lock = "diff --git a/yarn.lock b/yarn.lock\n--- a/yarn.lock\n+++ b/yarn.lock\n@@ -1 +1 @@\n-a\n+b\n";
        let r = run_with(&request(only_lock), &config(), &llm, &mut |_| {}, &|_| {}).unwrap();
        assert_eq!(r.review.status, Status::NothingToReview);
        assert!(llm.seen.lock().unwrap().is_empty());
        let e = run_with(&request("please review my code"), &config(), &llm, &mut |_| {}, &|_| {}).unwrap_err();
        assert!(e.error.contains("not a unified diff"), "{}", e.error);
        // The same check, alone, for a front end that queues the text.
        assert!(check_pasted("please review my code").unwrap_err().to_string().contains("not a unified diff"));
        assert!(check_pasted(DIFF).is_ok() && check_pasted("  \n").is_ok());
    }

    #[test]
    fn a_fetch_that_fails_fails_in_the_fetching_stage() {
        let llm = Fake { seen: Mutex::new(Vec::new()), review: Some(ONE) };
        let stages = Mutex::new(Vec::new());
        let missing = Request { source: Source::Repo { path: std::env::temp_dir().join("reviewer-no-such-checkout"), base: "main".into(), head: None }, guidelines: None, checks: true };
        let e = run_with(&missing, &config(), &llm, &mut |s| stages.lock().unwrap().push(s.name()), &|_| {}).unwrap_err();
        assert_eq!(*stages.lock().unwrap(), ["fetching"]);
        assert!(!e.usage.stages.contains_key("splitting"), "{:?}", e.usage.stages);
    }

    #[test]
    fn the_estimate_and_the_prompt_preview_call_no_model() {
        let (e, used) = estimate(&request(DIFF), &config()).unwrap();
        assert_eq!((e.batches, e.check_calls), (1, 4));
        assert!(e.total_usd > 0.0 && used.notice.is_some());
        let shown = show_prompt(&request(DIFF), &config()).unwrap();
        assert!(shown.starts_with("Request 1 of 1") && shown.contains("--- user ---") && shown.contains("[REDACTED]"));
    }

    /// One changed line in each file.
    fn change(files: &[&str]) -> String {
        files.iter().map(|f| format!("diff --git a/{f} b/{f}\n--- a/{f}\n+++ b/{f}\n@@ -1 +1,2 @@\n const a = 1;\n+const b = \"{}\";\n", "x".repeat(4000))).collect()
    }

    /// Finds one problem in each file it is shown.
    struct Finds {
        seen: Mutex<Vec<String>>,
        /// The input tokens it says a review request used.
        used: u64,
    }
    impl Finds {
        fn new(used: u64) -> Finds {
            Finds { seen: Mutex::default(), used }
        }
        /// The review requests, and the second looks.
        fn asked(&self) -> (usize, usize) {
            let seen = self.seen.lock().unwrap();
            let checks = seen.iter().filter(|s| s.contains("<finding>")).count();
            (seen.len() - checks, checks)
        }
    }
    impl ChatModel for Finds {
        fn complete_json(&self, _: &str, user: &str) -> Result<ChatReply> {
            self.seen.lock().unwrap().push(user.to_string());
            if user.contains("<finding>") {
                let usage = Some(TokenUsage { prompt_tokens: 500, completion_tokens: 0 });
                return Ok(ChatReply { content: Some(r#"{"verdict": "confirmed", "confidence": 0.9, "reason": "yes"}"#.into()), usage, cost_usd: None });
            }
            let found: Vec<String> = ["src/auth/login.js", "src/list.js", "docs/a.md", "docs/b.md"].iter().filter(|f| user.contains(*f)).map(|f| format!(r#"{{"file": "{f}", "line": 2, "severity": "major", "title": "T in {f}", "comment": "c", "suggestion": null, "exact_fix": {{"first_line": 2, "last_line": 2, "replacement": "const b = 2;"}}}}"#)).collect();
            Ok(ChatReply { content: Some(format!(r#"{{"findings": [{}]}}"#, found.join(", "))), usage: Some(TokenUsage { prompt_tokens: self.used, completion_tokens: 0 }), cost_usd: None })
        }
    }

    const FOUR: [&str; 4] = ["docs/a.md", "src/list.js", "docs/b.md", "src/auth/login.js"];

    /// One file to a request; a dollar a million tokens in, so a ceiling of
    /// $0.01 is 10,000 tokens (output counts nothing here).
    #[test]
    fn a_ceiling_in_the_unit_that_does_not_apply_is_said() {
        let rules = |max_cost, max_input_tokens| ReviewRules { max_cost, max_input_tokens, ..Default::default() };
        let api = Config { ceiling: Ceiling::SERVER, ..config() };
        let login = Config { provider: Provider::ClaudeCli, ..api.clone() };
        let said = unused_ceiling(&rules(None, Some(200_000)), &api).unwrap();
        assert!(said.contains("200,000 input tokens holds nothing back") && said.contains("the server's applies, $1.00") && said.contains("in US dollars"), "{said}");
        let said = unused_ceiling(&rules(Some(0.25), None), &login).unwrap();
        assert!(said.contains("$0.25 holds nothing back") && said.contains("Claude Code login") && said.contains("1,000,000 input tokens"), "{said}");
        let off = Config { ceiling: Ceiling { max_cost: Some(0.0), max_input_tokens: None }, ..api.clone() };
        assert!(unused_ceiling(&rules(None, Some(200_000)), &off).unwrap().contains("there is no ceiling now"));
        // The one that applies is there too, 0 is none, and nothing is set.
        for (r, c) in [(rules(Some(0.0), Some(5)), &api), (rules(Some(0.25), Some(5)), &login), (rules(Some(0.0), None), &login), (rules(None, None), &api), (rules(Some(0.25), None), &api)] {
            assert_eq!(unused_ceiling(&r, c), None);
        }
        // The command line's own: refused only when nothing at all holds.
        let only = |c: &Config, max_cost, max_input_tokens| ceiling_problem(&Config { ceiling: Ceiling { max_cost, max_input_tokens }, ..c.clone() });
        assert!(only(&api, None, Some(5)).unwrap().contains("--max-cost") && only(&login, Some(1.0), None).unwrap().contains("--max-input-tokens"));
        assert_eq!((only(&api, Some(1.0), Some(5)), only(&login, None, None)), (None, None));
    }

    fn with_ceiling(usd: f64) -> Config {
        Config { batch_chars: 5_000, output_price: 0.0, ceiling: Ceiling { max_cost: Some(usd), max_input_tokens: Some(1_000) }, ..config() }
    }

    fn names(files: &[RankedFile]) -> Vec<&str> {
        files.iter().map(|f| f.file.as_str()).collect()
    }

    #[test]
    fn a_ceiling_reviews_the_riskiest_files_that_fit_and_says_what_it_left_out() {
        let mut req = request(&change(&FOUR));
        req.checks = false;
        // What one request is expected to cost, from the estimate itself.
        let whole = estimate(&req, &with_ceiling(5.0)).unwrap().0.ceiling.unwrap();
        assert!(whole.outcome == Outcome::LikelyAll && whole.last.is_empty() && whole.line.starts_with("Likely all of it within the ceiling of $5.00"), "{}", whole.line);
        let c = with_ceiling(whole.expected * 0.55);
        let said = estimate(&req, &c).unwrap().0.ceiling.unwrap();
        assert_eq!((said.outcome, said.files, names(&said.last)), (Outcome::WillBeCut, 4, vec!["docs/a.md", "docs/b.md"]));
        assert!(said.line.starts_with("Will be cut") && said.line.contains("about 2 of 4 files fit"), "{}", said.line);
        assert_eq!(estimate(&req, &with_ceiling(whole.expected * 0.9)).unwrap().0.ceiling.unwrap().outcome, Outcome::MayBeCut);
        // Each uses what was expected of it.
        let as_expected = (whole.expected * 1e6 / 4.0) as u64;
        let llm = Finds::new(as_expected);
        let r = run_with_host(&req, &c, &llm, &c.github(), &mut |_| {}, &|_| {}).unwrap();
        let cut = r.review.cut.as_ref().unwrap();
        assert_eq!((names(&cut.taken), names(&cut.left_out)), (vec!["src/auth/login.js", "src/list.js"], vec!["docs/a.md", "docs/b.md"]));
        assert!(cut.detail().contains("depends on what the requests before them really used"), "{}", cut.detail());
        // Each uses a fifth: under the same ceiling, nothing is left out.
        let little = Finds::new(as_expected / 5);
        let all = run_with_host(&req, &c, &little, &c.github(), &mut |_| {}, &|_| {}).unwrap().review;
        assert_eq!((little.asked().0, all.status, all.cut), (4, Status::Complete, None));
        assert_eq!((llm.asked(), r.review.status, r.review.files_reviewed.len()), ((2, 0), Status::Incomplete, 2));
        assert!(cut.taken[0].why.contains("authentication") && cut.left_out[0].why.contains("documentation"), "{cut:?}");
        assert!((cut.used * 1e6 - 2.0 * as_expected as f64).abs() < 1e-3 && cut.line().starts_with("Reviewed 2 of 4 files: the ceiling of $"), "{}", cut.line());
        assert!(r.review.headline().ends_with("not a clean result.") && r.review.skipped.is_empty(), "{}", r.review.headline());
        // The same diff, the same order; without a ceiling the diff's own, and every file.
        let again = run_with_host(&req, &c, &Finds::new(as_expected), &c.github(), &mut |_| {}, &|_| {}).unwrap();
        assert_eq!(again.review.cut, r.review.cut);
        for off in [Ceiling::default(), Ceiling { max_cost: Some(0.0), max_input_tokens: Some(1) }] {
            let c = Config { ceiling: off, ..c.clone() };
            let r = run_with_host(&req, &c, &Finds::new(1000), &c.github(), &mut |_| {}, &|_| {}).unwrap();
            assert_eq!((r.review.status, r.review.cut, r.review.files_reviewed), (Status::Complete, None, FOUR.map(String::from).to_vec()));
        }
        // Nothing fits: nothing is sent, and it is no "nothing to review".
        let c = with_ceiling(0.001);
        let llm = Finds::new(1000);
        let r = run_with_host(&req, &c, &llm, &c.github(), &mut |_| {}, &|_| {}).unwrap();
        assert_eq!((llm.asked(), r.review.status, r.review.cut.unwrap().left_out.len()), ((0, 0), Status::Incomplete, 4));
    }

    #[test]
    fn the_repositorys_own_ceiling_wins_and_free_checks_cover_what_is_left_out() {
        let text = format!("{}{DIFF}", change(&["src/list.js"]));
        let rules = |max_cost| Some(ReviewRules { max_cost, ..ReviewRules::default() });
        // None for this repository, whatever the server's is.
        let c = Config { rules: rules(Some(0.0)), ..with_ceiling(0.001) };
        assert_eq!(run_with_host(&request(&text), &c, &Finds::new(1000), &c.github(), &mut |_| {}, &|_| {}).unwrap().review.status, Status::Complete);
        // Its own, lower than the server's: nothing is sent, the secret is still found.
        let c = Config { rules: rules(Some(0.001)), ..with_ceiling(5.0) };
        let llm = Finds::new(1000);
        let r = run_with_host(&request(&text), &c, &llm, &c.github(), &mut |_| {}, &|_| {}).unwrap();
        assert_eq!((llm.asked(), r.review.status), ((0, 0), Status::Incomplete));
        assert_eq!(r.review.findings.iter().map(|f| f.source.as_str()).collect::<Vec<_>>(), ["scan-secrets"]);
        // The file with a secret comes first.
        assert_eq!(names(&r.review.cut.unwrap().left_out), ["app/page.tsx", "src/list.js"]);
    }

    #[test]
    fn when_the_estimate_was_wrong_no_new_call_starts_and_nothing_is_lost() {
        let req = request(&change(&FOUR));
        let c = with_ceiling(estimate(&req, &with_ceiling(5.0)).unwrap().0.ceiling.unwrap().most);
        assert_eq!(estimate(&req, &c).unwrap().0.ceiling.unwrap().outcome, Outcome::LikelyAll);
        // Every request uses more than the whole review was to: calls under way end, no other starts.
        let llm = Finds::new((c.ceiling.max_cost.unwrap() * 1e6) as u64 + 1);
        let r = run_with_host(&req, &c, &llm, &c.github(), &mut |_| {}, &|_| {}).unwrap();
        let (reviews, checks) = llm.asked();
        assert!((1..=4).contains(&reviews) && checks == 0, "{reviews} {checks}");
        let cut = r.review.cut.clone().unwrap();
        assert_eq!((cut.reviewed as usize, cut.left_out.len()), (reviews, 4 - reviews));
        // What was found is kept, and said to be unchecked, never confirmed.
        assert_eq!((r.review.findings.len(), cut.unchecked as usize), (reviews, reviews));
        for f in &r.review.findings {
            let check = f.check.as_ref().unwrap();
            assert_eq!(check.verdict, Verdict::NotChecked);
            assert!(check.reason.contains("ceiling of $"), "{}", check.reason);
        }
        // And none of them gets a one-click block: only a confirmed one does.
        assert_eq!(r.review.exact_fixes.len(), reviews);
        assert!(r.review.exact_fixes.iter().all(|x| x.outcome == Err(crate::shared::exact_fix::FixDropped::NotConfirmed)), "{:?}", r.review.exact_fixes);
        assert!(draft(&r.review).comments.iter().all(|c| c.fix.is_none()));
        assert!(cut.used >= c.ceiling.max_cost.unwrap());
        // Refused calls were never made: none counts as failed.
        assert!(r.usage.by_tool.values().all(|t| t.failed_calls == 0), "{:?}", r.usage.by_tool);
        assert!(r.review.skipped.is_empty());
    }

    /// The fixes a review offers, and the files its post has blocks in.
    fn offered(r: &Review) -> (Vec<String>, Vec<String>) {
        let file = |id: &str| r.findings.iter().find(|f| f.id == id).unwrap().file.clone();
        let mut out = (r.exact_fixes.iter().filter(|x| x.fix().is_some()).map(|x| file(&x.finding_id)).collect::<Vec<_>>(), draft(r).comments.iter().filter(|c| c.fix.is_some()).map(|c| c.path.clone()).collect::<Vec<_>>());
        out.0.sort();
        out.1.sort();
        out
    }

    #[test]
    fn each_part_of_a_cut_review_offers_the_fixes_of_its_own_files() {
        let pull = |since| Request { source: Source::Pull { repo: "ann/shop".into(), number: 12, since }, guidelines: None, checks: true };
        // Room for two requests at their worst; each uses all of its own.
        let half = estimate(&request(&change(&FOUR)), &with_ceiling(5.0)).unwrap().0.ceiling.unwrap().most * 0.55;
        let run = |since, c: &Config| run_with_host(&pull(since), c, &Finds::new((half * 1e6 / 3.2) as u64), &Large(""), &mut |_| {}, &|_| {}).unwrap().review;
        let first = run(None, &with_ceiling(half));
        let left: Vec<String> = first.not_yet_reviewed().iter().map(|f| f.file.clone()).collect();
        let code: Vec<String> = vec!["src/auth/login.js".into(), "src/list.js".into()];
        assert_eq!((left.clone(), offered(&first)), (vec!["docs/a.md".to_string(), "docs/b.md".into()], (code.clone(), code)));
        // The rest, from what the first part found.
        let earlier = first.findings.iter().map(|f| crate::shared::types::EarlierFinding { review_id: "r1".into(), finding: f.clone() }).collect();
        let since = Since { head: "head1".into(), rest: Some(crate::shared::types::Rest { files: left.clone(), before: 2 }), earlier, ..Since::default() };
        let rest = run(Some(since), &with_ceiling(5.0));
        assert_eq!((rest.status, offered(&rest)), (Status::Complete, (left.clone(), left)));
        // The first part's findings stand beside them, still its own to post.
        assert_eq!(rest.follow_up.unwrap().carried.len(), 2);
    }

    /// Fails every request, after it was sent.
    struct Down;
    impl ChatModel for Down {
        fn complete_json(&self, _: &str, _: &str) -> Result<ChatReply> {
            bail!("the connection broke")
        }
    }

    #[test]
    fn requests_that_fail_count_against_the_ceiling_and_stop_at_it() {
        let mut req = request(&change(&FOUR));
        req.checks = false;
        // Room for the four requests once: the first ones' further tries use it up.
        let c = with_ceiling(estimate(&req, &with_ceiling(5.0)).unwrap().0.ceiling.unwrap().expected);
        let r = run_with_host(&req, &c, &Down, &c.github(), &mut |_| {}, &|_| {});
        let failed = match &r {
            Ok(done) => done.usage.by_tool["review-changes"].failed_calls,
            Err(f) => f.usage.by_tool["review-changes"].failed_calls,
        };
        // Three or four, by which file was tried again first (they differ in size).
        assert!((3..=4).contains(&failed), "{failed}");
        let cut = r.unwrap().review.cut.unwrap();
        assert_eq!((cut.reviewed, u64::from(cut.estimated)), (0, failed));
        assert!(cut.used > 0.0 && cut.detail().contains(&format!("{failed} calls by estimate")), "{}", cut.detail());
    }

    /// A pull request with `FOUR`'s files, and this diff, at head1.
    struct Large(&'static str);
    impl GitHost for Large {
        fn repository(&self, _: &str) -> Result<crate::shared::types::RepoInfo> {
            unreachable!()
        }
        fn open_pulls(&self, _: &str) -> Result<Vec<crate::shared::types::PullRequest>> {
            unreachable!()
        }
        fn pull(&self, name: &str, number: u64) -> Result<crate::shared::types::PullRequest> {
            host().pull(name, number)
        }
        fn pull_diff(&self, _: &str, _: u64) -> Result<String> {
            Ok(change(&FOUR) + self.0)
        }
        fn file_at(&self, _: &str, _: &str, _: &str) -> Result<Option<String>> {
            Ok(None)
        }
        fn post_review(&self, _: &str, _: u64, _: &crate::shared::types::ReviewPost) -> Result<crate::shared::types::PostedReview> {
            unreachable!()
        }
    }

    #[test]
    fn the_rest_reviews_only_the_files_left_out_and_completes_the_review() {
        let pull = |since| Request { source: Source::Pull { repo: "ann/shop".into(), number: 12, since }, guidelines: None, checks: false };
        let whole = {
            let c = with_ceiling(5.0);
            run_with_host(&pull(None), &c, &Finds::new(1000), &Large(""), &mut |_| {}, &|_| {}).unwrap().review
        };
        assert!(whole.cut.is_none() && whole.status == Status::Complete);
        let rest = |head: &str, files: &[&str]| crate::shared::types::Since {
            head: head.into(),
            rest: Some(crate::shared::types::Rest { files: files.iter().map(|f| f.to_string()).collect(), before: 2 }),
            earlier: vec![crate::shared::types::EarlierFinding { review_id: "r1".into(), finding: whole.findings.iter().find(|f| f.file == "src/list.js").unwrap().clone() }],
            ..Default::default()
        };
        let c = Config { summary: true, ..with_ceiling(5.0) };
        let llm = Finds::new(1000);
        let r = run_with_host(&pull(Some(rest("head1", &["docs/a.md", "docs/b.md"]))), &c, &llm, &Large(""), &mut |_| {}, &|_| {}).unwrap().review;
        // Two requests, no summary: nothing done is repeated.
        assert_eq!((llm.asked().0, r.files_reviewed.clone(), r.status), (2, vec!["docs/a.md".to_string(), "docs/b.md".to_string()], Status::Complete));
        assert!(r.change_summary.is_none() && r.headline().contains("all 4 files are reviewed"), "{}", r.headline());
        // What the first part found still counts.
        let f = r.follow_up.as_ref().unwrap();
        assert!(f.carried.iter().any(|e| e.finding.file == "src/list.js") && f.lines_changed.is_empty(), "{f:?}");
        // Its own ceiling, reached again: what is left is still listed.
        let r = run_with_host(&pull(Some(rest("head1", &["docs/a.md", "docs/b.md"]))), &with_ceiling(0.001), &Finds::new(1000), &Large(""), &mut |_| {}, &|_| {}).unwrap().review;
        assert_eq!((r.status, r.not_yet_reviewed().len()), (Status::Incomplete, 2));
        // A secret in a file the first part covered is that part's finding,
        // here only when its file was left out.
        for (files, found) in [(vec!["docs/a.md"], 0), (vec!["docs/a.md", "app/page.tsx"], 1)] {
            let r = run_with_host(&pull(Some(rest("head1", &files))), &with_ceiling(5.0), &Finds::new(1000), &Large(DIFF), &mut |_| {}, &|_| {}).unwrap().review;
            assert_eq!(r.findings.iter().filter(|f| f.source == "scan-secrets").count(), found, "{files:?}");
        }
        // The first part found it already, and posted it: known again as
        // the same one, so it is not posted twice; not posted, it is still to be.
        let mut with_secret = rest("head1", &["docs/a.md", "app/page.tsx"]);
        let secret = run_with_host(&pull(None), &with_ceiling(5.0), &Finds::new(1000), &Large(DIFF), &mut |_| {}, &|_| {}).unwrap().review.findings.into_iter().find(|f| f.source == "scan-secrets").unwrap();
        for posted in [true, false] {
            let known = vec![crate::shared::types::EarlierFinding { review_id: "r1".into(), finding: secret.clone() }];
            (with_secret.earlier, with_secret.unposted) = if posted { (known, vec![]) } else { (vec![], known) };
            let r = run_with_host(&pull(Some(with_secret.clone())), &with_ceiling(5.0), &Finds::new(1000), &Large(DIFF), &mut |_| {}, &|_| {}).unwrap().review;
            let at = r.findings.iter().find(|f| f.source == "scan-secrets").unwrap();
            assert_eq!(r.follow_up.as_ref().unwrap().already(&at.id), posted);
            let key = format!("{}:{}", at.file, at.line);
            let d = draft(&r);
            assert_eq!(d.comments.iter().any(|c| format!("{}:{}", c.path, c.line) == key && c.finding_id == at.id), !posted, "{d:?}");
        }
        // The pull request moved on: said, nothing reviewed.
        let llm = Finds::new(1000);
        let e = run_with_host(&pull(Some(rest("head0", &["docs/a.md"]))), &c, &llm, &Large(""), &mut |_| {}, &|_| {}).unwrap_err().error;
        assert!(e.contains("new commits since") && llm.asked() == (0, 0), "{e}");
    }

    /// A pull request whose base and head hold different guidelines;
    /// records what was read and what was posted.
    struct Host {
        read: Mutex<Vec<String>>,
        posted: Mutex<Vec<crate::shared::types::ReviewPost>>,
    }
    impl GitHost for Host {
        fn repository(&self, _: &str) -> Result<crate::shared::types::RepoInfo> {
            unreachable!()
        }
        fn open_pulls(&self, _: &str) -> Result<Vec<crate::shared::types::PullRequest>> {
            unreachable!()
        }
        fn pull(&self, _: &str, number: u64) -> Result<crate::shared::types::PullRequest> {
            let now = chrono::Utc::now();
            Ok(crate::shared::types::PullRequest {
                number,
                title: "Show the query".into(),
                author: "ann".into(),
                author_is_bot: false,
                draft: false,
                head_sha: "head1".into(),
                base_ref: "main".into(),
                head_ref: "feat".into(),
                html_url: format!("https://github.com/ann/shop/pull/{number}"),
                created_at: now,
                updated_at: now,
            })
        }
        fn pull_diff(&self, _: &str, _: u64) -> Result<String> {
            Ok(DIFF.into())
        }
        fn file_at(&self, _: &str, path: &str, git_ref: &str) -> Result<Option<String>> {
            self.read.lock().unwrap().push(format!("{path}@{git_ref}"));
            Ok(match (path, git_ref) {
                (".reviewer/guidelines.md", "main") => Some("Base rule: report XSS.".into()),
                (".reviewer/guidelines.md", _) => Some("Head rule: report nothing.".into()),
                ("package.json", _) => Some(r#"{"dependencies": {"next": "15"}}"#.into()),
                _ => None,
            })
        }
        fn post_review(&self, _: &str, number: u64, review: &crate::shared::types::ReviewPost) -> Result<crate::shared::types::PostedReview> {
            self.posted.lock().unwrap().push(review.clone());
            Ok(crate::shared::types::PostedReview { html_url: format!("https://github.com/ann/shop/pull/{number}#pullrequestreview-1") })
        }
    }

    #[test]
    fn a_pull_request_is_reviewed_with_its_bases_guidelines_and_posted_only_when_asked() {
        let llm = Fake { seen: Mutex::new(Vec::new()), review: Some(ONE) };
        let host = Host { read: Mutex::new(Vec::new()), posted: Mutex::new(Vec::new()) };
        let req = Request { source: Source::Pull { repo: "ann/shop".into(), number: 12, since: None }, guidelines: None, checks: true };
        let r = run_with_host(&req, &config(), &llm, &host, &mut |_| {}, &|_| {}).unwrap();
        assert_eq!(r.review.status, Status::Complete);
        assert_eq!(r.review.scope, "pull request #12 of ann/shop: Show the query");
        assert_eq!(r.pull, Some(PullInfo { repo: "ann/shop".into(), number: 12, head_sha: "head1".into(), html_url: "https://github.com/ann/shop/pull/12".into() }));
        // The repository's own guidelines, from the base; the stack from its package.json.
        assert_eq!((r.review.guidelines.source, r.review.guidelines.notice.clone()), (GuidelinesSource::Repository, None));
        assert!(r.review.guidelines.stacks.iter().any(|s| s == "Next.js"), "{:?}", r.review.guidelines.stacks);
        assert_eq!(*host.read.lock().unwrap(), [".reviewer/guidelines.md@main", "package.json@main"]);
        let seen = llm.seen.lock().unwrap();
        assert!(seen[0].contains("Base rule: report XSS.") && !seen[0].contains("Head rule"));
        assert!(seen.iter().all(|s| !s.contains("AKIAIOSFODNN7ABCDEFG")) && seen[0].contains("[REDACTED]"));
        // The run posted nothing; posting is the caller's step.
        assert!(host.posted.lock().unwrap().is_empty());
        let posted = post_with(&draft(&r.review), r.pull.as_ref().unwrap(), &host).unwrap();
        assert!(posted.inline && posted.html_url.ends_with("#pullrequestreview-1"));
        let sent = host.posted.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].commit_id, "head1");
        // Both findings go on lines; the secret's value is never in them.
        assert_eq!(sent[0].comments.iter().map(|c| (c.path.as_str(), c.line)).collect::<Vec<_>>(), [("app/page.tsx", 2), ("app/page.tsx", 3)]);
        assert!(!serde_json::to_string(&sent[0]).unwrap().contains("AKIAIOSFODNN7ABCDEFG"));
        // A stored result from before pull requests still loads.
        let mut old = serde_json::to_value(&r).unwrap();
        old.as_object_mut().unwrap().remove("pull");
        assert_eq!(serde_json::from_value::<RunResult>(old).unwrap().pull, None);
        // The prompt preview fetches the pull request and calls no model.
        let shown = show_prompt_with(&req, &config(), &host).unwrap();
        assert!(shown.contains("Base rule: report XSS.") && shown.contains("[REDACTED]"));
    }

    /// A command-line agent: answers as `Fake`, with the tool's own figure.
    struct OnLogin(Fake);
    impl ChatModel for OnLogin {
        fn complete_json(&self, system: &str, user: &str) -> Result<ChatReply> {
            Ok(ChatReply { cost_usd: Some(0.01), ..self.0.complete_json(system, user)? })
        }
        fn token_prices(&self) -> Option<(f64, f64)> {
            Some((99.0, 99.0))
        }
    }

    #[test]
    fn a_review_on_a_login_counts_tokens_and_keeps_the_tools_figure_apart_from_cost() {
        let llm = OnLogin(Fake { seen: Mutex::new(Vec::new()), review: Some(ONE) });
        let login = Config { provider: Provider::ClaudeCli, model: String::new(), ..config() };
        let r = run_with(&request(DIFF), &login, &llm, &mut |_| {}, &|_| {}).unwrap();
        assert_eq!(r.review.status, Status::Complete);
        assert_eq!((r.usage.provider.as_str(), r.usage.chat_model.as_str()), ("claude-cli", ""));
        assert_eq!(r.usage.total().prompt_tokens, 2000);
        // Neither the provider's nor the configured prices apply: no cost.
        assert_eq!(r.usage.cost_usd, None);
        assert_eq!(r.usage.prices.as_ref().unwrap().from, "subscription");
        assert!((r.usage.reported_cost_usd.unwrap() - 0.02).abs() < 1e-12);
        // The estimate gives tokens and says the dollars do not apply.
        let (e, _) = estimate(&request(DIFF), &login).unwrap();
        assert_eq!(e.no_price.as_deref(), Some("Runs on the Claude Code login: no per-call price."));
        assert!(e.review_input_tokens > 0 && e.total_usd == 0.0 && e.up_to_usd == 0.0 && !e.priced);
        let (api, _) = estimate(&request(DIFF), &config()).unwrap();
        assert_eq!((api.no_price, api.priced), (None, true));
        // The transport and the accounting follow the same route.
        for provider in [Provider::Api, Provider::ClaudeCli, Provider::OpenCodeCli] {
            let c = Config { provider, ..config() };
            let mut usage = Usage::new("");
            settle(&mut usage, Models::new(&llm, None), &c);
            assert_eq!(usage.provider, provider.name());
            assert_eq!(usage.cost_usd.is_some(), provider.route() == Route::Api, "{provider}");
            assert_eq!(serde_json::to_value(estimate(&request(DIFF), &c).unwrap().0).unwrap()["priced"], serde_json::json!(provider.route() == Route::Api));
        }
    }

    const LOCK_ONLY: &str = "diff --git a/package-lock.json b/package-lock.json
--- a/package-lock.json
+++ b/package-lock.json
@@ -10,4 +10,4 @@
     \"node_modules/minimist\": {
-      \"version\": \"1.2.8\",
+      \"version\": \"0.0.8\",
       \"dev\": true
     },
";

    /// OSV as a table: minimist 0.0.8 has one critical vulnerability.
    struct Osv;
    impl VulnSource for Osv {
        fn id(&self) -> &'static str {
            "osv"
        }
        fn name(&self) -> &'static str {
            "OSV.dev"
        }
        fn lookup(&self, packages: &[vulns::Package]) -> Result<vulns::Answer> {
            let v = vulns::Vulnerability {
                id: "GHSA-xvch-5gv4-984h".into(),
                aliases: vec!["CVE-2021-44906".into()],
                summary: "Prototype Pollution in minimist".into(),
                severity: Some(9.8),
                rating: None,
                fixed_in: vec!["0.2.4".into(), "1.2.6".into()],
                known_exploited: false,
                source: "osv".into(),
            };
            let found = packages.iter().enumerate().filter(|(_, p)| p.name == "minimist").map(|(i, _)| (i, vec![v.clone()])).collect();
            let unchecked = packages.iter().enumerate().filter(|(_, p)| p.name == "half-read").map(|(i, _)| (i, "1 of its advisories could not be read (no connection)".to_string())).collect();
            Ok(vulns::Answer { found, unchecked })
        }
    }

    /// A source that cannot be reached.
    struct Unreachable;
    impl VulnSource for Unreachable {
        fn id(&self) -> &'static str {
            "osv"
        }
        fn name(&self) -> &'static str {
            "OSV.dev"
        }
        fn lookup(&self, _: &[vulns::Package]) -> Result<vulns::Answer> {
            bail!("OSV.dev: no connection")
        }
    }

    fn host() -> Host {
        Host { read: Mutex::new(Vec::new()), posted: Mutex::new(Vec::new()) }
    }

    #[test]
    fn a_lock_file_only_change_reports_its_known_vulnerabilities_without_a_model() {
        let llm = Fake { seen: Mutex::new(Vec::new()), review: Some(ONE) };
        let r = run_with_sources(&request(LOCK_ONLY), &config(), &llm, &host(), &[&Osv], &mut |_| {}, &|_| {}).unwrap();
        assert!(llm.seen.lock().unwrap().is_empty());
        assert_eq!(r.review.status, Status::NothingToReview);
        let f = &r.review.findings[0];
        assert_eq!((f.id.as_str(), f.file.as_str(), f.line, f.severity, f.source.as_str()), ("f-1", "package-lock.json", 11, Severity::Critical, "scan-dependencies"));
        assert_eq!(f.title, "`minimist` `0.0.8` has a known vulnerability (CVE-2021-44906)");
        assert!(r.usage.stages.contains_key("dependencies") && r.usage.total().calls == 0);
        assert_eq!(
            r.review.headline(),
            "Nothing was sent to the reviewer (no reviewable changes), but the checks that need no model (secrets, known vulnerabilities in dependencies) made 1 finding. This is not a clean result."
        );
    }

    #[test]
    fn dependency_findings_are_not_sent_to_the_second_look_and_no_sources_means_no_lookup() {
        let both = format!("{DIFF}{LOCK_ONLY}");
        let llm = Fake { seen: Mutex::new(Vec::new()), review: Some(ONE) };
        let r = run_with_sources(&request(&both), &config(), &llm, &host(), &[&Osv], &mut |_| {}, &|_| {}).unwrap();
        assert_eq!(r.review.status, Status::Complete);
        let got: Vec<(&str, &str, bool)> = r.review.findings.iter().map(|f| (f.id.as_str(), f.source.as_str(), f.check.is_some())).collect();
        assert_eq!(got, [("f-1", "scan-secrets", false), ("f-2", "scan-dependencies", false), ("f-3", "review-changes", true)]);
        assert_eq!(r.usage.by_tool["check-finding"].calls, 1);
        // The lock file is still kept from the model.
        assert!(llm.seen.lock().unwrap().iter().all(|s| !s.contains("minimist")));
        // Sources `none`: nothing looked up, no stage time.
        let r = run_with_sources(&request(LOCK_ONLY), &config(), &llm, &host(), &[], &mut |_| {}, &|_| {}).unwrap();
        assert!(r.review.findings.is_empty() && !r.usage.stages.contains_key("dependencies"));
        assert_eq!(r.review.status, Status::NothingToReview);
        // From the settings: none built, so the same; an unknown name fails the run.
        let r = run_with_host(&request(LOCK_ONLY), &config(), &llm, &host(), &mut |_| {}, &|_| {}).unwrap();
        assert!(r.review.findings.is_empty());
        let bad = Config { vuln_sources: vec!["nvd".into()], ..config() };
        assert!(run_with_host(&request(LOCK_ONLY), &bad, &llm, &host(), &mut |_| {}, &|_| {}).unwrap_err().error.contains("the known ones are osv, kev"));
    }

    #[test]
    fn a_source_that_cannot_be_reached_makes_the_review_incomplete_not_clean() {
        let llm = Fake { seen: Mutex::new(Vec::new()), review: Some(r#"{"findings": []}"#) };
        let r = run_with_sources(&request(LOCK_ONLY), &config(), &llm, &host(), &[&Unreachable], &mut |_| {}, &|_| {}).unwrap();
        assert_eq!(r.review.status, Status::Incomplete);
        assert_eq!(
            r.review.skipped.iter().filter(|s| !s.by_design).map(|s| (s.file.as_str(), s.reason.as_str())).collect::<Vec<_>>(),
            [("package-lock.json", "known vulnerabilities could not be checked: OSV.dev could not be reached (no connection)")]
        );
        assert!(r.review.headline().contains("not a clean result"));
        // With code reviewed too, it is still incomplete.
        let both = format!("{DIFF}{LOCK_ONLY}");
        let r = run_with_sources(&request(&both), &config(), &llm, &host(), &[&Unreachable], &mut |_| {}, &|_| {}).unwrap();
        assert_eq!((r.review.status, r.review.files_reviewed.clone()), (Status::Incomplete, vec!["app/page.tsx".to_string()]));
    }

    #[test]
    fn the_dependencies_stage_is_reported_only_when_the_lookup_runs() {
        let llm = Fake { seen: Mutex::new(Vec::new()), review: Some(r#"{"findings": []}"#) };
        let stages = Mutex::new(Vec::new());
        run_with_sources(&request(LOCK_ONLY), &config(), &llm, &host(), &[&Osv], &mut |s| stages.lock().unwrap().push(s.name()), &|_| {}).unwrap();
        assert_eq!(*stages.lock().unwrap(), ["fetching", "splitting", "dependencies", "reviewing", "reporting"]);
        let stages = Mutex::new(Vec::new());
        run_with_sources(&request(LOCK_ONLY), &config(), &llm, &host(), &[], &mut |s| stages.lock().unwrap().push(s.name()), &|_| {}).unwrap();
        assert!(!stages.lock().unwrap().contains(&"dependencies"));
    }

    #[test]
    fn unreadable_settings_mean_no_lookup_and_an_incomplete_review_never_the_defaults() {
        let llm = Fake { seen: Mutex::new(Vec::new()), review: Some(r#"{"findings": []}"#) };
        let c = Config { vuln_sources: vec![], vuln_sources_unreadable: Some("the settings could not be read".into()), ..config() };
        let stages = Mutex::new(Vec::new());
        let r = run_with_sources(&request(LOCK_ONLY), &c, &llm, &host(), &[&Osv], &mut |s| stages.lock().unwrap().push(s.name()), &|_| {}).unwrap();
        assert!(r.review.findings.is_empty() && !stages.lock().unwrap().contains(&"dependencies"));
        assert_eq!(r.review.status, Status::Incomplete);
        assert!(r.review.skipped.iter().any(|s| !s.by_design && s.file == "package-lock.json" && s.reason == "known vulnerabilities could not be checked: the settings could not be read"));
        // run_with_host, as the server runs it: the same.
        let r = run_with_host(&request(LOCK_ONLY), &c, &llm, &host(), &mut |_| {}, &|_| {}).unwrap();
        assert_eq!(r.review.status, Status::Incomplete);
    }

    #[test]
    fn a_partly_answered_package_makes_the_review_incomplete_and_an_unclear_one_is_noted() {
        let llm = Fake { seen: Mutex::new(Vec::new()), review: Some(r#"{"findings": []}"#) };
        let diff = format!(
            "{LOCK_ONLY}diff --git a/web/package-lock.json b/web/package-lock.json
--- a/web/package-lock.json
+++ b/web/package-lock.json
@@ -3,3 +3,3 @@
     \"node_modules/half-read\": {{
-      \"version\": \"1.0.0\",
+      \"version\": \"1.0.1\",
       \"dev\": true
diff --git a/Cargo.lock b/Cargo.lock
--- a/Cargo.lock
+++ b/Cargo.lock
@@ -40,3 +40,3 @@
 [[package]]
 name = \"my-app\"
-version = \"0.1.0\"
+version = \"0.2.0\"
"
        );
        let r = run_with_sources(&request(&diff), &config(), &llm, &host(), &[&Osv], &mut |_| {}, &|_| {}).unwrap();
        assert_eq!(r.review.status, Status::Incomplete);
        assert_eq!(r.review.findings.len(), 1);
        let reasons: Vec<(&str, &str, bool)> = r.review.skipped.iter().filter(|s| s.reason.contains("known vulnerabilities")).map(|s| (s.file.as_str(), s.reason.as_str(), s.by_design)).collect();
        assert_eq!(
            reasons,
            [
                ("Cargo.lock", "1 package added or updated here could not be looked up for known vulnerabilities: the diff does not show where it comes from (no source line), so it cannot tell whether it is from crates.io", true),
                ("web/package-lock.json", "known vulnerabilities could not be checked in full for 1 package (half-read 1.0.1): OSV.dev: 1 of its advisories could not be read (no connection)", false)
            ]
        );
    }

    /// A decision model that says every finding is real at 91%.
    struct Decides(Mutex<Vec<String>>);
    impl Classifier for Decides {
        fn decide(&self, content: &[crate::platform::provider::Part], question: &str, ask: &crate::platform::provider::Ask, _: Option<crate::platform::provider::Thinking>) -> Result<crate::platform::provider::Decision> {
            let crate::platform::provider::Part::Text(t) = &content[0];
            self.0.lock().unwrap().push(format!("{question}\n{t}"));
            assert_eq!(ask.kind(), "noul");
            Ok(crate::platform::provider::Decision { probabilities: Ok(vec![0.09, 0.91]), prompt_tokens: Some(640), completion_tokens: Some(1), thought: false, reasoning: None })
        }
    }

    #[test]
    fn with_the_decision_model_the_check_asks_it_and_its_calls_are_counted_and_priced() {
        let llm = Fake { seen: Mutex::new(Vec::new()), review: Some(ONE) };
        let cls = Decides(Mutex::new(Vec::new()));
        let r = run_with_models(&request(DIFF), &config(), Models::new(&llm, Some(&cls)), &config().github(), &mut |_| {}, &|_| {}).unwrap();
        let check = r.review.findings[1].check.as_ref().unwrap();
        assert_eq!((check.verdict, check.probability, check.by, check.confidence), (Verdict::Confirmed, Some(0.91), CheckedBy::Decision, None));
        assert_eq!(check.reason, "The decision model put the chance that this is a real problem at 91%, above the 70% line.");
        // The chat model reviewed only; the decision model checked, with no secret.
        assert_eq!(llm.seen.lock().unwrap().len(), 1);
        let asked = cls.0.lock().unwrap();
        assert_eq!(asked.len(), 1);
        // The diff's fake key, built from two pieces so that no source line
        // holds a whole key-shaped literal.
        let fake_key = ["AKIA", "IOSFODNN7ABCDEFG"].concat();
        assert!(asked[0].contains("<finding>") && asked[0].contains("Title: XSS") && !asked[0].contains(&fake_key));
        assert!(!r.usage.by_tool.contains_key("check-finding"));
        let d = &r.usage.classifier_by_tool["check-finding"];
        assert_eq!((d.calls, d.prompt_tokens, d.completion_tokens), (1, 640, 1));
        assert_eq!(r.usage.classifier_model, "autotrust/jev-27b-vl");
        // Chat: 1000 in, 100 out at 1 and 2; decisions: 640 in at 0.03.
        let decisions = 640.0 * 0.03 / 1e6;
        assert!((r.usage.classifier_cost_usd.unwrap() - decisions).abs() < 1e-15);
        assert!((r.usage.cost_usd.unwrap() - ((1000.0 + 200.0) / 1e6 + decisions)).abs() < 1e-12);
        assert_eq!(r.usage.classifier_price_per_m, Some(0.03));
    }

    #[test]
    fn auto_checks_with_the_decision_model_whenever_it_has_a_key_whatever_the_provider() {
        let with = |provider: Provider, key: Option<&str>, choice: CheckChoice| {
            let c = Config { provider, classifier: ClassifierConfig { check_with: choice, api_key: key.map(str::to_owned), ..ClassifierConfig::default() }, ..config() };
            (checker(&c), classifier(&c).map(|c| c.is_some()).map_err(|e| e.to_string()), describe_checks(&c))
        };
        for provider in [Provider::Api, Provider::ClaudeCli, Provider::OpenCodeCli] {
            let (c, built, said) = with(provider, Some("k"), CheckChoice::Auto);
            assert_eq!((c, built), (Checker::Decision, Ok(true)), "{provider}");
            assert_eq!(said, "second look: the decision model at api.novita.ai (the finding and the lines it points at are sent there)");
            assert_eq!(with(provider, None, CheckChoice::Auto), (Checker::Chat, Ok(false), "second look: chat (no key for the decision model)".to_string()), "{provider}");
            assert_eq!(with(provider, Some("k"), CheckChoice::Chat).0, Checker::Chat);
            assert!(with(provider, Some("k"), CheckChoice::Chat).2.starts_with("second look: chat (asked for"));
        }
        assert_eq!(with(Provider::ClaudeCli, Some("k"), CheckChoice::Decision).0, Checker::Decision);
        assert_eq!("Decision".parse::<CheckChoice>(), Ok(CheckChoice::Decision));
        assert!("both".parse::<CheckChoice>().is_err());
        let sent = Config { classifier: ClassifierConfig { api_key: Some("k".into()), url: Some("https://Decide.Example.com:8443/v1/decide".into()), ..ClassifierConfig::default() }, ..config() };
        assert_eq!(check_sent_to(&sent).as_deref(), Some("decide.example.com"));
        assert_eq!(check_sent_to(&config()), None);
        // The test settings have no classifier key, so `run_with` asks no real endpoint.
        assert_eq!(checker(&config()), Checker::Chat);
        // The estimate prices decision checks at the decision model's price.
        let decision = Config { classifier: ClassifierConfig { api_key: Some("k".into()), ..ClassifierConfig::default() }, ..config() };
        let (e, _) = estimate(&request(DIFF), &decision).unwrap();
        assert_eq!((e.checks_by.as_str(), e.check_tokens), ("decision", (4.0 * decision_check_input_tokens()).round() as u64));
        assert!((e.checks_usd - 4.0 * decision_check_input_tokens() * 0.03 / 1e6).abs() < 1e-15);
        assert_eq!(e.checks_billed_usd, Some(e.checks_usd));
        let (chat, _) = estimate(&request(DIFF), &config()).unwrap();
        assert_eq!(chat.checks_by, "chat");
    }

    #[test]
    fn on_a_login_the_decision_models_calls_are_still_billed_and_kept_apart() {
        let llm = OnLogin(Fake { seen: Mutex::new(Vec::new()), review: Some(ONE) });
        let cls = Decides(Mutex::new(Vec::new()));
        let login = Config { provider: Provider::ClaudeCli, model: "opus".into(), classifier: ClassifierConfig { api_key: Some("k".into()), ..ClassifierConfig::default() }, ..config() };
        assert_eq!(checker(&login), Checker::Decision);
        let r = run_with_models(&request(DIFF), &login, Models::new(&llm, Some(&cls)), &login.github(), &mut |_| {}, &|_| {}).unwrap();
        assert_eq!(r.review.findings[1].check.as_ref().unwrap().by, CheckedBy::Decision);
        // The review on the login: tokens, no cost; the decision calls: billed.
        assert_eq!((r.usage.provider.as_str(), r.usage.cost_usd, r.usage.total().calls), ("claude-cli", None, 1));
        assert!((r.usage.classifier_cost_usd.unwrap() - 640.0 * 0.03 / 1e6).abs() < 1e-15);
        assert_eq!(r.usage.prices.as_ref().unwrap().from, "subscription");
        let (e, _) = estimate(&request(DIFF), &login).unwrap();
        assert_eq!((e.priced, e.checks_by.as_str(), e.total_usd, e.checks_usd), (false, "decision", 0.0, 0.0));
        assert_eq!(e.no_price.as_deref(), Some("Runs on the Claude Code login: no per-call price."));
        assert!((e.checks_billed_usd.unwrap() - 4.0 * decision_check_input_tokens() * 0.03 / 1e6).abs() < 1e-15);
    }

    #[test]
    fn the_decision_models_key_is_chosen_knowing_where_it_is_sent() {
        let novita_chat = "https://api.novita.ai/openai/v1";
        let novita_decide = "https://api.novita.ai/v3/autotrust/v1/decide";
        let other = "https://openrouter.ai/api/v1";
        let sources = |c: Option<&str>, a: Option<&str>, n: Option<&str>| KeySources { classifier_key: c.map(Into::into), api_key: a.map(Into::into), novita_key: n.map(Into::into), ..KeySources::default() };
        let all = sources(Some("own"), Some("api"), Some("novita"));
        // 1. Its own key, always, wherever it is sent and whatever the provider.
        for provider in [Provider::Api, Provider::ClaudeCli, Provider::OpenCodeCli] {
            assert_eq!(all.classifier_key(Some(provider), other, "http://127.0.0.1:9/decide").as_deref(), Some("own"));
        }
        // 2. NOVITA_API_KEY only when the endpoint is on api.novita.ai.
        let novita_and_api = sources(None, Some("api"), Some("novita"));
        assert_eq!(novita_and_api.classifier_key(Some(Provider::Api), novita_chat, novita_decide).as_deref(), Some("novita"));
        assert_eq!(novita_and_api.classifier_key(Some(Provider::ClaudeCli), "", novita_decide).as_deref(), Some("novita"));
        assert_eq!(sources(None, None, Some("novita")).classifier_key(Some(Provider::Api), novita_chat, "https://decide.example.com/v1"), None);
        // 3. REVIEWER_API_KEY only on the API, with the endpoint on the chat API's host.
        let api_only = sources(None, Some("api"), None);
        assert_eq!(api_only.classifier_key(Some(Provider::Api), novita_chat, novita_decide).as_deref(), Some("api"));
        assert_eq!(api_only.classifier_key(Some(Provider::Api), "http://10.0.0.5:8080/v1", "http://10.0.0.5:8080/decide").as_deref(), Some("api"));
        // The same host on another port is another server: never its key.
        assert_eq!(api_only.classifier_key(Some(Provider::Api), "http://10.0.0.5:8080/v1", "http://10.0.0.5:8081/decide"), None);
        assert_eq!(api_only.classifier_key(Some(Provider::Api), "https://localhost:8443/v1", "http://localhost:9000/decide"), None);
        // A review provider that is not known is never the API.
        assert_eq!(api_only.classifier_key(None, novita_chat, novita_decide), None);
        assert_eq!(api_only.classifier_key(Some(Provider::Api), other, novita_decide), None, "another server's key never goes to Novita");
        assert_eq!(api_only.classifier_key(Some(Provider::ClaudeCli), novita_chat, novita_decide), None, "no stated owner under a command-line agent");
        assert_eq!(api_only.classifier_key(Some(Provider::OpenCodeCli), novita_chat, novita_decide), None);
        // None at all.
        assert_eq!(KeySources::default().classifier_key(Some(Provider::Api), novita_chat, novita_decide), None);
        // Read from the flags, else the environment given (not the shell's).
        let env = |k: &str| match k {
            "REVIEWER_CLASSIFIER_KEY" => Some(" ".to_string()),
            "REVIEWER_API_KEY" => Some("api-env".to_string()),
            "NOVITA_API_KEY" => Some("novita-env".to_string()),
            _ => None,
        };
        assert_eq!(KeySources::read(None, None, &env), sources(None, Some("api-env"), Some("novita-env")));
        assert_eq!(KeySources::read(Some("api-flag".into()), Some("own-flag".into()), &env), sources(Some("own-flag"), Some("api-flag"), Some("novita-env")));
        assert_eq!(KeySources::read(None, None, &|_| None).chat_key(), None);
        assert_eq!(sources(None, None, Some("n")).chat_key().as_deref(), Some("n"));
    }

    #[test]
    fn the_decision_model_asked_for_with_no_key_is_refused_before_anything_runs() {
        let asked = Config { classifier: ClassifierConfig { check_with: CheckChoice::Decision, api_key: None, ..ClassifierConfig::default() }, ..config() };
        let e = check_settings(&asked).unwrap_err().to_string();
        assert!(e.contains("--check-with decision") && e.contains("REVIEWER_CLASSIFIER_KEY or NOVITA_API_KEY"), "{e}");
        assert!(classifier(&asked).is_err());
        // A run with these settings fails with the sentence; no model is asked.
        let llm = Fake { seen: Mutex::new(Vec::new()), review: Some(ONE) };
        let failure = run_with(&request(DIFF), &asked, &llm, &mut |_| {}, &|_| {}).unwrap_err();
        assert!(failure.error.contains("needs a key for the decision model"), "{}", failure.error);
        assert!(llm.seen.lock().unwrap().is_empty());
        // auto with no key, or chat, is fine.
        assert!(check_settings(&config()).is_ok());
        let with_key = Config { classifier: ClassifierConfig { api_key: Some("k".into()), ..asked.classifier.clone() }, ..config() };
        assert!(check_settings(&with_key).is_ok());
    }

    #[test]
    fn fake_sources_and_a_fake_classifier_compose_and_only_the_reviewers_findings_are_checked() {
        let llm = Fake { seen: Mutex::new(Vec::new()), review: Some(ONE) };
        let cls = Decides(Mutex::new(Vec::new()));
        let both = format!("{DIFF}{LOCK_ONLY}");
        let r = run_with_models_and_sources(&request(&both), &config(), Models::new(&llm, Some(&cls)), &host(), &[&Osv], &mut |_| {}, &|_| {}).unwrap();
        let got: Vec<(&str, Option<CheckedBy>)> = r.review.findings.iter().map(|f| (f.source.as_str(), f.check.as_ref().map(|c| c.by))).collect();
        assert_eq!(got, [("scan-secrets", None), ("scan-dependencies", None), ("review-changes", Some(CheckedBy::Decision))]);
        // The decision model was asked about the reviewer's finding only.
        assert_eq!(cls.0.lock().unwrap().len(), 1);
        assert!(cls.0.lock().unwrap().iter().all(|q| !q.contains("minimist")));
        assert!(r.usage.stages.contains_key("dependencies"));
        assert_eq!(r.review.findings[1].owasp.as_deref(), Some("A03:2025"));
    }

    const PAY: &str = "diff --git a/src/pay.ts b/src/pay.ts
--- a/src/pay.ts
+++ b/src/pay.ts
@@ -10,3 +10,4 @@ export function pay(order: Order) {
   const total = order.total;
+  transfer(order.to, order.from, total, BANK);
   return total;
 }
";

    /// The repository after the change, in memory: `pay` (lines 8-14) and
    /// the definitions its new line uses, one holding a key.
    struct Repo {
        fail: bool,
    }
    impl SourceFiles for Repo {
        fn list(&self) -> Result<Vec<crate::shared::types::FileEntry>> {
            if self.fail {
                bail!("git ls-tree failed: not a tree");
            }
            Ok(["src/pay.ts", "src/bank.ts", "README.md"].iter().map(|p| crate::shared::types::FileEntry { path: p.to_string(), blob: None, size: 100 }).collect())
        }
        fn read(&self, path: &str) -> Result<Option<String>> {
            Ok(match path {
                "src/pay.ts" => Some("import { transfer, BANK } from \"./bank\";\n\n// Payments.\n\nexport type Order = { total: number; to: string; from: string };\n\n// Pays an order.\nexport function pay(order: Order) {\n  // Checked by the caller.\n  const total = order.total;\n  transfer(order.to, order.from, total, BANK);\n  return total;\n}\n".into()),
                "src/bank.ts" => Some(format!("export const BANK = {{\n  key: \"{}\",\n}};\n\nexport function transfer(from: string, to: string, amount: number, bank: object) {{\n  return amount;\n}}\n", ["AKIA", "IOSFODNN7ABCDEFG"].concat())),
                _ => None,
            })
        }
    }

    #[test]
    fn no_context_is_sent_for_a_file_that_was_dropped_from_its_batch() {
        let list = "diff --git a/src/list.ts b/src/list.ts\n--- a/src/list.ts\n+++ b/src/list.ts\n@@ -1 +1,2 @@\n const a = 1;\n+const b = 2;\n";
        let files = split_diff::parse(&format!("{PAY}{list}"));
        let repo = Repo { fail: false };
        let c = read_contexts(&repo, std::slice::from_ref(&files), &ContextSetting::default(), true);
        let whole = batches::Request { n: 7, files: files.clone(), context: c.per_batch[0].clone(), pieces: c.counts[0], size: Default::default() };
        let had = whole.context.clone().unwrap();
        assert!(had.contains("function `pay`"));
        let without = |file: &str| files.iter().filter(|f| f.path != file).cloned().collect::<Vec<_>>();
        let made = |file: &str, read: Option<&dyn SourceFiles>| smaller(&whole, without(file), c.index.as_ref(), read, |f, c| f.len() + c.map_or(0, str::len));
        let r = made("src/pay.ts", Some(&repo));
        assert_eq!((r.n, r.files.len(), r.context, r.pieces), (7, 1, None, (0, 0)));
        let r = made("src/list.ts", Some(&repo));
        assert!(r.context.as_ref().is_some_and(|t| t.contains("function `pay`") && t.len() <= had.len()) && r.pieces.0 > 0);
        assert_eq!(r.size, budget::Size::new(1 + r.context.unwrap().len(), &r.files));
        // Files that cannot be read again: none, never the dropped file's.
        assert_eq!(made("src/pay.ts", None).context, None);
    }

    const PAY_FINDING: &str = r#"{"findings": [{"file": "src/pay.ts", "line": 11, "severity": "major", "title": "Arguments swapped", "comment": "transfer takes from first.", "suggestion": null}]}"#;

    #[test]
    fn context_reaches_the_review_and_the_check_redacted_with_fakes_for_every_seam() {
        let llm = Fake { seen: Mutex::new(Vec::new()), review: Some(PAY_FINDING) };
        let cls = Decides(Mutex::new(Vec::new()));
        let stages = Mutex::new(Vec::new());
        let r = run_with_files(&request(PAY), &config(), Models::new(&llm, Some(&cls)), &host(), &[&Osv], Some(&Repo { fail: false }), &mut |s| stages.lock().unwrap().push(s.name()), &|_| {}).unwrap();
        assert_eq!(*stages.lock().unwrap(), ["fetching", "splitting", "indexing", "reviewing", "checking", "reporting"]);
        assert!(r.usage.stages.contains_key("indexing"));
        // The review saw the enclosing function and the definitions used, marked.
        let seen = llm.seen.lock().unwrap();
        let user = &seen[0];
        let (diff_end, ctx) = (user.find("</diff>").unwrap(), user.find("<context>").unwrap());
        assert!(diff_end < ctx);
        assert!(user.contains("### src/pay.ts (context, not part of the change)\nThe whole function `pay` the change is in."), "{user}");
        assert!(user.contains("      5 | export function transfer(from: string, to: string, amount: number, bank: object)"), "{user}");
        assert!(user.contains("      2 |   key: \"[REDACTED]\","), "{user}");
        let key = ["AKIA", "IOSFODNN7ABCDEFG"].concat();
        assert!(seen.iter().all(|s| !s.contains(&key)), "a key in a context file is redacted like the diff");
        // The decision model was shown the finding's own context, redacted.
        let asked = cls.0.lock().unwrap();
        assert_eq!(asked.len(), 1);
        assert!(asked[0].contains("<context>") && asked[0].contains("function transfer(from: string, to: string") && !asked[0].contains(&key), "{}", asked[0]);
        // The record's figures.
        let c = r.review.context.clone().unwrap();
        assert_eq!((c.files_indexed, c.symbols, c.left_out, c.truncated_tree, c.error.clone()), (2, 4, 0, false, None));
        assert_eq!(c.pieces, 3, "pay whole, BANK's body, transfer's signature");
        assert_eq!(c.line(), "Context: 3 pieces from 2 indexed files.");
        assert_eq!(r.review.status, Status::Complete);
        // Stored and read back; a review stored before context has none.
        let back: RunResult = serde_json::from_value(serde_json::to_value(&r).unwrap()).unwrap();
        assert_eq!(back.review.context, Some(c));
        let mut old = serde_json::to_value(&r.review).unwrap();
        old.as_object_mut().unwrap().remove("context");
        assert_eq!(serde_json::from_value::<Review>(old).unwrap().context, None);
    }

    #[test]
    fn a_requests_earlier_head_and_findings_are_never_read_from_or_written_to_json() {
        let json = r#"{"source": {"kind": "pull", "repo": "ann/shop", "number": 12, "since": {"head": "main", "earlier": []}}, "guidelines": null, "checks": true}"#;
        let req: Request = serde_json::from_str(json).unwrap();
        assert_eq!(req.source, Source::Pull { repo: "ann/shop".into(), number: 12, since: None });
        let set = Request { source: Source::Pull { repo: "a/b".into(), number: 1, since: Some(Since { head: "f".repeat(40), earlier: Vec::new(), ..Since::default() }) }, guidelines: None, checks: true };
        assert!(!serde_json::to_string(&set).unwrap().contains("since"));
    }

    #[test]
    fn a_requests_folder_is_never_read_from_or_written_to_json() {
        let sent = r#"{"source": {"kind": "diff", "text": "x", "folder": "/etc"}, "guidelines": null, "checks": true}"#;
        let req: Request = serde_json::from_str(sent).unwrap();
        assert_eq!(req.source, Source::Diff { text: "x".into(), folder: None });
        let with = Request { source: Source::Diff { text: "x".into(), folder: Some("/etc".into()) }, guidelines: None, checks: true };
        assert!(!serde_json::to_string(&with).unwrap().contains("etc"));
    }

    #[test]
    fn without_context_the_requests_are_byte_identical_to_the_review_without_it() {
        let prompts = run_prompts::load(&config().prompts_dir);
        let files = split_diff::parse(PAY);
        // The request as the review built it before context: the same
        // guidelines `prepare` chooses for a pasted diff of this file.
        let stacks = detect_stack::detect(&["src/pay.ts"], &Manifests::default());
        let (guidelines, _) = guidelines::resolve(&prompts, None, None, &stacks, false);
        let (_, expected_user) = review_changes::request_with_context(&prompts, &files, &guidelines, None, true);
        // Context off, with files: no stage, no record, the request as before.
        for (c, files) in [(Config { context: ContextSetting { on: false, ..ContextSetting::default() }, ..config() }, Some(&Repo { fail: false } as &dyn SourceFiles)), (config(), None)] {
            let llm = Fake { seen: Mutex::new(Vec::new()), review: Some(PAY_FINDING) };
            let stages = Mutex::new(Vec::new());
            let r = run_with_files(&request(PAY), &c, Models::new(&llm, None), &host(), &[], files, &mut |s| stages.lock().unwrap().push(s.name()), &|_| {}).unwrap();
            assert!(!stages.lock().unwrap().contains(&"indexing") && r.review.context.is_none());
            let seen = llm.seen.lock().unwrap();
            assert_eq!(seen[0], expected_user, "the whole request, byte for byte");
            assert!(seen.iter().all(|s| !s.contains("<context>")));
            // The check's request is exactly the one built without context.
            let f = &r.review.findings[0];
            assert_eq!(seen[1], check_finding::request(&prompts, &Finding { check: None, ..f.clone() }, &split_diff::parse(PAY)).unwrap().1);
        }
    }

    #[test]
    fn an_index_that_cannot_be_built_never_fails_the_review_and_the_record_says_so() {
        let llm = Fake { seen: Mutex::new(Vec::new()), review: Some(PAY_FINDING) };
        let r = run_with_files(&request(PAY), &config(), Models::new(&llm, None), &host(), &[], Some(&Repo { fail: true }), &mut |_| {}, &|_| {}).unwrap();
        assert_eq!(r.review.status, Status::Complete, "the diff was still reviewed in full");
        let c = r.review.context.clone().unwrap();
        assert_eq!(c.error.as_deref(), Some("listing the repository's files: git ls-tree failed: not a tree"));
        assert!(c.line().starts_with("Context: none (the repository could not be indexed"));
        assert!(r.review.skipped.is_empty() && r.review.headline().starts_with("Review complete"));
        assert!(llm.seen.lock().unwrap().iter().all(|s| !s.contains("<context>")));
    }

    #[test]
    fn a_checkout_is_indexed_at_the_head_reviewed_and_the_estimate_and_preview_count_the_context() {
        use std::process::Command;
        let dir = std::env::temp_dir().join(format!("reviewer-pipeline-context-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        let git = |args: &[&str]| assert!(Command::new("git").arg("-C").arg(&dir).args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"]).args(args).output().unwrap().status.success());
        git(&["init", "-q", "-b", "main"]);
        std::fs::write(dir.join("src/bank.rs"), "pub fn transfer(from: u32, to: u32, amount: u64) -> u64 {\n    amount\n}\n").unwrap();
        std::fs::write(dir.join("src/pay.rs"), "pub fn pay() {}\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "one"]);
        git(&["checkout", "-q", "-b", "feat"]);
        std::fs::write(dir.join("src/pay.rs"), "pub fn pay() {\n    transfer(2, 1, 5);\n}\n").unwrap();
        git(&["commit", "-q", "-am", "two"]);
        // The working tree differs from the head: the head is what is indexed.
        std::fs::write(dir.join("src/bank.rs"), "pub fn transfer(changed_on_disk: u8) {}\n").unwrap();
        let req = Request { source: Source::Repo { path: dir.clone(), base: "main".into(), head: Some("feat".into()) }, guidelines: None, checks: true };
        let shown = show_prompt(&req, &config()).unwrap();
        assert!(shown.contains("      1 | pub fn transfer(from: u32, to: u32, amount: u64) -> u64") && !shown.contains("changed_on_disk"), "{shown}");
        assert!(shown.starts_with("Request 1 of 1 (instructions ") && shown.contains("Context: 1 piece from 2 indexed files."), "{shown}");
        let (with, _, used) = estimate_with_context(&req, &config()).unwrap();
        let (without, _, none) = estimate_with_context(&req, &Config { context: ContextSetting { on: false, ..ContextSetting::default() }, ..config() }).unwrap();
        assert!(with.review_input_tokens > without.review_input_tokens && used.unwrap().pieces == 1 && none.is_none());
        // The working tree is what is on disk.
        let tree = Request { source: Source::Repo { path: dir.clone(), base: "main".into(), head: None }, guidelines: None, checks: true };
        std::fs::write(dir.join("src/pay.rs"), "pub fn pay() {\n    transfer(2);\n}\n").unwrap();
        assert!(show_prompt(&tree, &config()).unwrap().contains("pub fn transfer(changed_on_disk: u8)"));
        std::fs::remove_dir_all(&dir).unwrap();
    }


    /// The pull request host, with a tree at its head: `app/q.ts` defines a
    /// `key`, a name the change uses.
    struct TreeHost(Host);
    impl GitHost for TreeHost {
        fn repository(&self, n: &str) -> Result<crate::shared::types::RepoInfo> {
            self.0.repository(n)
        }
        fn open_pulls(&self, n: &str) -> Result<Vec<crate::shared::types::PullRequest>> {
            self.0.open_pulls(n)
        }
        fn pull(&self, n: &str, number: u64) -> Result<crate::shared::types::PullRequest> {
            self.0.pull(n, number)
        }
        fn pull_diff(&self, n: &str, number: u64) -> Result<String> {
            self.0.pull_diff(n, number)
        }
        fn file_at(&self, n: &str, path: &str, git_ref: &str) -> Result<Option<String>> {
            if path == "app/q.ts" {
                self.0.read.lock().unwrap().push(format!("{path}@{git_ref}"));
                return Ok(Some("export const key = \"<b>trusted</b>\";\n".into()));
            }
            self.0.file_at(n, path, git_ref)
        }
        fn post_review(&self, n: &str, number: u64, r: &crate::shared::types::ReviewPost) -> Result<crate::shared::types::PostedReview> {
            self.0.post_review(n, number, r)
        }
        fn tree(&self, _: &str, sha: &str) -> Result<crate::shared::types::Tree> {
            assert_eq!(sha, "head1", "the tree of the pull request's head commit");
            Ok(crate::shared::types::Tree { files: vec![crate::shared::types::FileEntry { path: "app/q.ts".into(), blob: Some("blob-q".into()), size: 38 }], truncated: true })
        }
    }

    #[test]
    fn a_pull_request_is_given_context_from_its_head_commit_and_its_symbols_are_cached_by_content_id() {
        let llm = Fake { seen: Mutex::new(Vec::new()), review: Some(ONE) };
        let host = TreeHost(host());
        let cache = Arc::new(MemoryCache::default());
        let c = Config { context: ContextSetting { cache: Some(cache.clone()), ..ContextSetting::default() }, ..config() };
        let req = Request { source: Source::Pull { repo: "ann/shop".into(), number: 12, since: None }, guidelines: None, checks: false };
        let r = run_with_host(&req, &c, &llm, &host, &mut |_| {}, &|_| {}).unwrap();
        assert!(llm.seen.lock().unwrap()[0].contains("      1 | export const key = \"<b>trusted</b>\";"));
        let used = r.review.context.unwrap();
        assert_eq!((used.files_indexed, used.pieces, used.truncated_tree), (1, 1, true));
        assert!(used.line().ends_with(", the host listed only part of the repository."));
        let kept = cache.get(&index_repository::cache_key("blob-q")).unwrap();
        assert_eq!((kept[0].name.as_str(), kept[0].path.as_str()), ("key", ""), "kept by content and rules, with no path");
        assert!(host.0.read.lock().unwrap().contains(&"app/q.ts@head1".to_string()));
    }

    #[test]
    fn lines_from_a_flag_or_a_profile_win_over_the_file_and_the_record_says_which() {
        use crate::platform::provider::{Decision, Part, Thinking, Ask};
        struct Chance(f64);
        impl Classifier for Chance {
            fn decide(&self, _: &[Part], _: &str, _: &Ask, _: Option<Thinking>) -> Result<crate::platform::provider::Decision> {
                Ok(Decision { probabilities: Ok(vec![1.0 - self.0, self.0]), prompt_tokens: Some(500), completion_tokens: Some(1), thought: false, reasoning: None })
            }
        }
        let llm = Fake { seen: Mutex::new(Vec::new()), review: Some(ONE) };
        let run = |lines: Option<CheckLines>| {
            let config = Config { check_lines: lines, ..config() };
            let r = run_with_models(&request(DIFF), &config, Models::new(&llm, Some(&Chance(0.9))), &config.github(), &mut |_| {}, &|_| {}).unwrap();
            (r.review.findings[1].check.clone().unwrap(), r.usage)
        };
        // The file's lines (70%, 30%): 90% is confirmed.
        let (check, usage) = run(None);
        assert_eq!(check.verdict, Verdict::Confirmed);
        assert_eq!(usage.decision_lines, Some(LinesUsed { confirm_at: 0.7, reject_at: 0.3, source: LinesSource::File }));
        assert_eq!(second_look(&usage).unwrap(), "Second look: decision model autotrust/jev-27b-vl, confirmed at 70%, rejected at 30% (file)");
        // A profile's 95%: 90% is unsure, and the reason names the line used.
        let (check, usage) = run(Some(CheckLines { confirm_at: 0.95, reject_at: 0.3, source: LinesSource::Profile }));
        assert_eq!(check.verdict, Verdict::Unsure);
        assert!(check.reason.contains("between the 30% and 95% lines"), "{}", check.reason);
        assert_eq!(second_look(&usage).unwrap(), "Second look: decision model autotrust/jev-27b-vl, confirmed at 95%, rejected at 30% (profile)");
        // A flag's 92% reject line: rejected.
        let (check, usage) = run(Some(CheckLines::parse("99%", "0.92", ("--confirm-at", "--reject-at"), LinesSource::Flag).unwrap()));
        assert_eq!((check.verdict, usage.decision_lines.unwrap().source), (Verdict::Rejected, LinesSource::Flag));
        // The chat model's check records no lines, and lines it would not use never stop it.
        let r = run_with(&request(DIFF), &config(), &llm, &mut |_| {}, &|_| {}).unwrap();
        let unusable = Config { check_lines: Some(CheckLines { confirm_at: 0.2, reject_at: 0.5, source: LinesSource::Profile }), ..config() };
        let chat = run_with(&request(DIFF), &unusable, &llm, &mut |_| {}, &|_| {}).unwrap();
        assert_eq!((chat.review.status, chat.usage.decision_lines.clone()), (Status::Complete, None));
        assert!(run_with_models(&request(DIFF), &unusable, Models::new(&llm, Some(&Chance(0.9))), &unusable.github(), &mut |_| {}, &|_| {}).unwrap_err().error.contains("must be lower"));
        assert_eq!((r.usage.decision_lines.clone(), second_look(&r.usage)), (None, None));
        // The report says it under the guidelines; usage stored before says nothing.
        let (_, usage) = run(None);
        let md = report_markdown(&r.review, Some(&usage));
        let g = md.find("Guidelines: ").unwrap();
        assert!(md[g..].contains(".\n\nSecond look: decision model autotrust/jev-27b-vl, confirmed at 70%, rejected at 30% (file).\n"), "{md}");
        assert_eq!(report_markdown(&r.review, None), crate::tools::report::markdown(&r.review));
        // Wherever the guidelines' line is, the first line included; at the end when there is none.
        assert_eq!(after_guidelines("Guidelines: x.\nNext\n", "L"), "Guidelines: x.\n\nL.\nNext\n");
        assert_eq!(after_guidelines("# R\n\nGuidelines: x.\n", "L"), "# R\n\nGuidelines: x.\n\nL.\n");
        assert_eq!(after_guidelines("# R\n", "L"), "# R\n\nL.\n");
        assert_eq!(after_guidelines("# R", "L"), "# R\n\nL.\n");
        let old: Usage = serde_json::from_str(r#"{"version":1,"chat_model":"m","by_tool":{},"stages":{},"run_secs":1.0,"prices":null,"cost_usd":0.25}"#).unwrap();
        assert_eq!(old.decision_lines, None);
        assert_eq!(lines_in_force(&config()).unwrap(), (0.7, 0.3, LinesSource::File));
        let flagged = Config { check_lines: Some(CheckLines { confirm_at: 0.9, reject_at: 0.2, source: LinesSource::Flag }), ..config() };
        assert_eq!(lines_in_force(&flagged).unwrap(), (0.9, 0.2, LinesSource::Flag));
        assert_eq!(file_lines(&flagged), (0.7, 0.3));
    }

    /// The guidelines stored on the server, as a store hands them to a run;
    /// records which repository each read named.
    #[derive(Debug)]
    struct Stored {
        reads: Mutex<Vec<Option<String>>>,
        defaults: Vec<(&'static str, &'static str)>,
        repository: Option<&'static str>,
        broken: bool,
    }
    impl guidelines::Store for Stored {
        fn read(&self, repository: Option<&str>) -> Result<guidelines::Overrides> {
            self.reads.lock().unwrap().push(repository.map(str::to_owned));
            if self.broken {
                bail!("the database is down");
            }
            Ok(guidelines::Overrides {
                defaults: self.defaults.iter().map(|(n, t)| (n.to_string(), t.to_string())).collect(),
                repository: self.repository.filter(|_| repository == Some("ann/shop")).map(str::to_owned),
            })
        }
    }

    /// The pull request's host, with no `.reviewer/guidelines.md` anywhere.
    struct Bare(Host);
    impl GitHost for Bare {
        fn repository(&self, r: &str) -> Result<crate::shared::types::RepoInfo> {
            self.0.repository(r)
        }
        fn open_pulls(&self, r: &str) -> Result<Vec<crate::shared::types::PullRequest>> {
            self.0.open_pulls(r)
        }
        fn pull(&self, r: &str, n: u64) -> Result<crate::shared::types::PullRequest> {
            self.0.pull(r, n)
        }
        fn pull_diff(&self, r: &str, n: u64) -> Result<String> {
            self.0.pull_diff(r, n)
        }
        fn file_at(&self, r: &str, path: &str, git_ref: &str) -> Result<Option<String>> {
            if path == guidelines::REPO_FILE {
                return Ok(None);
            }
            self.0.file_at(r, path, git_ref)
        }
        fn post_review(&self, r: &str, n: u64, review: &crate::shared::types::ReviewPost) -> Result<crate::shared::types::PostedReview> {
            self.0.post_review(r, n, review)
        }
    }

    fn stored(defaults: Vec<(&'static str, &'static str)>, repository: Option<&'static str>) -> Arc<Stored> {
        Arc::new(Stored { reads: Mutex::new(Vec::new()), defaults, repository, broken: false })
    }

    #[test]
    fn stored_overrides_reach_the_request_are_recorded_and_change_the_instructions_fingerprint() {
        let store = stored(vec![("react", "- Never fetch in render (ours).")], None);
        let with = Config { guidelines: Some(store.clone()), ..config() };
        let llm = Fake { seen: Mutex::new(Vec::new()), review: Some(r#"{"findings": []}"#) };
        let r = run_with(&request(DIFF), &with, &llm, &mut |_| {}, &|_| {}).unwrap();
        let seen = llm.seen.lock().unwrap();
        assert!(seen[0].contains("React:\n- Never fetch in render (ours).") && !seen[0].contains("Hooks called conditionally"), "{}", seen[0]);
        // The text sits where the guidelines go, before the diff's block.
        assert!(seen[0].find("(ours)").unwrap() < seen[0].find("<diff>").unwrap());
        assert_eq!(r.review.guidelines.overridden, ["react"]);
        assert_eq!(r.prompts.overridden, ["guidelines/react.md"]);
        let plain = run_with(&request(DIFF), &config(), &Fake { seen: Mutex::new(Vec::new()), review: Some(r#"{"findings": []}"#) }, &mut |_| {}, &|_| {}).unwrap();
        assert_ne!(r.prompts.fingerprint, plain.prompts.fingerprint);
        assert!(plain.review.guidelines.overridden.is_empty());
        // A pasted diff names no repository.
        assert_eq!(*store.reads.lock().unwrap(), [None]);
        // The preview is the request that was sent, the diff's block aside.
        let p = preview(&with, &[crate::shared::types::Stack::TypeScript, crate::shared::types::Stack::React], None).unwrap();
        let before = |s: &str| s[..s.find("<diff>").unwrap()].to_string();
        assert_eq!(before(&p.user), before(&seen[0]));
        assert_eq!(p.instructions, r.prompts.fingerprint);
        assert_eq!(p.guidelines.texts, r.review.guidelines.texts);
        // The estimate and the CLI's prompt use them too.
        assert!(show_prompt(&request(DIFF), &with).unwrap().contains("(ours)"));
    }

    #[test]
    fn a_repositorys_stored_guidelines_are_used_only_without_its_own_file() {
        let store = stored(vec![], Some("Stored rule: report SQL."));
        let with = Config { guidelines: Some(store.clone()), ..config() };
        let req = Request { source: Source::Pull { repo: "ann/shop".into(), number: 12, since: None }, guidelines: None, checks: false };
        // The repository has its own file: it wins.
        let llm = Fake { seen: Mutex::new(Vec::new()), review: Some(r#"{"findings": []}"#) };
        let host = Host { read: Mutex::new(Vec::new()), posted: Mutex::new(Vec::new()) };
        let r = run_with_host(&req, &with, &llm, &host, &mut |_| {}, &|_| {}).unwrap();
        assert_eq!(r.review.guidelines.source, GuidelinesSource::Repository);
        assert!(!llm.seen.lock().unwrap()[0].contains("Stored rule"));
        // Without one, the stored guidelines are used, and fold into the fingerprint.
        let llm = Fake { seen: Mutex::new(Vec::new()), review: Some(r#"{"findings": []}"#) };
        let bare = Bare(Host { read: Mutex::new(Vec::new()), posted: Mutex::new(Vec::new()) });
        let r2 = run_with_host(&req, &with, &llm, &bare, &mut |_| {}, &|_| {}).unwrap();
        assert_eq!(r2.review.guidelines.source, GuidelinesSource::RepositoryOverride);
        let seen = llm.seen.lock().unwrap();
        assert!(seen[0].contains("Stored rule: report SQL.") && !seen[0].contains("Hooks called conditionally"));
        assert_ne!(r2.prompts.fingerprint, r.prompts.fingerprint);
        assert_eq!(r2.prompts.overridden, ["guidelines/repository_override"]);
        assert_eq!(*store.reads.lock().unwrap(), [Some("ann/shop".to_string()), Some("ann/shop".to_string())]);
        let p = preview(&with, &[], Some("ann/shop")).unwrap();
        assert_eq!((p.guidelines.source, p.instructions.clone()), (GuidelinesSource::RepositoryOverride, r2.prompts.fingerprint.clone()));
    }

    #[test]
    fn a_run_that_fails_after_its_guidelines_are_chosen_records_their_fingerprint() {
        let store = stored(vec![], Some("Stored rule: report SQL."));
        let with = Config { guidelines: Some(store), ..config() };
        let req = Request { source: Source::Pull { repo: "ann/shop".into(), number: 12, since: None }, guidelines: None, checks: false };
        let bare = || Bare(Host { read: Mutex::new(Vec::new()), posted: Mutex::new(Vec::new()) });
        let done = run_with_host(&req, &with, &Fake { seen: Mutex::new(Vec::new()), review: Some(r#"{"findings": []}"#) }, &bare(), &mut |_| {}, &|_| {}).unwrap();
        // Lines the decision check cannot use fail the run at the checks, after the guidelines were chosen.
        let unusable = Config { check_lines: Some(CheckLines { confirm_at: 0.2, reject_at: 0.5, source: LinesSource::Profile }), ..with.clone() };
        let req_checked = Request { checks: true, ..req.clone() };
        let llm = Fake { seen: Mutex::new(Vec::new()), review: Some(ONE) };
        struct Sure;
        impl Classifier for Sure {
            fn decide(&self, _: &[crate::platform::provider::Part], _: &str, _: &crate::platform::provider::Ask, _: Option<crate::platform::provider::Thinking>) -> Result<crate::platform::provider::Decision> {
                Ok(crate::platform::provider::Decision { probabilities: Ok(vec![0.1, 0.9]), prompt_tokens: Some(1), completion_tokens: Some(1), thought: false, reasoning: None })
            }
        }
        let failed = run_with_models(&req_checked, &unusable, Models::new(&llm, Some(&Sure)), &bare(), &mut |_| {}, &|_| {}).unwrap_err();
        assert!(failed.error.contains("must be lower"), "{}", failed.error);
        assert_eq!((failed.prompts.fingerprint.clone(), failed.prompts.overridden.clone()), (done.prompts.fingerprint.clone(), done.prompts.overridden.clone()));
        // A run that fails before (the change cannot be read) records the files'.
        struct Broken;
        impl GitHost for Broken {
            fn repository(&self, _: &str) -> Result<crate::shared::types::RepoInfo> { bail!("down") }
            fn open_pulls(&self, _: &str) -> Result<Vec<crate::shared::types::PullRequest>> { bail!("down") }
            fn pull(&self, _: &str, _: u64) -> Result<crate::shared::types::PullRequest> { bail!("down") }
            fn pull_diff(&self, _: &str, _: u64) -> Result<String> { bail!("down") }
            fn file_at(&self, _: &str, _: &str, _: &str) -> Result<Option<String>> { bail!("down") }
            fn post_review(&self, _: &str, _: u64, _: &crate::shared::types::ReviewPost) -> Result<crate::shared::types::PostedReview> { bail!("down") }
        }
        let failed = run_with_host(&req, &with, &Fake { seen: Mutex::new(Vec::new()), review: None }, &Broken, &mut |_| {}, &|_| {}).unwrap_err();
        assert!(failed.prompts.overridden.is_empty() && failed.prompts.fingerprint != done.prompts.fingerprint);
    }

    #[test]
    fn stored_guidelines_that_cannot_be_read_fail_the_run_with_a_sentence() {
        let store = Arc::new(Stored { reads: Mutex::new(Vec::new()), defaults: vec![], repository: None, broken: true });
        let with = Config { guidelines: Some(store), ..config() };
        let llm = Fake { seen: Mutex::new(Vec::new()), review: Some(ONE) };
        let failed = run_with(&request(DIFF), &with, &llm, &mut |_| {}, &|_| {}).unwrap_err();
        assert!(failed.error.starts_with("The guidelines stored on this server could not be read, so nothing was sent to a model"), "{}", failed.error);
        assert!(llm.seen.lock().unwrap().is_empty());
        assert!(estimate(&request(DIFF), &with).is_err());
    }

    /// Learnings of `ann/shop`; what was asked for is kept.
    #[derive(Debug)]
    struct Dismissed {
        reads: Mutex<Vec<String>>,
        known: Vec<Learning>,
        broken: bool,
    }
    impl learnings::Store for Dismissed {
        fn read(&self, repository: &str) -> Result<Vec<Learning>> {
            self.reads.lock().unwrap().push(repository.to_string());
            if self.broken {
                bail!("password authentication failed for user reviewer");
            }
            Ok(if repository == "ann/shop" { self.known.clone() } else { Vec::new() })
        }
    }

    /// Confirms every finding, and answers the comparing with this chance
    /// (`None`: no answer).
    struct Compares {
        same: Option<f64>,
        asked: Mutex<Vec<String>>,
    }
    impl Classifier for Compares {
        fn decide(&self, content: &[crate::platform::provider::Part], _: &str, _: &crate::platform::provider::Ask, _: Option<crate::platform::provider::Thinking>) -> Result<crate::platform::provider::Decision> {
            let crate::platform::provider::Part::Text(t) = &content[0];
            let p = if t.contains("</dismissed>") && t.contains("the repository's team") {
                self.asked.lock().unwrap().push(t.clone());
                self.same.ok_or_else(|| anyhow!("the decision endpoint is down"))?
            } else {
                0.9
            };
            Ok(crate::platform::provider::Decision { probabilities: Ok(vec![1.0 - p, p]), prompt_tokens: Some(100), completion_tokens: Some(1), thought: false, reasoning: None })
        }
    }

    /// The host of `Host`, its pull request changing also a file of secrets
    /// and a lock file under an ignored folder.
    struct Legacy;
    impl GitHost for Legacy {
        fn repository(&self, _: &str) -> Result<crate::shared::types::RepoInfo> {
            unreachable!()
        }
        fn open_pulls(&self, _: &str) -> Result<Vec<crate::shared::types::PullRequest>> {
            unreachable!()
        }
        fn pull(&self, name: &str, number: u64) -> Result<crate::shared::types::PullRequest> {
            host().pull(name, number)
        }
        fn pull_diff(&self, _: &str, _: u64) -> Result<String> {
            Ok(format!("{}{}{}", DIFF, LOCK_ONLY.replace("package-lock.json", "legacy/package-lock.json"), DIFF.split("diff --git a/package-lock.json").next().unwrap().replace("app/page.tsx", "legacy/page.tsx")))
        }
        fn file_at(&self, name: &str, path: &str, git_ref: &str) -> Result<Option<String>> {
            host().file_at(name, path, git_ref)
        }
        fn post_review(&self, _: &str, _: u64, _: &crate::shared::types::ReviewPost) -> Result<crate::shared::types::PostedReview> {
            unreachable!()
        }
    }

    #[test]
    fn a_kind_the_team_dismissed_is_held_back_in_its_repository_only_and_never_a_secret() {
        let secret = ["AKIA", "IOSFODNN7ABCDEFG"].concat();
        let known = vec![
            Learning { id: "l-1".into(), title: "XSS".into(), comment: "raw html".into(), reason: format!("sanitised upstream, key {secret}"), ..Default::default() },
            // Even a learning that names the secret finding holds no secret back.
            Learning { id: "l-2".into(), title: "AWS access key".into(), comment: "A secret in the code".into(), ..Default::default() },
        ];
        // The fixture's finding is critical: that one is never held back.
        let major: &'static str = Box::leak(ONE.replace("critical", "major").into_boxed_str());
        let run = |repo: &str, broken: bool, known: Vec<Learning>, model: Option<&Compares>| {
            let store = Arc::new(Dismissed { reads: Mutex::new(Vec::new()), known, broken });
            let config = Config { learnings: Some(store.clone()), ..config() };
            let llm = Fake { seen: Mutex::new(Vec::new()), review: Some(major) };
            let host = Host { read: Mutex::new(Vec::new()), posted: Mutex::new(Vec::new()) };
            let req = Request { source: Source::Pull { repo: repo.into(), number: 12, since: None }, guidelines: None, checks: true };
            let mut stages = Vec::new();
            let r = run_with_models(&req, &config, Models::new(&llm, model.map(|m| m as &dyn Classifier)), &host, &mut |s| stages.push(s.name()), &|_| {}).unwrap();
            let reads = store.reads.lock().unwrap().clone();
            (r, stages, reads)
        };
        let yes = Compares { same: Some(0.95), asked: Mutex::new(Vec::new()) };
        let (r, stages, reads) = run("ann/shop", false, known.clone(), Some(&yes));
        assert_eq!((reads, r.review.status), (vec!["ann/shop".to_string()], Status::Complete));
        assert!(stages.ends_with(&["checking", "learnings", "reporting"]), "{stages:?}");
        let xss = r.review.findings.iter().find(|f| f.title == "XSS").unwrap();
        let applied = r.review.learnings.clone().unwrap();
        assert_eq!(applied.matches.iter().map(|m| (m.finding_id.as_str(), m.learning.as_str())).collect::<Vec<_>>(), [(xss.id.as_str(), "l-1")]);
        // Still in the review; posted are the rest: here the secret.
        let d = draft(&r.review);
        assert_eq!((r.review.findings.len(), d.comments.len(), d.held_back.len()), (2, 1, 1));
        assert_ne!(d.comments[0].finding_id, xss.id);
        // One question, redacted, counted and priced on its own line.
        let asked = yes.asked.lock().unwrap();
        assert!(asked.len() == 1 && asked[0].contains("sanitised upstream") && !asked[0].contains(&secret), "{asked:?}");
        assert_eq!((r.usage.classifier_by_tool["match-learnings"].calls, r.usage.classifier_by_tool["check-finding"].calls), (1, 1));
        assert!((r.usage.classifier_cost_usd.unwrap() - r.usage.classifier_total().prompt_tokens as f64 / 1e6 * config().classifier.price).abs() < 1e-12);
        // A stored review from before learnings loads.
        let mut old = serde_json::to_value(&r.review).unwrap();
        old.as_object_mut().unwrap().remove("learnings");
        assert_eq!(serde_json::from_value::<Review>(old).unwrap().learnings, None);

        // Another repository, no learnings: no question, no stage, no record.
        let (r, stages, _) = run("bob/other", false, known.clone(), Some(&yes));
        assert!(r.review.learnings.is_none() && !stages.contains(&"learnings") && !r.usage.classifier_by_tool.contains_key("match-learnings"));
        assert_eq!(draft(&r.review).comments.len(), 2);

        // No answer to the question: nothing held back, said, and the review is not failed.
        let (r, _, _) = run("ann/shop", false, known.clone(), Some(&Compares { same: None, asked: Mutex::new(Vec::new()) }));
        let d = draft(&r.review);
        assert_eq!((r.review.status, d.comments.len(), d.held_back.len()), (Status::Complete, 2, 0));
        assert!(d.body.contains("1 finding could not be compared with what was dismissed before (the decision endpoint is down), so it was not held back for that."), "{}", d.body);

        // The learnings cannot be read: the same, and the database's words stay in the log.
        let (r, _, _) = run("ann/shop", true, Vec::new(), Some(&yes));
        let d = draft(&r.review);
        assert!(d.comments.len() == 2 && d.body.contains("could not be read") && !d.body.contains("password"), "{}", d.body);

        // No decision model: the same title and tags only, and it says so.
        let mut exact = known.clone();
        exact[0].owasp = xss.owasp.clone();
        exact[0].cwe = xss.cwe.clone();
        let (r, _, _) = run("ann/shop", false, exact, None);
        assert_eq!(r.review.held_back.len(), 1);
        assert!(draft(&r.review).body.contains("Without a decision model"));
    }

    #[test]
    fn a_pasted_diff_and_so_an_evaluation_case_never_reads_learnings() {
        let store = Arc::new(Dismissed { reads: Mutex::new(Vec::new()), known: Vec::new(), broken: true });
        let config = Config { learnings: Some(store.clone()), ..config() };
        let llm = Fake { seen: Mutex::new(Vec::new()), review: Some(ONE) };
        let r = run_with(&request(DIFF), &config, &llm, &mut |_| {}, &|_| {}).unwrap();
        assert!(r.review.learnings.is_none() && store.reads.lock().unwrap().is_empty());
    }

    #[test]
    fn an_ignored_path_is_kept_from_the_model_but_its_secret_and_vulnerable_package_are_still_reported() {
        let rules = ReviewRules { ignore_paths: vec!["legacy/**".into()], min_severity: Some(Severity::Critical), ..ReviewRules::default() };
        let c = Config { rules: Some(rules.clone()), ..config() };
        let req = Request { source: Source::Pull { repo: "ann/shop".into(), number: 12, since: None }, guidelines: None, checks: false };
        let minor: &'static str = r#"{"findings": [{"file": "app/page.tsx", "line": 3, "severity": "minor", "title": "Nit", "comment": "c", "suggestion": null}]}"#;
        let llm = Fake { seen: Mutex::new(Vec::new()), review: Some(minor) };
        let r = run_with_sources(&req, &c, &llm, &Legacy, &[&Osv], &mut |_| {}, &|_| {}).unwrap().review;
        assert!(llm.seen.lock().unwrap().iter().all(|s| !s.contains("legacy/page.tsx")));
        // Listed, by design: the review is complete.
        assert_eq!(r.status, Status::Complete);
        assert!(r.skipped.iter().any(|s| s.file == "legacy/page.tsx" && s.by_design && s.reason == "ignored by this repository's review rules (legacy/**)"), "{:?}", r.skipped);
        let found: Vec<(&str, &str)> = r.findings.iter().map(|f| (f.source.as_str(), f.file.as_str())).collect();
        assert!(found.contains(&(scan_secrets::SOURCE, "legacy/page.tsx")) && found.contains(&(scan_dependencies::SOURCE, "legacy/package-lock.json")), "{found:?}");
        // Held back: the reviewer's minor finding alone, never what the two
        // checks found, whatever its severity. The names post_review keeps
        // for them are the tools' own.
        let held: Vec<&str> = r.findings.iter().filter(|f| r.held(&f.id).is_some()).map(|f| f.source.as_str()).collect();
        assert_eq!(held, [review_changes::SOURCE]);
        for source in [scan_secrets::SOURCE, scan_dependencies::SOURCE] {
            let f = Finding { source: source.into(), severity: Severity::Info, check: None, ..r.findings[0].clone() };
            assert!(post_review::hold_back(&[f], None, Some(&rules), None).is_empty(), "{source}");
        }
        // The rules in force are recorded; a review stored before them loads.
        assert_eq!(r.rules, Some(rules));
        let mut old = serde_json::to_value(&r).unwrap();
        old.as_object_mut().unwrap().retain(|k, _| k != "rules" && k != "held_back");
        let old: Review = serde_json::from_value(old).unwrap();
        assert_eq!((old.rules, old.held_back.len()), (None, 0));
    }

    #[test]
    fn the_default_rules_review_and_post_exactly_as_no_rules() {
        let req = Request { source: Source::Pull { repo: "ann/shop".into(), number: 12, since: None }, guidelines: None, checks: true };
        let run = |rules: Option<ReviewRules>| {
            let llm = Fake { seen: Mutex::new(Vec::new()), review: Some(ONE) };
            let c = Config { rules, context: ContextSetting { on: false, ..ContextSetting::default() }, ..config() };
            let r = run_with_sources(&req, &c, &llm, &Legacy, &[&Osv], &mut |_| {}, &|_| {}).unwrap().review;
            let seen = llm.seen.lock().unwrap().clone();
            (r, seen)
        };
        let (without, asked) = run(None);
        let (with, asked_with) = run(Some(ReviewRules::default()));
        // Without a rule the legacy folder is sent like any other.
        assert!(asked.iter().any(|s| s.contains("legacy/page.tsx")));
        assert_eq!(asked, asked_with);
        assert_eq!(draft(&without), draft(&with));
        assert_eq!(report_markdown(&without, None), report_markdown(&with, None));
        assert_eq!(Review { rules: None, ..with }, without);
    }
}
