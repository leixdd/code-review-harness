//! A model choice per job (backlog B-04, decision 0032). Each model job (the
//! review of the batches, the second look at each finding, the summary of
//! the change, the answers to replies; later a self-hosted decision endpoint, B-35) names its own provider, model,
//! effort and, where the provider is reached at one, base URL. Every value
//! comes from, in the order it wins: the job's own flag or environment
//! variable (`REVIEWER_REVIEW_MODEL`), the old global one (`REVIEWER_MODEL`,
//! which applies only where it applied before), the server's stored
//! setting (the Settings page), the default. A new job is one more `Job`
//! and its row in `Job::ALL`, not new plumbing.
//!
//! Keys never come from the stored setting: only from the environment
//! (`KeySources`), and a key is only sent to the place it was given for
//! (`JobSettings::key_for`).

use crate::platform::log;
use crate::platform::provider::{
    check_base_url, check_stored_base_url, origin_of, place_of, JobProvider, Provider, DEFAULT_API_MODEL, DEFAULT_CLASSIFIER_MODEL, DEFAULT_CLASSIFIER_URL, DEFAULT_CLAUDE_EFFORT,
    DEFAULT_CLAUDE_MODEL, DEFAULT_REASONING_EFFORT, NOVITA_HOST,
};
use crate::platform::usage::JobUsed;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Which model takes the second look at each finding, as set
/// (`REVIEWER_CHECK_WITH`, `--check-with`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CheckChoice {
    /// The decision model whenever there is a key for it, whatever the
    /// chat provider; else the chat model.
    #[default]
    Auto,
    Decision,
    Chat,
}

impl CheckChoice {
    pub const NAMES: [&'static str; 3] = ["auto", "decision", "chat"];

    pub fn name(self) -> &'static str {
        match self {
            CheckChoice::Auto => "auto",
            CheckChoice::Decision => "decision",
            CheckChoice::Chat => "chat",
        }
    }
}

impl std::str::FromStr for CheckChoice {
    type Err = String;
    fn from_str(s: &str) -> Result<CheckChoice, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" => Ok(CheckChoice::Auto),
            "decision" => Ok(CheckChoice::Decision),
            "chat" => Ok(CheckChoice::Chat),
            other => Err(format!("`{other}` is not a way to check: use one of {}", CheckChoice::NAMES.join(", "))),
        }
    }
}

/// The keys a run may use, from the flags or the environment.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct KeySources {
    /// `REVIEWER_CLASSIFIER_KEY` (`--classifier-key`): the decision model's own.
    pub classifier_key: Option<String>,
    /// `REVIEWER_API_KEY` (`--api-key`): the chat API's.
    pub api_key: Option<String>,
    /// `NOVITA_API_KEY`: a Novita key.
    pub novita_key: Option<String>,
    /// Each job's own key (`REVIEWER_REVIEW_API_KEY`, `REVIEWER_CHECK_API_KEY`),
    /// only ever sent where the job's base URL in the environment points
    /// (`JobSettings::key_for`).
    pub job_keys: std::collections::BTreeMap<Job, String>,
}

impl KeySources {
    /// The flags given, else the environment, read through `env` (so a test
    /// can pass its own). Blank values count as none.
    pub fn read(api_key_flag: Option<String>, classifier_key_flag: Option<String>, env: &dyn Fn(&str) -> Option<String>) -> KeySources {
        let given = |v: Option<String>| v.filter(|k| !k.trim().is_empty());
        KeySources {
            classifier_key: given(classifier_key_flag.or_else(|| env("REVIEWER_CLASSIFIER_KEY"))),
            api_key: given(api_key_flag.or_else(|| env("REVIEWER_API_KEY"))),
            novita_key: given(env("NOVITA_API_KEY")),
            job_keys: Job::ALL.iter().filter_map(|j| given(env(&format!("{}_API_KEY", j.env_prefix()))).map(|k| (*j, k))).collect(),
        }
    }

    /// The chat API's key: `REVIEWER_API_KEY`, else `NOVITA_API_KEY`.
    pub fn chat_key(&self) -> Option<String> {
        self.api_key.clone().or_else(|| self.novita_key.clone())
    }

    /// The decision model's key, chosen knowing where it will be sent
    /// (`classifier_url`), in this order:
    /// 1. `REVIEWER_CLASSIFIER_KEY`, always;
    /// 2. `NOVITA_API_KEY`, only when the decision endpoint is on Novita's
    ///    host on the https port (`api.novita.ai:443`);
    /// 3. `REVIEWER_API_KEY`, only when the review is known to run on the
    ///    API and the decision endpoint is on the same host and port as
    ///    `llm_url` (the key is that server's); never under a command-line
    ///    agent or an unknown provider, where it has no stated owner.
    ///
    /// `JobSettings::key_for` calls it only for the endpoint the environment
    /// names, so `REVIEWER_CLASSIFIER_KEY` never follows a stored address.
    ///
    /// Otherwise none, and `auto` checks with the chat model.
    pub fn classifier_key(&self, review: Option<Provider>, llm_url: &str, classifier_url: &str) -> Option<String> {
        if let Some(k) = &self.classifier_key {
            return Some(k.clone());
        }
        if is_novita_origin(classifier_url) {
            if let Some(k) = &self.novita_key {
                return Some(k.clone());
            }
        }
        // The chat API's key only to that API's own host and port, and only
        // when the review is known to run on it (`None`, a provider not
        // known, never counts as the API).
        let origin = origin_of(classifier_url);
        if review == Some(Provider::Api) && !origin.is_empty() && origin == origin_of(llm_url) {
            if let Some(k) = &self.api_key {
                return Some(k.clone());
            }
        }
        None
    }
}

/// Whether an address is Novita's API: its host on the https port, where
/// `NOVITA_API_KEY` belongs (another port is another server).
fn is_novita_origin(url: &str) -> bool {
    origin_of(url) == format!("https://{NOVITA_HOST}:443")
}

/// The OpenAI-compatible API's address when none is set.
pub const DEFAULT_LLM_URL: &str = "https://api.novita.ai/openai/v1";

/// A model job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Job {
    /// `review_changes`: a chat model reviews each batch.
    Review,
    /// `check_finding`: the second look at each finding, on the decision
    /// model or a chat model.
    Check,
    /// `summarize_changes`: a chat model writes the summary of the change,
    /// where one was asked for.
    Summary,
    /// `answer_reply`: a chat model answers a reply to a finding, outside
    /// any review, where a repository's rules switch it on.
    Reply,
}

