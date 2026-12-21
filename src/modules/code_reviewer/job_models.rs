//! Models per job (backlog B-04, decision 0032): the Settings page's stored
//! choice of provider, model, effort and base URL for each model job
//! (`settings.job_models`, migration 1007), put under the server's
//! environment and the defaults when each review starts, and shown as
//! `job_models` in `GET /api/settings`. Keys never pass through here: they
//! come only from the server's environment (`pipeline::KeySources`).

use super::{db, model, ReviewerState};
use crate::pipeline::jobs::{self, From, JobModel};
use crate::pipeline::{self, Config, Job, JobSettings};
use crate::platform::provider::{program_found, JobProvider, Provider, DEFAULT_CLASSIFIER_URL};
use serde_json::{json, Value};

/// The server's job settings with the stored choice read now; a sentence
/// when it cannot be read.
pub async fn settings_now(state: &ReviewerState) -> Result<JobSettings, String> {
    let stored = db::job_models(&state.pool).await.map_err(|e| {
        eprintln!("reading the models per job failed: {e}");
        "The models per job could not be read from the settings, so the review was not started on models it was not set to use.".to_string()
    })?;
    let mut s = state.config.jobs.clone();
    s.saved = model::saved_jobs(&stored).map_err(|e| format!("The models per job could not be read: {e}."))?;
    Ok(s)
}

/// The settings a review started now runs with: the stored models per job
/// under the environment's, resolved with the keys the environment gives;
/// then the decision check's lines for the decision model in force (the
/// flag, else its profile, else the instruction file's). A sentence when a
/// job cannot run (no key for its base URL, the stored choice unreadable):
/// the review fails with it rather than run on other models than set.
pub async fn config_for_review(state: &ReviewerState) -> Result<Config, String> {
    config_with_saved(state, true).await
}

/// `config_for_review`; without `need_keys`, a job with no key is not
/// refused (what the Calibration page shows).
pub async fn config_with_saved(state: &ReviewerState, need_keys: bool) -> Result<Config, String> {
    let mut config = state.config.clone();
    config.jobs = settings_now(state).await?;
    pipeline::apply_jobs(&mut config, need_keys).map_err(|e| capitalise(&format!("{e:#}.")))?;
    config.check_lines = super::calibration::lines_for(state, &config.classifier.model).await;
    Ok(config)
}

/// Whether a command-line agent's program can be started on this machine.
pub fn found(config: &Config) -> impl Fn(Provider) -> bool + '_ {
    move |p| match p {
        Provider::ClaudeCli => program_found(&config.cli.claude_bin),
        Provider::OpenCodeCli => program_found(&config.cli.opencode_bin),
        Provider::Api => true,
    }
}

fn valued_from(f: From) -> &'static str {
    f.name()
}

fn in_force(m: &JobModel) -> Value {
    let mut from = json!({
        "provider": valued_from(m.asked.from),
        "model": valued_from(m.model.from),
        "effort": valued_from(m.effort.from),
    });
    if let Some(b) = &m.base_url {
        from["base_url"] = json!(valued_from(b.from));
    }
    json!({
        "asked": m.asked.value,
        "provider": m.provider.value.name(),
        "model": m.model.value,
        "effort": m.effort.value,
        "base_url": m.base_url.as_ref().map(|b| &b.value),
        "from": from,
        "line": m.used().line(),
    })
}

/// What `GET /api/settings` says about the models per job: for each job,
/// what it does, the providers it takes, what is in force and where each
/// value came from (`env`, `saved`, `default`), the stored choice, the
/// values the environment fixes (the page shows them disabled), and why it
/// cannot run if it cannot; and for each provider, the efforts it takes,
/// whether it has a base URL, its defaults and, for a command-line agent,
/// whether it is installed. Never a key; whether one is given is said only
/// as a problem.
pub fn json(s: &JobSettings, config: &Config) -> Value {
    let resolved = s.resolve();
    let is_found = found(config);
    let providers: Vec<Value> = JobProvider::NAMES
        .iter()
        .map(|name| {
            let p: JobProvider = name.parse().expect("a known provider");
            let installed = match p {
                JobProvider::Chat(c) if c != Provider::Api => Some(is_found(c)),
                _ => None,
            };
            json!({
                "name": name,
                "efforts": p.efforts(),
                "takes_base_url": p.takes_base_url(),
                "default_model": jobs::default_model_of(p),
                "default_base_url": match p {
                    JobProvider::Chat(Provider::Api) => Some(s.globals.llm_url().to_string()),
                    JobProvider::Decision => Some(s.globals.classifier_url.clone().unwrap_or_else(|| DEFAULT_CLASSIFIER_URL.to_string())),
                    _ => None,
                },
                "installed": installed,
            })
        })
        .collect();
    let jobs: Vec<Value> = Job::ALL
        .iter()
        .map(|job| {
            let (now, problem) = match &resolved {
                Ok(all) => {
                    let m = all.iter().find(|m| m.job == *job);
                    (m.map(in_force), m.and_then(|m| m.problem.clone()).filter(|_| m.is_some_and(|m| m.asked.value != "auto")))
                }
                Err(e) => (None, Some(capitalise(e))),
            };
            json!({
                "job": job.name(),
                "about": job.about(),
                "providers": job.providers(),
                "default_provider": job.default_provider(),
                "in_force": now,
                "saved": s.saved.get(job),
                "fixed": s.fixed(*job),
                // The same, for each provider a person may choose.
                "fixed_by_provider": job.providers().iter().map(|p| (p.to_string(), json!(s.fixed_for(*job, p)))).collect::<serde_json::Map<String, Value>>(),
                "problem": problem,
                "env_prefix": job.env_prefix(),
            })
        })
        .collect();
    json!({ "jobs": jobs, "providers": providers })
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}