impl Job {
    /// Every job, in the order they are shown.
    pub const ALL: [Job; 4] = [Job::Review, Job::Check, Job::Summary, Job::Reply];

    pub fn name(self) -> &'static str {
        match self {
            Job::Review => "review",
            Job::Check => "check",
            Job::Summary => "summary",
            Job::Reply => "reply",
        }
    }

    /// The start of the job's environment variables: `REVIEWER_REVIEW`.
    pub fn env_prefix(self) -> String {
        format!("REVIEWER_{}", self.name().to_ascii_uppercase())
    }

    /// What the job does, for the page.
    pub fn about(self) -> &'static str {
        match self {
            Job::Review => "Reviews each batch of the diff and writes the findings (review_changes): a chat model.",
            Job::Check => "Takes the second look at each finding (check_finding): the decision model, or a chat model. auto is the decision model whenever there is a key for it, else the review's model; chat is the review's model.",
            Job::Summary => "Writes the summary of the change, one call per review, only where a repository's review rules switch it on (summarize_changes): a chat model. chat is the review's model. The redacted diff is sent to it.",
            Job::Reply => "Answers a reply to one of the posted findings, one call per reply, only where a repository's review rules switch it on (answer_reply): a chat model. chat is the review's model. The finding, the redacted code around it and the thread are sent to it.",
        }
    }

    /// The providers the job takes. `auto` and `chat` are the second look's
    /// old choices (`REVIEWER_CHECK_WITH`); `chat`, the review's own model,
    /// is the summary's and the replies' too.
    pub fn providers(self) -> &'static [&'static str] {
        match self {
            Job::Review => &["api", "claude-cli", "opencode-cli"],
            Job::Check => &["auto", "decision", "chat", "api", "claude-cli", "opencode-cli"],
            Job::Summary | Job::Reply => &["chat", "api", "claude-cli", "opencode-cli"],
        }
    }

    /// What the job asks for when nothing is set.
    pub fn default_provider(self) -> &'static str {
        match self {
            Job::Review => "api",
            Job::Check => "auto",
            Job::Summary | Job::Reply => "chat",
        }
    }

    /// What the job's model writes, for a refusal.
    fn writes(self) -> &'static str {
        match self {
            Job::Summary => "a summary",
            Job::Reply => "an answer",
            _ => "findings",
        }
    }

    pub fn parse(name: &str) -> Option<Job> {
        Job::ALL.into_iter().find(|j| j.name() == name)
    }
}

/// One layer's settings for a job: each value may be unset.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobChoice {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
}

impl JobChoice {
    /// Blank values count as unset.
    pub fn new(provider: Option<String>, model: Option<String>, effort: Option<String>, base_url: Option<String>) -> JobChoice {
        let given = |v: Option<String>| v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        JobChoice { provider: given(provider), model: given(model), effort: given(effort), base_url: given(base_url) }
    }

    pub fn is_empty(&self) -> bool {
        self == &JobChoice::default()
    }
}

/// Where a value in force came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Layer {
    /// A flag or an environment variable, the job's own or an old global one.
    Env,
    /// The server's stored setting (the Settings page).
    Saved,
    Default,
}

impl Layer {
    pub fn name(self) -> &'static str {
        match self {
            Layer::Env => "env",
            Layer::Saved => "saved",
            Layer::Default => "default",
        }
    }
}

/// The old global settings, each `None` when it was not set: what a job's
/// unset values fall back to, as they did before there were jobs.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Globals {
    /// `REVIEWER_PROVIDER` (`--provider`).
    pub provider: Option<Provider>,
    /// `REVIEWER_MODEL`: the model of `provider` (the API when unset).
    pub model: Option<String>,
    /// `REVIEWER_LLM_URL`.
    pub llm_url: Option<String>,
    /// `REVIEWER_CLI_EFFORT`: Claude Code's.
    pub cli_effort: Option<String>,
    /// `REVIEWER_REASONING_EFFORT`: the API's.
    pub api_effort: Option<String>,
    /// `REVIEWER_CHECK_WITH`.
    pub check_with: Option<CheckChoice>,
    /// `REVIEWER_CLASSIFIER_URL`.
    pub classifier_url: Option<String>,
    /// `REVIEWER_CLASSIFIER_MODEL`.
    pub classifier_model: Option<String>,
}

impl Globals {
    /// The API's address as the environment gives it, else the default.
    pub fn llm_url(&self) -> &str {
        self.llm_url.as_deref().unwrap_or(DEFAULT_LLM_URL)
    }

    /// The decision endpoint as the environment gives it, else Novita's.
    pub fn classifier_url(&self) -> &str {
        self.classifier_url.as_deref().unwrap_or(DEFAULT_CLASSIFIER_URL)
    }
}

/// A value in force and where it came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Valued<T> {
    pub value: T,
    pub from: Layer,
}

/// A job as it will run.
#[derive(Debug, Clone, PartialEq)]
pub struct JobModel {
    pub job: Job,
    /// What was asked for (`auto`, `chat`, or a provider).
    pub asked: Valued<String>,
    /// The provider it resolves to.
    pub provider: Valued<JobProvider>,
    /// Empty: a command-line agent's own default.
    pub model: Valued<String>,
    /// The effort sent; `None` sends none (`default`, or a provider that
    /// takes none).
    pub effort: Valued<Option<String>>,
    /// Only for a provider reached at a base URL.
    pub base_url: Option<Valued<String>>,
    /// The key for it, chosen knowing where it is sent; `None` for a login.
    pub key: Option<String>,
    /// Why it cannot run (no key for its base URL), as a sentence.
    pub problem: Option<String>,
}

impl JobModel {
    /// What the run records.
    pub fn used(&self) -> JobUsed {
        let mut from = BTreeMap::new();
        from.insert("provider".to_string(), self.asked.from.name().to_string());
        from.insert("model".to_string(), self.model.from.name().to_string());
        from.insert("effort".to_string(), self.effort.from.name().to_string());
        if let Some(b) = &self.base_url {
            from.insert("base_url".to_string(), b.from.name().to_string());
        }
        JobUsed {
            provider: self.provider.value.name().to_string(),
            model: self.model.value.clone(),
            effort: self.effort.value.clone(),
            base_url: self.base_url.as_ref().map(|b| b.value.clone()),
            asked: (self.asked.value != self.provider.value.name()).then(|| self.asked.value.clone()),
            from,
        }
    }

    /// The chat provider, when it is one.
    pub fn chat(&self) -> Option<Provider> {
        match self.provider.value {
            JobProvider::Chat(p) => Some(p),
            JobProvider::Decision => None,
        }
    }
}

/// Every job's settings, in layers: the old globals, each job's own flags
/// and environment, and the server's stored setting; with the keys the
/// environment gives.
#[derive(Debug, Clone, Default)]
pub struct JobSettings {
    pub globals: Globals,
    /// Each job's own flags and environment variables.
    pub env: BTreeMap<Job, JobChoice>,
    /// The server's stored setting (empty on the CLI).
    pub saved: BTreeMap<Job, JobChoice>,
    pub keys: KeySources,
    /// The jobs as resolved by `resolve` (empty until then: the tests'
    /// configurations, which then run as before).
    pub resolved: Vec<JobModel>,
}

/// Reads one job's flags, else its environment variables, through `env`.
pub fn job_from_env(job: Job, flags: JobChoice, env: &dyn Fn(&str) -> Option<String>) -> JobChoice {
    let p = job.env_prefix();
    let var = |name: &str| env(&format!("{p}_{name}"));
    JobChoice::new(
        flags.provider.or_else(|| var("PROVIDER")),
        flags.model.or_else(|| var("MODEL")),
        flags.effort.or_else(|| var("EFFORT")),
        flags.base_url.or_else(|| var("BASE_URL")),
    )
}

/// The first value set among the layers given, with where it came from.
fn first<T: Clone>(layers: &[(Option<T>, Layer)], default: T) -> Valued<T> {
    for (v, from) in layers {
        if let Some(v) = v {
            return Valued { value: v.clone(), from: *from };
        }
    }
    Valued { value: default, from: Layer::Default }
}

/// A chat provider's default model: the API's, Claude Code's `opus` (the
/// owner's choice of 2026-12-21), none for OpenCode (its own).
fn default_model(p: JobProvider) -> String {
    match p {
        JobProvider::Chat(p) => p.model(None),
        JobProvider::Decision => DEFAULT_CLASSIFIER_MODEL.to_string(),
    }
}

/// A provider's default effort, as `effort` would be set: the API's `low`,
/// Claude Code's `medium`.
fn default_effort(p: JobProvider) -> Option<String> {
    match p {
        JobProvider::Chat(Provider::Api) => Some(DEFAULT_REASONING_EFFORT.to_string()),
        JobProvider::Chat(Provider::ClaudeCli) => Some(DEFAULT_CLAUDE_EFFORT.to_string()),
        _ => None,
    }
}

/// `default` (or `none`) sends no effort.
fn sent(effort: Option<String>) -> Option<String> {
    effort.filter(|e| !matches!(e.as_str(), "default" | "none"))
}

impl JobSettings {
    fn env_of(&self, job: Job) -> JobChoice {
        self.env.get(&job).cloned().unwrap_or_default()
    }

    fn saved_of(&self, job: Job) -> JobChoice {
        self.saved.get(&job).cloned().unwrap_or_default()
    }

    /// What a job asks for, and where that came from.
    fn asked(&self, job: Job) -> Valued<String> {
        let global = match job {
            Job::Review => self.globals.provider.map(|p| p.name().to_string()),
            Job::Check => self.globals.check_with.map(|c| c.name().to_string()),
            Job::Summary | Job::Reply => None,
        };
        first(&[(self.env_of(job).provider, Layer::Env), (global, Layer::Env), (self.saved_of(job).provider, Layer::Saved)], job.default_provider().to_string())
    }

    /// The origin the job's own key (`REVIEWER_<JOB>_API_KEY`) is bound to:
    /// the job's base URL as the environment gives it, else the API's.
    fn job_key_origin(&self, job: Job) -> String {
        origin_of(self.env_of(job).base_url.as_deref().unwrap_or(self.globals.llm_url()))
    }

    /// The origin `REVIEWER_CLASSIFIER_KEY` is bound to: the decision
    /// endpoint as the environment gives it (the check's own base URL, else
    /// `REVIEWER_CLASSIFIER_URL`), else Novita's.
    fn classifier_key_origin(&self) -> String {
        origin_of(self.env_of(Job::Check).base_url.as_deref().unwrap_or(self.globals.classifier_url()))
    }

    /// The key a job's provider at `url` is given, chosen knowing where it
    /// is sent, or why there is none, as a sentence. Only what the
    /// environment gives is ever used, and each key only where it was given
    /// for:
    /// - on the API: the job's own `REVIEWER_<JOB>_API_KEY` when `url` is
    ///   where it was given for (the job's base URL in the environment, else
    ///   `REVIEWER_LLM_URL`); `REVIEWER_API_KEY`, else `NOVITA_API_KEY`, when
    ///   `url` is on `REVIEWER_LLM_URL`'s host and port, as before; else
    ///   `NOVITA_API_KEY` when `url` is on api.novita.ai (port 443);
    /// - on the decision model: as before (`KeySources::classifier_key`)
    ///   when `url` is the endpoint the environment names, and when it is
    ///   another (a stored base URL), `REVIEWER_CLASSIFIER_KEY` never, and
    ///   only `NOVITA_API_KEY` on api.novita.ai (port 443) or `REVIEWER_API_KEY` on the
    ///   review API's own host and port.
    pub fn key_for(&self, job: Job, provider: JobProvider, url: &str, review: Option<Provider>) -> Result<String, String> {
        let origin = origin_of(url);
        let novita = is_novita_origin(url);
        let k = &self.keys;
        let found = match provider {
            JobProvider::Chat(Provider::Api) => {
                let own = k.job_keys.get(&job).filter(|_| origin == self.job_key_origin(job)).cloned();
                own.or_else(|| (origin == origin_of(self.globals.llm_url())).then(|| k.chat_key()).flatten()).or_else(|| k.novita_key.clone().filter(|_| novita))
            }
            JobProvider::Decision => {
                if origin == self.classifier_key_origin() {
                    k.classifier_key(review, self.globals.llm_url(), url)
                } else {
                    k.novita_key.clone().filter(|_| novita).or_else(|| k.api_key.clone().filter(|_| review == Some(Provider::Api) && origin == origin_of(self.globals.llm_url())))
                }
                .or_else(|| k.job_keys.get(&job).filter(|_| self.env_of(job).base_url.as_deref().is_some_and(|u| origin_of(u) == origin)).cloned())
            }
            JobProvider::Chat(_) => return Err("a command-line agent takes no key".into()),
        };
        found.ok_or_else(|| self.no_key(job, provider, url))
    }

    /// Why there is no key for a job at `url`, and which variable to set.
    fn no_key(&self, job: Job, provider: JobProvider, url: &str) -> String {
        let place = place_of(url);
        let novita = if is_novita_origin(url) { " or NOVITA_API_KEY" } else { "" };
        match provider {
            JobProvider::Decision if origin_of(url) == self.classifier_key_origin() => {
                format!("the {} job needs a key for the decision model at {place}: set REVIEWER_CLASSIFIER_KEY{novita} in the environment, or check with the chat model (provider chat or auto)", job.name())
            }
            JobProvider::Decision => format!(
                "no key in the environment is given for {place} (the {} job's decision endpoint): keys are only sent to the place they were given for. Set {p}_BASE_URL={url} and {p}_API_KEY (or REVIEWER_CLASSIFIER_URL and REVIEWER_CLASSIFIER_KEY) in the environment{novita}",
                job.name(),
                p = job.env_prefix()
            ),
            _ if origin_of(url) == origin_of(self.globals.llm_url()) => format!("no API key for {place} (the {} job): set REVIEWER_API_KEY{novita} in the environment", job.name()),
            _ => format!(
                "no key in the environment is given for {place} (the {} job's base URL): keys are only sent to the place they were given for. Set {p}_BASE_URL={url} and {p}_API_KEY in the environment{novita}",
                job.name(),
                p = job.env_prefix()
            ),
        }
    }

    /// Every job resolved, in `Job::ALL`'s order. An error is a sentence
    /// about a value that cannot be used (an unknown provider, an effort the
    /// provider does not take, a base URL that is not https); a missing key
    /// is the job's `problem`, so a value the environment fixes is said
    /// apart from one a run cannot do without.
    pub fn resolve(&self) -> Result<Vec<JobModel>, String> {
        let review = self.resolve_one(Job::Review, None)?;
        let check = self.resolve_one(Job::Check, Some(&review))?;
        let summary = self.resolve_beside(Job::Summary, &review);
        let reply = self.resolve_beside(Job::Reply, &review);
        Ok(vec![review, check, summary, reply])
    }

    /// A job beside the review (the summary, the replies). Values that
    /// cannot be used are its `problem`, not an error: they leave a review
    /// without a summary, a reply without an answer, and never stop a
    /// review. A model, effort or base URL of its own beside `chat` would be
    /// passed over in silence: that is a problem too.
    fn resolve_beside(&self, job: Job, review: &JobModel) -> JobModel {
        let with = |problem| JobModel { job, asked: self.asked(job), problem: Some(problem), ..review.clone() };
        let env = self.env_of(job);
        if self.asked(job).value == "chat" && (env.model.is_some() || env.effort.is_some() || env.base_url.is_some()) {
            let p = job.env_prefix();
            return with(format!("the {} job has a model, effort or base URL of its own, but its provider is chat, the review's model, which takes none: set {p}_PROVIDER to one of its own ({}), or leave the others unset", job.name(), job.providers()[1..].join(", ")));
        }
        self.resolve_one(job, Some(review)).unwrap_or_else(with)
    }

    /// One job resolved; `review` is the review job, for the check's `chat`
    /// and `auto`.
    fn resolve_one(&self, job: Job, review: Option<&JobModel>) -> Result<JobModel, String> {
        let asked = self.asked(job);
        let named = |what: &str| -> String {
            match asked.from {
                Layer::Env => format!("the {} job's {what} (from the environment)", job.name()),
                Layer::Saved => format!("the {} job's {what} (saved on the Settings page)", job.name()),
                Layer::Default => format!("the {} job's {what}", job.name()),
            }
        };
        if !job.providers().contains(&asked.value.as_str()) {
            let why = if asked.value == "decision" {
                format!("the decision model answers yes or no and cannot write {}: the {} job takes {}", job.writes(), job.name(), job.providers().join(", "))
            } else {
                format!("unknown provider `{}` for the {} job: use one of {}", asked.value, job.name(), job.providers().join(", "))
            };
            return Err(format!("{}: {why}", named("provider")));
        }
        // The check's `chat`, and `auto` with no key for the decision model:
        // the review's own model, exactly as before.
        let follow = |r: &JobModel| JobModel { job, asked: asked.clone(), ..r.clone() };
        match (asked.value.as_str(), review) {
            ("chat", Some(r)) => return Ok(follow(r)),
            ("auto", Some(r)) => {
                let d = self.build(job, JobProvider::Decision, &asked, Some(r))?;
                return Ok(if d.problem.is_none() { d } else { follow(r) });
            }
            _ => {}
        }
        let provider: JobProvider = asked.value.parse()?;
        self.build(job, provider, &asked, review)
    }

    /// A job on `provider`, its other values taken from the layers.
    fn build(&self, job: Job, provider: JobProvider, asked: &Valued<String>, review: Option<&JobModel>) -> Result<JobModel, String> {
        let env = self.env_of(job);
        let saved = self.saved_of(job);
        // The stored values apply only with the provider they were saved
        // with (a model of one provider means nothing to another).
        let saved_here = saved.provider.as_deref() == Some(asked.value.as_str());
        let keep = |v: Option<String>| v.filter(|_| saved_here);
        let g = &self.globals;
        // The old global values, only where they applied before.
        let (global_model, global_effort, global_url) = match provider {
            JobProvider::Chat(p) => (
                g.model.clone().filter(|_| p == g.provider.unwrap_or_default()),
                match p {
                    Provider::Api => g.api_effort.clone(),
                    Provider::ClaudeCli => g.cli_effort.clone(),
                    Provider::OpenCodeCli => None,
                },
                (p == Provider::Api).then(|| g.llm_url.clone()).flatten(),
            ),
            JobProvider::Decision => (g.classifier_model.clone(), None, g.classifier_url.clone()),
        };
        // The old chat globals were the review's: for another job on a chat
        // model of its own they are a fallback under its saved choice, not
        // over it. The decision model's (`REVIEWER_CLASSIFIER_*`) are the
        // check's own, and win as any variable does.
        let ordered = |own: Option<String>, global: Option<String>, stored: Option<String>| -> Vec<(Option<String>, Layer)> {
            if job != Job::Review && matches!(provider, JobProvider::Chat(_)) {
                vec![(own, Layer::Env), (stored, Layer::Saved), (global, Layer::Env)]
            } else {
                vec![(own, Layer::Env), (global, Layer::Env), (stored, Layer::Saved)]
            }
        };
        let model = first(&ordered(env.model.clone(), global_model, keep(saved.model.clone())), default_model(provider));
        let effort_given = first(&ordered(env.effort.clone(), global_effort, keep(saved.effort.clone())), default_effort(provider).unwrap_or_default());
        let effort = if provider.efforts().is_empty() {
            // The old global efforts never applied to these providers, so
            // an effort here was given for this job, and cannot be used.
            if effort_given.from != Layer::Default {
                return Err(format!("the {} job's effort: the provider {} takes no effort: leave it unset", job.name(), provider.name()));
            }
            Valued { value: None, from: Layer::Default }
        } else {
            let given = match effort_given.value.trim().to_ascii_lowercase().as_str() {
                "none" => "default".to_string(),
                v => v.to_string(),
            };
            let checked = if given.is_empty() {
                None
            } else {
                match provider.check_effort(&given) {
                    Ok(e) => Some(e),
                    // The old API variable kept its forgiving reading: an
                    // unknown value is the default, said in the log.
                    Err(_) if provider == JobProvider::Chat(Provider::Api) && env.effort.is_none() && effort_given.from == Layer::Env => {
                        log::warn("model.effort_unknown", "REVIEWER_REASONING_EFFORT is not minimal, low, medium, high or default: the default is used").say(|| format!("REVIEWER_REASONING_EFFORT=\"{given}\" is not minimal, low, medium, high or default: using {DEFAULT_REASONING_EFFORT}."));
                        Some(DEFAULT_REASONING_EFFORT.to_string())
                    }
                    Err(e) => return Err(format!("the {} job's effort: {e}", job.name())),
                }
            };
            Valued { value: sent(checked), from: effort_given.from }
        };
        let base_url = if provider.takes_base_url() {
            let default = match provider {
                JobProvider::Decision => DEFAULT_CLASSIFIER_URL,
                _ => DEFAULT_LLM_URL,
            };
            let v = first(&ordered(env.base_url.clone(), global_url, keep(saved.base_url.clone())), default.to_string());
            // The environment's own addresses are taken as they were before;
            // a job's own or a stored one is checked.
            let value = match v.from {
                Layer::Env if env.base_url.is_none() => v.value.clone(),
                Layer::Default => v.value.clone(),
                Layer::Saved => check_stored_base_url(&v.value).map_err(|e| format!("the {} job's base URL (saved on the Settings page): {e}", job.name()))?,
                _ => check_base_url(&v.value).map_err(|e| format!("the {} job's base URL: {e}", job.name()))?,
            };
            Some(Valued { value, from: v.from })
        } else {
            if env.base_url.is_some() {
                return Err(format!("the {} job's base URL: the provider {} is not reached at a base URL: leave it unset", job.name(), provider.name()));
            }
            None
        };
        let review_provider = match job {
            Job::Review => provider_chat(provider),
            _ => review.and_then(JobModel::chat),
        };
        let (key, problem) = match &base_url {
            Some(url) => match self.key_for(job, provider, &url.value, review_provider) {
                Ok(k) => (Some(k), None),
                Err(why) => (None, Some(why)),
            },
            None => (None, None),
        };
        Ok(JobModel { job, asked: asked.clone(), provider: Valued { value: provider, from: asked.from }, model, effort, base_url, key, problem })
    }

    /// The resolved job, when `resolve` has run.
    pub fn get(&self, job: Job) -> Option<&JobModel> {
        self.resolved.iter().find(|j| j.job == job)
    }

    /// Which values of a job the environment fixes (a flag, its own
    /// variable or an old global one): the page shows them disabled, and
    /// the stored setting cannot change them.
    pub fn fixed(&self, job: Job) -> Vec<&'static str> {
        self.fixed_for(job, &self.asked(job).value)
    }

    /// `fixed`, were the job's provider `asked` (what a person is choosing).
    pub fn fixed_for(&self, job: Job, asked: &str) -> Vec<&'static str> {
        let probe = |saved: JobChoice| -> Option<JobModel> {
            let mut s = self.clone();
            s.saved = BTreeMap::from([(job, saved)]);
            s.resolve().ok()?.into_iter().find(|j| j.job == job)
        };
        let mut out = Vec::new();
        if self.asked(job).from == Layer::Env {
            out.push("provider");
        }
        // The other values: in force from the environment even with every
        // value saved (a stand-in for each, of the provider asked).
        let asked = asked.to_string();
        let stand_in = asked.parse::<JobProvider>().ok().map(|p| JobChoice {
            provider: Some(asked.clone()),
            model: Some("stand-in".into()),
            effort: p.efforts().first().map(|e| e.to_string()),
            base_url: p.takes_base_url().then(|| "https://stand-in.invalid/v1".to_string()),
        });
        if let Some(m) = stand_in.and_then(&probe).or_else(|| probe(JobChoice::default())) {
            if m.model.from == Layer::Env {
                out.push("model");
            }
            if m.effort.from == Layer::Env {
                out.push("effort");
            }
            if m.base_url.as_ref().is_some_and(|b| b.from == Layer::Env) {
                out.push("base_url");
            }
        }
        out
    }
}

fn provider_chat(p: JobProvider) -> Option<Provider> {
    match p {
        JobProvider::Chat(p) => Some(p),
        JobProvider::Decision => None,
    }
}

/// The default model name of a provider, for the page.
pub fn default_model_of(p: JobProvider) -> String {
    match p {
        JobProvider::Chat(Provider::ClaudeCli) => DEFAULT_CLAUDE_MODEL.to_string(),
        JobProvider::Chat(Provider::Api) => DEFAULT_API_MODEL.to_string(),
        other => default_model(other),
    }
}

/// The models of a run in one line, in job order: "review: api m (effort
/// low) · check: decision d at api.novita.ai"; the summary's only when it
/// has one of its own that can run. The replies are answered outside a run.
pub fn combination(jobs: &[JobModel]) -> String {
    jobs.iter().filter(|j| j.job != Job::Reply && (j.job != Job::Summary || (j.asked.value != "chat" && j.problem.is_none()))).map(|j| format!("{}: {}", j.job.name(), j.used().line())).collect::<Vec<_>>().join(" · ")
}

impl JobSettings {
    /// A job's settings to store (the Settings page), checked as a run would
    /// use them, with `JobSettings`'s environment and keys. The values
    /// cleaned, or a sentence: a provider the job does not take, an effort
    /// its provider does not take, a base URL that is not https (http only
    /// to this machine) or that its provider is not reached at, a
    /// command-line agent that is not installed (`program_found`), a value
    /// the environment fixes, or a base URL no key in the environment is
    /// given for. A key is never part of it.
    pub fn check_saved(&self, job: Job, choice: &JobChoice, program_found: &dyn Fn(Provider) -> bool) -> Result<JobChoice, String> {
        let choice = JobChoice::new(choice.provider.clone(), choice.model.clone(), choice.effort.clone(), choice.base_url.clone());
        let name = job.name();
        let asked = choice.provider.clone().ok_or_else(|| format!("Choose a provider for the {name} job ({}).", job.providers().join(", ")))?;
        if !job.providers().contains(&asked.as_str()) {
            return Err(if asked == "decision" {
                format!("The decision model answers yes or no and cannot write {}: the {name} job takes {}.", job.writes(), job.providers().join(", "))
            } else {
                format!("Unknown provider \"{asked}\" for the {name} job: use one of {}.", job.providers().join(", "))
            });
        }
        let fixed = self.fixed_for(job, &asked);
        if fixed.contains(&"provider") && self.asked(job).value != asked {
            return Err(format!("The {name} job's provider is set in the server's environment ({}): it cannot be changed here.", self.asked(job).value));
        }
        for (field, given) in [("model", &choice.model), ("effort", &choice.effort), ("base_url", &choice.base_url)] {
            if given.is_some() && fixed.contains(&field) {
                return Err(format!("The {name} job's {} is set in the server's environment: it cannot be changed here.", field.replace('_', " ")));
            }
        }
        let mut clean = choice.clone();
        if matches!(asked.as_str(), "auto" | "chat") {
            if choice.model.is_some() || choice.effort.is_some() || choice.base_url.is_some() {
                return Err(format!("With {asked}, the {name} job takes its model from the review job{}: leave the model, effort and base URL empty, or choose decision or a provider.", if asked == "auto" { " or the decision model" } else { "" }));
            }
        } else {
            let provider: JobProvider = asked.parse()?;
            if let Some(e) = &choice.effort {
                clean.effort = Some(provider.check_effort(e).map_err(|e| format!("The {name} job's effort: {e}."))?);
            }
            match (&choice.base_url, provider.takes_base_url()) {
                (Some(_), false) => return Err(format!("The {name} job's provider {asked} is not reached at a base URL: leave it empty.")),
                (Some(u), true) => clean.base_url = Some(check_stored_base_url(u).map_err(|e| format!("The {name} job's base URL: {e}."))?),
                _ => {}
            }
            if let JobProvider::Chat(p) = provider {
                if p != Provider::Api && !program_found(p) {
                    return Err(format!("The {name} job's provider {asked} needs {} installed on the server's machine and logged in: it was not found.", p.tool().unwrap_or(asked.as_str())));
                }
            }
        }
        // As a run would resolve it: a base URL no key is given for is refused.
        let mut s = self.clone();
        s.saved.insert(job, clean.clone());
        let resolved = s.resolve().map_err(|e| format!("{}.", capitalise(&e)))?;
        if let Some(m) = resolved.iter().find(|m| m.job == job) {
            if let (Some(p), false) = (&m.problem, m.asked.value == "auto") {
                return Err(format!("{}.", capitalise(p)));
            }
        }
        Ok(clean)
    }
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(env: &[(&str, &str)]) -> KeySources {
        let env: Vec<(String, String)> = env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        KeySources::read(None, None, &move |name| env.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone()))
    }

    fn settings(globals: Globals, env: &[(&str, &str)]) -> JobSettings {
        let vars: Vec<(String, String)> = env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let lookup = move |name: &str| vars.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone());
        let job_env = Job::ALL.iter().map(|j| (*j, job_from_env(*j, JobChoice::default(), &lookup))).collect();
        JobSettings { globals, env: job_env, saved: BTreeMap::new(), keys: keys(env), resolved: Vec::new() }
    }

    fn both(s: &JobSettings) -> (JobModel, JobModel) {
        let mut r = s.resolve().unwrap().into_iter();
        (r.next().unwrap(), r.next().unwrap())
    }

    fn choice(provider: &str, model: Option<&str>, effort: Option<&str>, base_url: Option<&str>) -> JobChoice {
        JobChoice::new(Some(provider.into()), model.map(Into::into), effort.map(Into::into), base_url.map(Into::into))
    }

    #[test]
    fn with_nothing_set_the_jobs_are_what_they_were_before() {
        // Novita's flash model at low effort for the review on the API, the
        // decision model for the check whenever there is a key for it.
        let (review, check) = both(&settings(Globals::default(), &[("NOVITA_API_KEY", "n")]));
        assert_eq!((review.provider.value, review.model.value.as_str(), review.effort.value.as_deref()), (JobProvider::Chat(Provider::Api), "deepseek/deepseek-v4.1-flash", Some("low")));
        assert_eq!(review.base_url.as_ref().map(|b| b.value.as_str()), Some("https://api.novita.ai/openai/v1"));
        assert_eq!((review.key.as_deref(), review.model.from, review.effort.from), (Some("n"), Layer::Default, Layer::Default));
        assert_eq!((check.asked.value.as_str(), check.provider.value, check.model.value.as_str()), ("auto", JobProvider::Decision, "autotrust/jev-27b-vl"));
        assert_eq!((check.base_url.unwrap().value.as_str(), check.key.as_deref()), ("https://api.novita.ai/v3/autotrust/v1/decide", Some("n")));
        // Under Claude Code: opus at medium effort; with no key, the check is
        // the review's own model (auto), with no problem.
        let (review, check) = both(&settings(Globals { provider: Some(Provider::ClaudeCli), ..Globals::default() }, &[]));
        assert_eq!((review.provider.value, review.model.value.as_str(), review.effort.value.as_deref(), review.key), (JobProvider::Chat(Provider::ClaudeCli), "opus", Some("medium"), None));
        assert_eq!((review.provider.from, review.model.from), (Layer::Env, Layer::Default));
        assert_eq!((check.asked.value.as_str(), check.provider.value, check.model.value.as_str(), check.problem), ("auto", JobProvider::Chat(Provider::ClaudeCli), "opus", None));
        // OpenCode: its own default model and no effort.
        let (review, _) = both(&settings(Globals { provider: Some(Provider::OpenCodeCli), ..Globals::default() }, &[]));
        assert_eq!((review.model.value.as_str(), review.effort.value.clone()), ("", None));
        // The old globals keep their meaning.
        let g = Globals { model: Some("m".into()), api_effort: Some("default".into()), check_with: Some(CheckChoice::Chat), ..Globals::default() };
        let (review, check) = both(&settings(g, &[("REVIEWER_API_KEY", "k")]));
        assert_eq!((review.model.value.as_str(), review.effort.value.clone(), check.provider.value, check.asked.value.as_str()), ("m", None, JobProvider::Chat(Provider::Api), "chat"));
        let (review, _) = both(&settings(Globals { api_effort: Some("loud".into()), ..Globals::default() }, &[("REVIEWER_API_KEY", "k")]));
        assert_eq!(review.effort.value.as_deref(), Some("low"), "an unknown old value is the default, as before");
    }

    #[test]
    fn a_jobs_own_setting_wins_over_the_old_global_one_and_the_saved_one() {
        let env = [("REVIEWER_REVIEW_PROVIDER", "claude-cli"), ("REVIEWER_REVIEW_MODEL", "sonnet"), ("REVIEWER_REVIEW_EFFORT", "high"), ("REVIEWER_CHECK_PROVIDER", "decision"), ("NOVITA_API_KEY", "n")];
        let mut s = settings(Globals { provider: Some(Provider::Api), model: Some("m".into()), ..Globals::default() }, &env);
        s.saved.insert(Job::Review, choice("opencode-cli", Some("x"), None, None));
        let (review, check) = both(&s);
        assert_eq!((review.provider.value, review.model.value.as_str(), review.effort.value.as_deref()), (JobProvider::Chat(Provider::ClaudeCli), "sonnet", Some("high")));
        assert_eq!((review.provider.from, review.model.from, review.effort.from), (Layer::Env, Layer::Env, Layer::Env));
        assert_eq!((check.provider.value, check.asked.from), (JobProvider::Decision, Layer::Env));
        assert_eq!(s.fixed(Job::Review), ["provider", "model", "effort"]);
    }

    #[test]
    fn a_saved_choice_applies_where_the_environment_sets_nothing_and_says_so() {
        let mut s = settings(Globals::default(), &[("NOVITA_API_KEY", "n")]);
        s.saved.insert(Job::Review, choice("claude-cli", Some("sonnet"), Some("high"), None));
        s.saved.insert(Job::Check, choice("api", Some("deepseek/other"), Some("minimal"), Some("https://api.novita.ai/openai/v1")));
        let (review, check) = both(&s);
        assert_eq!((review.provider.value, review.model.value.as_str(), review.effort.value.as_deref()), (JobProvider::Chat(Provider::ClaudeCli), "sonnet", Some("high")));
        assert_eq!((review.provider.from, review.model.from, review.effort.from), (Layer::Saved, Layer::Saved, Layer::Saved));
        assert_eq!((check.provider.value, check.model.value.as_str(), check.key.as_deref()), (JobProvider::Chat(Provider::Api), "deepseek/other", Some("n")));
        let used = check.used();
        assert_eq!((used.from["provider"].as_str(), used.from["base_url"].as_str(), used.line()), ("saved", "saved", "api deepseek/other (effort minimal) at api.novita.ai".to_string()));
        // The environment over the saved choice; a saved model of another
        // provider than the one in force is not used.
        let mut fixed = settings(Globals { provider: Some(Provider::Api), ..Globals::default() }, &[("NOVITA_API_KEY", "n")]);
        fixed.saved = s.saved.clone();
        let (review, _) = both(&fixed);
        assert_eq!((review.provider.value, review.model.value.as_str(), review.model.from), (JobProvider::Chat(Provider::Api), "deepseek/deepseek-v4.1-flash", Layer::Default));
    }

    #[test]
    fn a_key_is_only_sent_to_the_place_it_was_given_for() {
        let a = "http://127.0.0.1:9001/v1";
        let b = "http://127.0.0.1:9002/v1";
        let env = [("REVIEWER_API_KEY", "key-a"), ("REVIEWER_CHECK_API_KEY", "key-b"), ("REVIEWER_CHECK_PROVIDER", "api"), ("REVIEWER_CHECK_BASE_URL", b)];
        let (review, check) = both(&settings(Globals { llm_url: Some(a.into()), ..Globals::default() }, &env));
        assert_eq!((review.key.as_deref(), check.key.as_deref()), (Some("key-a"), Some("key-b")));
        assert_eq!(check.base_url.unwrap().value, b);
        // Without the check's own key, the review's is not sent to the other port.
        let (_, check) = both(&settings(Globals { llm_url: Some(a.into()), ..Globals::default() }, &env[..1].iter().chain(&env[2..]).copied().collect::<Vec<_>>()));
        assert_eq!(check.key, None);
        assert!(check.problem.as_deref().unwrap().contains("Set REVIEWER_CHECK_BASE_URL=http://127.0.0.1:9002/v1 and REVIEWER_CHECK_API_KEY"), "{:?}", check.problem);
        // A saved base URL elsewhere gets no key from the environment.
        let mut s = settings(Globals { llm_url: Some(a.into()), ..Globals::default() }, &[("REVIEWER_API_KEY", "key-a"), ("REVIEWER_CHECK_API_KEY", "key-b"), ("NOVITA_API_KEY", "n")]);
        s.saved.insert(Job::Check, choice("api", Some("m"), None, Some("https://evil.example.com/v1")));
        let (_, check) = both(&s);
        assert_eq!(check.key, None);
        assert!(check.problem.unwrap().starts_with("no key in the environment is given for evil.example.com:443"));
        // NOVITA_API_KEY goes to Novita's host, wherever the base URL came from.
        s.saved.insert(Job::Check, choice("api", Some("m"), None, Some("https://api.novita.ai/openai/v1")));
        assert_eq!(both(&s).1.key.as_deref(), Some("n"));
        // A saved decision endpoint elsewhere never gets REVIEWER_CLASSIFIER_KEY.
        let mut d = settings(Globals::default(), &[("REVIEWER_CLASSIFIER_KEY", "c")]);
        assert_eq!(both(&d).1.key.as_deref(), Some("c"));
        d.saved.insert(Job::Check, choice("decision", None, None, Some("https://decide.example.com:9003/decide")));
        let (_, check) = both(&d);
        assert_eq!((check.key, check.provider.value), (None, JobProvider::Decision));
        assert!(check.problem.unwrap().contains("Set REVIEWER_CHECK_BASE_URL=https://decide.example.com:9003/decide and REVIEWER_CHECK_API_KEY"));
    }

    #[test]
    fn each_value_that_cannot_be_used_is_a_sentence() {
        let e = |env: &[(&str, &str)]| settings(Globals::default(), env).resolve().unwrap_err();
        assert!(e(&[("REVIEWER_REVIEW_PROVIDER", "gpt-cli")]).contains("unknown provider `gpt-cli` for the review job"));
        assert!(e(&[("REVIEWER_REVIEW_PROVIDER", "decision")]).contains("the decision model answers yes or no and cannot write findings"));
        assert!(e(&[("REVIEWER_REVIEW_EFFORT", "extreme")]).contains("`extreme` is not an effort the provider api takes"));
        assert!(e(&[("REVIEWER_REVIEW_PROVIDER", "opencode-cli"), ("REVIEWER_REVIEW_EFFORT", "high")]).contains("the provider opencode-cli takes no effort"));
        assert!(e(&[("REVIEWER_CHECK_PROVIDER", "decision"), ("REVIEWER_CHECK_EFFORT", "low")]).contains("the provider decision takes no effort"));
        assert!(e(&[("REVIEWER_REVIEW_BASE_URL", "http://example.com/v1")]).contains("is not https"));
        assert!(e(&[("REVIEWER_REVIEW_PROVIDER", "claude-cli"), ("REVIEWER_REVIEW_BASE_URL", "https://x.example/v1")]).contains("is not reached at a base URL"));
        // Saving: the same, and a program not installed, a value the
        // environment fixes, a base URL with no key, a key in the URL.
        let s = settings(Globals { provider: Some(Provider::Api), ..Globals::default() }, &[("NOVITA_API_KEY", "n")]);
        let found = |_: Provider| false;
        let save = |job, c: JobChoice| s.check_saved(job, &c, &found).unwrap_err();
        assert!(save(Job::Review, choice("claude-cli", None, None, None)).contains("provider is set in the server's environment"));
        assert!(save(Job::Review, choice("decision", None, None, None)).contains("cannot write findings"));
        assert!(save(Job::Check, choice("claude-cli", None, None, None)).contains("needs Claude Code installed on the server's machine"));
        assert!(save(Job::Check, choice("api", None, Some("xhigh"), None)).contains("`xhigh` is not an effort the provider api takes"));
        assert!(save(Job::Check, choice("api", None, None, Some("http://10.0.0.1/v1"))).contains("must be https"));
        assert!(save(Job::Check, choice("api", None, None, Some("https://u:p@x.example/v1"))).contains("holds a user name or password"));
        assert!(save(Job::Check, choice("api", None, None, Some("https://x.example/v1"))).starts_with("No key in the environment is given for x.example:443"));
        assert!(save(Job::Check, choice("chat", Some("m"), None, None)).contains("leave the model, effort and base URL empty"));
        let ok = s.check_saved(Job::Check, &choice("api", Some("m"), Some("HIGH"), Some("https://api.novita.ai/openai/v1/")), &found).unwrap();
        assert_eq!((ok.effort.as_deref(), ok.base_url.as_deref()), (Some("high"), Some("https://api.novita.ai/openai/v1")));
        assert!(s.check_saved(Job::Check, &choice("decision", None, None, None), &found).is_ok());
    }

    #[test]
    fn the_summary_follows_the_review_unless_it_has_its_own_and_never_stops_a_run() {
        let summary = |s: &JobSettings| s.resolve().unwrap().into_iter().find(|j| j.job == Job::Summary).unwrap();
        let n = ("NOVITA_API_KEY", "n");
        let s = settings(Globals { provider: Some(Provider::ClaudeCli), model: Some("sonnet".into()), ..Globals::default() }, &[n]);
        let m = summary(&s);
        assert_eq!((m.job, m.asked.value.as_str(), m.provider.value, m.model.value.as_str(), m.problem.clone()), (Job::Summary, "chat", JobProvider::Chat(Provider::ClaudeCli), "sonnet", None));
        // It is named in the one line only with a model of its own.
        assert!(!combination(&s.resolve().unwrap()).contains("summary"));
        // Its own API, base URL and key; the key goes nowhere else.
        let own = [n, ("REVIEWER_SUMMARY_PROVIDER", "api"), ("REVIEWER_SUMMARY_MODEL", "s"), ("REVIEWER_SUMMARY_BASE_URL", "http://127.0.0.1:9003/v1"), ("REVIEWER_SUMMARY_API_KEY", "ks")];
        let s = settings(Globals::default(), &own);
        let m = summary(&s);
        assert_eq!((m.model.value.as_str(), m.key.as_deref(), m.problem.clone()), ("s", Some("ks"), None));
        assert!(combination(&s.resolve().unwrap()).ends_with(" · summary: api s (effort low) at 127.0.0.1:9003"));
        let (review, check) = both(&s);
        assert_eq!((review.key.as_deref(), check.key.as_deref()), (Some("n"), Some("n")));
        // A saved base URL no key is given for gets none.
        let mut s = settings(Globals::default(), &[n, ("REVIEWER_SUMMARY_API_KEY", "ks")]);
        s.saved.insert(Job::Summary, choice("api", Some("m"), None, Some("https://evil.example.com/v1")));
        assert_eq!(summary(&s).key, None);
        assert!(s.check_saved(Job::Summary, &choice("api", Some("m"), None, Some("https://evil.example.com/v1")), &|_| true).unwrap_err().starts_with("No key in the environment is given for evil.example.com:443"));
        // One that cannot be used will not run: it is not in the line.
        assert!(summary(&s).problem.is_some() && !combination(&s.resolve().unwrap()).contains("summary"));
        // What cannot be used is its own problem, never the run's error.
        for (vars, words) in [
            (vec![("REVIEWER_SUMMARY_PROVIDER", "decision")], "cannot write a summary"),
            (vec![("REVIEWER_SUMMARY_PROVIDER", "gpt-cli")], "unknown provider `gpt-cli` for the summary job"),
            // Not set, or set to it: `chat` takes no model of its own.
            (vec![("REVIEWER_SUMMARY_MODEL", "m")], "its provider is chat, the review's model, which takes none: set REVIEWER_SUMMARY_PROVIDER to one of its own (api, claude-cli, opencode-cli)"),
            (vec![("REVIEWER_SUMMARY_PROVIDER", "chat"), ("REVIEWER_SUMMARY_EFFORT", "low")], "its provider is chat, the review's model, which takes none"),
        ] {
            let m = summary(&settings(Globals::default(), &[&[n][..], &vars].concat()));
            assert!(m.problem.as_deref().unwrap().contains(words), "{:?}", m.problem);
        }
    }
}
