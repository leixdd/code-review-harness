//! The code reviewer's JSON and pure logic: what a request may hold, what
//! is stored, and how a review is shown. No database, no HTTP.

use super::db::{PullHistory, RepositoryRow, ReviewRow};
use crate::config::guidelines::MAX_CHARS as MAX_GUIDELINES_CHARS;
use crate::pipeline::{edit_fix, no_fix, with_held_back, CheckLines, Draft, DraftComment, HeldComment, Job, JobChoice, JobSettings, LinesSource, PullInfo, Section};
use crate::platform::prompts::PromptsUsed;
use crate::platform::provider::{Provider, StoredProvider, UNKNOWN_PROVIDER};
use crate::platform::usage::Usage;
use crate::shared::git::check_revision;
use crate::shared::exact_fix::ExactFix;
use crate::shared::globs::{self, Globs};
use crate::shared::ceiling::{self, Ceiling, RankedFile};
use crate::shared::merge_check;
use crate::shared::change_summary::{ChangeSummary, Note, SummaryLine, WRITTEN_BY};
use crate::shared::types::{CalibrationPoint, EarlierFinding, Finding, GuidelinesUsed, HeldFinding, PointLabel, PullRequest, Rest, Review, ReviewRules, Severity, Status, StillOpen};
use crate::tools::calibrate_checks;
use crate::tools::score_review::EvalReport;
use crate::shared::vulns;
use crate::tools::fetch_diff::MAX_DIFF_BYTES;
use chrono::{DateTime, SubsecRound, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// The largest request body: a pasted diff and some room.
pub const MAX_BODY_BYTES: usize = MAX_DIFF_BYTES + 256 * 1024;

/// What `POST /api/reviews` and `POST /api/estimates` take: either `repo`
/// (a checkout's folder name) with `base` and maybe `head`, or `diff`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct NewReview {
    pub repo: Option<String>,
    pub base: Option<String>,
    pub head: Option<String>,
    pub diff: Option<String>,
    pub guidelines: Option<String>,
    pub checks: Option<bool>,
}

/// A request as checked: what to compare, never a path the caller chose.
#[derive(Debug, Clone, PartialEq)]
pub enum Checked {
    Repo { name: String, base: String, head: Option<String> },
    Diff { text: String },
}

/// What a review's row stores of its request.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StoredRequest {
    pub repo: Option<String>,
    pub base: Option<String>,
    pub head: Option<String>,
    /// The file a pasted diff waits in (its name in the diffs folder),
    /// deleted when the review ends.
    pub diff_file: Option<String>,
    pub guidelines: Option<String>,
    pub checks: bool,
    /// A pull request: `owner/name`, its number and its page.
    #[serde(default)]
    pub pull_repo: Option<String>,
    #[serde(default)]
    pub pull_number: Option<u64>,
    #[serde(default)]
    pub pull_url: Option<String>,
}

/// What a running review has done so far, for display.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    pub batches_done: usize,
    pub batches_total: usize,
    pub checks_done: usize,
    pub checks_total: usize,
    pub guidelines: Option<GuidelinesUsed>,
}

fn given(s: &Option<String>) -> Option<&str> {
    s.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

/// A checkout's name: one plain folder name, so it can only ever be a
/// folder directly inside the repos folder.
pub fn plain_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 100 && !name.starts_with('.') && name.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

/// Checks a request's shape. Each error is a sentence for the user.
pub fn check(new: &NewReview) -> Result<(Checked, Option<String>, bool), String> {
    let guidelines = given(&new.guidelines).map(str::to_owned);
    if guidelines.as_ref().is_some_and(|g| g.chars().count() > MAX_GUIDELINES_CHARS) {
        return Err(format!("The guidelines are longer than {MAX_GUIDELINES_CHARS} characters."));
    }
    let checks = new.checks.unwrap_or(true);
    let rev = |r: &str, what: &str| check_revision(r).map(|()| r.to_string()).map_err(|_| format!("The {what} \"{r}\" is not a branch, tag or commit."));
    let checked = match (given(&new.repo), given(&new.diff)) {
        (Some(_), Some(_)) => return Err("Give a repository or a diff, not both.".into()),
        (None, None) => return Err("Give a repository to review (repo and base) or a diff.".into()),
        (None, Some(_)) => {
            let text = new.diff.clone().unwrap_or_default();
            if text.len() > MAX_DIFF_BYTES {
                return Err(format!("The diff is over {} MB: review a smaller change.", MAX_DIFF_BYTES / 1_048_576));
            }
            if given(&new.base).is_some() || given(&new.head).is_some() {
                return Err("A pasted diff takes no base or head.".into());
            }
            Checked::Diff { text }
        }
        (Some(name), None) => {
            if !plain_name(name) {
                return Err(format!("\"{name}\" is not the name of a checkout."));
            }
            let Some(base) = given(&new.base) else { return Err("Say what to compare against (base).".into()) };
            let head = given(&new.head).map(|h| rev(h, "head")).transpose()?;
            Checked::Repo { name: name.to_string(), base: rev(base, "base")?, head }
        }
    };
    Ok((checked, guidelines, checks))
}

/// The checkout named, when it is a folder directly inside `repos_dir`
/// (links resolved, so a link out of the folder is refused).
pub fn repo_path(repos_dir: &Path, name: &str) -> Option<PathBuf> {
    if !plain_name(name) {
        return None;
    }
    let root = repos_dir.canonicalize().ok()?;
    let path = root.join(name).canonicalize().ok()?;
    (path.parent() == Some(root.as_path()) && path.is_dir()).then_some(path)
}

/// A review as the API shows it.
#[derive(Debug, Serialize)]
pub struct ReviewJson {
    pub id: Uuid,
    /// `queued`, `running`, `done` or `failed`.
    pub status: String,
    pub stage: Option<String>,
    pub progress: Option<Progress>,
    pub request: RequestJson,
    /// The review in one sentence, once done.
    pub headline: Option<String>,
    pub review: Option<Review>,
    pub usage: Option<Usage>,
    /// The cost billed per call (the API); null on a login with no
    /// per-call price, and for a provider this build does not know.
    pub actual_usd: Option<f64>,
    /// Where the calls went (`api`, `claude-cli`, `opencode-cli`, or a
    /// name this build does not know), once it has used something.
    pub provider: Option<String>,
    /// What is shown in place of a cost: on a command-line agent "ran on
    /// the Claude Code login"; for an unknown provider "provider not
    /// recognised: cost not shown"; null on the API.
    pub ran_on: Option<String>,
    /// On a command-line agent: the tokens used and the figure the tool
    /// reported, labelled as the tool's and not a charge, in a sentence;
    /// for an unknown provider, that no cost is shown, with the tokens.
    pub usage_note: Option<String>,
    /// That a call was given up before an answer, so what it used is not
    /// in the figures; null when none was.
    pub given_up_note: Option<String>,
    pub prompts: Option<PromptsUsed>,
    /// The decision model and the lines its checks were labelled with, in
    /// words ("Second look: decision model autotrust/jev-27b-vl, confirmed
    /// at 95%, rejected at 30% (profile)"); null when it did not check.
    pub second_look: Option<String>,
    /// The models each job used, in one line ("review: api m (effort low) ·
    /// check: decision d at api.novita.ai"); null for a review stored
    /// before they were recorded. `usage.jobs` has where each value came
    /// from.
    pub models: Option<String>,
    /// The repository's review rules in force when it started, in words;
    /// null when they were the defaults or there were none.
    /// `review.rules` has them whole.
    pub rules: Option<String>,
    /// The summary of the change, or why there is none, with its words
    /// (one review alone); null when none was asked for.
    pub change_summary: Option<ChangeSummaryJson>,
    /// The findings held back from posting, each with why in words (one
    /// review alone; empty in the list's form).
    pub held_back: Vec<HeldJson>,
    /// The exact fixes proposed with findings (one review alone; empty in
    /// the list's form).
    pub exact_fixes: Vec<FixJson>,
    pub error: Option<String>,
    pub created_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    /// The pull request reviewed, when it was one.
    pub pull: Option<PullJson>,
    /// The connected repository it came from (null once it is removed).
    pub repository_id: Option<Uuid>,
    /// `manual` or `auto`.
    pub trigger: String,
    /// Whether it is posted to its pull request when it finishes.
    pub post: bool,
    pub posted_at: Option<DateTime<Utc>>,
    /// The posted review on GitHub.
    pub posted_url: Option<String>,
    /// Why posting failed, as a sentence.
    pub post_error: Option<String>,
    /// What GitHub would not take of the posted review and how it was
    /// posted instead, as a sentence.
    pub post_note: Option<String>,
    /// For a queued review shown alone: how many were queued before it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queued_ahead: Option<i64>,
    /// A queued automatic review held for the subscription's limit: why,
    /// and until when; else null.
    pub waiting: Option<super::limits::Hold>,
    /// In the answer to a review asked for near or past a limit: what to
    /// know. The review runs all the same.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit_warning: Option<String>,
    /// A follow-up: the earlier review it follows and the head that one
    /// covered (it reviews the commits since); null for a first review.
    pub follows: Option<Uuid>,
    pub since_sha: Option<String>,
    /// It reviews the files the review it follows left out, at the same
    /// commit (`since_sha`).
    pub rest: bool,
    /// What a ceiling cut, in words, and the files still not reviewed (one
    /// review alone); null when nothing was cut.
    pub ceiling: Option<CeilingJson>,
    /// The merge check of the commit reviewed (`check::json`): one review
    /// alone; null in the list, and when the check was off.
    pub check: Option<serde_json::Value>,
}

/// A finding a rule of the repository held back from posting.
#[derive(Debug, Serialize)]
pub struct HeldJson {
    pub finding_id: String,
    pub why: String,
    /// A person ticked it when posting by hand.
    pub posted_by_hand: bool,
}

/// What a ceiling cut from a review, or from one before it and nothing has
/// reviewed since (decision 0041).
#[derive(Debug, Serialize)]
pub struct CeilingJson {
    /// "Reviewed 40 of 120 files: the ceiling of $0.50 was reached."; null
    /// when this review itself was not cut.
    pub line: Option<String>,
    pub detail: Option<String>,
    /// The files still not reviewed, riskiest first, each with why it comes
    /// where it does.
    pub not_reviewed: Vec<RankedFile>,
    /// Whether `POST /api/reviews/{id}/rest` would review them now, and why
    /// not, in a sentence (whether the pull request has new commits is seen
    /// only when it is asked).
    pub can_review_rest: bool,
    pub why_not: Option<String>,
}

impl CeilingJson {
    fn of(r: &Review) -> Option<CeilingJson> {
        let not_reviewed: Vec<RankedFile> = r.not_yet_reviewed().into_iter().cloned().collect();
        (r.cut.is_some() || !not_reviewed.is_empty()).then(|| CeilingJson { line: r.cut.as_ref().map(|c| c.line()), detail: r.cut.as_ref().map(|c| c.detail()), not_reviewed, can_review_rest: false, why_not: None })
    }
}

/// The ceilings as `GET /api/settings` gives them: those in force and where
/// each is from, the Settings page's own, and the defaults.
pub fn ceilings_json(env: Ceiling, saved: Ceiling, priced: bool) -> serde_json::Value {
    let now = env.over(saved).over(Ceiling::SERVER);
    let from = |env: bool, saved: bool| if env { "env" } else if saved { "saved" } else { "default" };
    serde_json::json!({
        "in_force": now,
        "from": { "max_cost": from(env.max_cost.is_some(), saved.max_cost.is_some()), "max_input_tokens": from(env.max_input_tokens.is_some(), saved.max_input_tokens.is_some()) },
        "saved": saved,
        "default": Ceiling::SERVER,
        // Which of the two holds for reviews started now, by the review's model.
        "applies": if priced { "max_cost" } else { "max_input_tokens" },
        "line": now.limit(priced).map_or("No ceiling for a review.".to_string(), |l| format!("A review may use up to {l}.")),
    })
}

/// An exact fix as the page and an API client show it: the lines before
/// and after, or why it is not offered with one click.
#[derive(Debug, Serialize)]
pub struct FixJson {
    pub finding_id: String,
    pub fix: Option<ExactFix>,
    /// The reason in words; null when it is offered.
    pub not_offered: Option<&'static str>,
}

/// The summary of a change as the page and an API client show it: the
/// stored one with the words on it.
#[derive(Debug, Serialize)]
pub struct ChangeSummaryJson {
    pub title: String,
    /// Why there is no summary, as a sentence; then the rest is empty.
    pub none: Option<String>,
    /// It was to be made and could not be; `detail` has the error.
    pub failed: bool,
    pub detail: Option<String>,
    pub overview: String,
    pub files: Vec<SummaryLine>,
    /// What it did not see or say, a sentence's start and the files each.
    pub notes: Vec<Note>,
    pub written_by: &'static str,
}

impl ChangeSummaryJson {
    fn of(s: &ChangeSummary) -> ChangeSummaryJson {
        ChangeSummaryJson { title: s.title(), none: s.no_summary(), failed: s.failed, detail: s.detail.clone(), overview: s.overview.clone(), files: s.files.clone(), notes: s.notes(), written_by: WRITTEN_BY }
    }
}

/// What a run on a command-line agent used, in a sentence; `None` for the
/// API, whose cost is `actual_usd`. For a provider this build does not
/// know, that no cost is shown, with the tokens.
pub fn usage_note(usage: &Usage) -> Option<String> {
    let u = usage.total();
    let tokens = format!("{} input and {} output tokens in {} call(s)", u.prompt_tokens, u.completion_tokens, u.calls);
    match Provider::from_stored(&usage.provider) {
        StoredProvider::Known(p) => {
            let ran_on = p.ran_on()?;
            let reported = usage.reported_cost_usd.map(|c| format!("; ${c:.4} reported by the tool, not a charge")).unwrap_or_default();
            // The decision model is billed per call even on a login.
            let second = usage.classifier_cost_usd.map(|c| format!(" The second look used the decision model: ${c:.4}.")).unwrap_or_default();
            // A second look or a summary on a chat model of its own.
            let other: String = crate::pipeline::billed_apart(usage, 4).iter().map(|a| format!(" Billed per call: {a}.")).collect();
            Some(format!("It {ran_on}: {tokens}{reported}.{second}{other}"))
        }
        StoredProvider::Unknown(name) => Some(format!("Provider not recognised: cost not shown (stored as {name:?}; {tokens}).")),
    }
}

/// The cost billed per call: on the API, all of it (the decision model's
/// calls included); on a login, only the calls billed per call even there:
/// the decision model's, and a second look's or a summary's own chat model
/// (none: `None`).
pub fn actual_usd(usage: &Usage) -> Option<f64> {
    match Provider::from_stored(&usage.provider) {
        StoredProvider::Known(Provider::Api) => usage.cost_usd,
        StoredProvider::Known(_) => match (usage.classifier_cost_usd, usage.other_billed_usd) {
            (None, None) => None,
            (a, b) => Some(a.unwrap_or(0.0) + b.unwrap_or(0.0)),
        },
        StoredProvider::Unknown(_) => None,
    }
}

/// What is shown in place of a cost; `None` on the API.
pub fn ran_on(usage: &Usage) -> Option<String> {
    match Provider::from_stored(&usage.provider) {
        StoredProvider::Known(p) => p.ran_on(),
        StoredProvider::Unknown(_) => Some(UNKNOWN_PROVIDER.to_string()),
    }
}

/// A pull request a review was of.
#[derive(Debug, Serialize)]
pub struct PullJson {
    pub repo: String,
    pub number: u64,
    /// Its head when queued; the commit reviewed once done.
    pub head_sha: Option<String>,
    pub html_url: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct PullRequestRef {
    pub repo: String,
    pub number: u64,
}

/// What was asked, without the diff's text or the guidelines' text.
#[derive(Debug, Serialize)]
pub struct RequestJson {
    pub pull: Option<PullRequestRef>,
    pub repo: Option<String>,
    pub base: Option<String>,
    pub head: Option<String>,
    pub pasted_diff: bool,
    pub own_guidelines: bool,
    pub checks: bool,
}

impl ReviewJson {
    /// `full`: with the findings (one review); without, the list's form.
    pub fn from_row(row: ReviewRow, full: bool) -> ReviewJson {
        let r = row.request.0;
        let review = row.result.map(|j| j.0);
        let usage = row.usage.map(|j| j.0);
        ReviewJson {
            id: row.id,
            status: row.status,
            stage: row.stage,
            progress: row.progress.map(|j| j.0),
            pull: match (&r.pull_repo, r.pull_number) {
                (Some(repo), Some(number)) => Some(PullJson { repo: repo.clone(), number, head_sha: row.head_sha.clone(), html_url: r.pull_url.clone() }),
                _ => None,
            },
            request: RequestJson {
                pasted_diff: r.diff_file.is_some(),
                pull: r.pull_repo.clone().zip(r.pull_number).map(|(repo, number)| PullRequestRef { repo, number }),
                repo: r.repo,
                base: r.base,
                head: r.head,
                own_guidelines: r.guidelines.is_some(),
                checks: r.checks,
            },
            repository_id: row.repository_id,
            trigger: row.trigger,
            post: row.post,
            posted_at: row.posted_at,
            posted_url: row.posted_url,
            post_error: row.post_error,
            post_note: row.post_note,
            queued_ahead: None,
            waiting: None,
            limit_warning: None,
            check: None,
            follows: row.follows,
            since_sha: row.since_sha.clone(),
            rest: row.rest,
            ceiling: review.iter().filter(|_| full).find_map(CeilingJson::of),
            headline: review.as_ref().map(Review::headline),
            actual_usd: usage.as_ref().and_then(actual_usd),
            provider: usage.as_ref().map(|u| u.provider.clone()),
            ran_on: usage.as_ref().and_then(ran_on),
            usage_note: usage.as_ref().and_then(usage_note),
            given_up_note: usage.as_ref().and_then(Usage::given_up_note),
            second_look: usage.as_ref().and_then(crate::pipeline::second_look),
            models: usage.as_ref().and_then(crate::pipeline::usage_combination),
            rules: review.as_ref().and_then(|r| r.rules.as_ref()).and_then(ReviewRules::line),
            change_summary: review.iter().filter(|_| full).find_map(|r| r.change_summary.as_ref().map(ChangeSummaryJson::of)),
            held_back: review.iter().filter(|_| full).flat_map(|r| &r.held_back).map(|h| HeldJson { finding_id: h.finding_id.clone(), why: h.reason.why(), posted_by_hand: h.posted_by_hand }).collect(),
            exact_fixes: review.iter().filter(|_| full).flat_map(|r| &r.exact_fixes).map(|x| FixJson { finding_id: x.finding_id.clone(), fix: x.fix().cloned(), not_offered: x.dropped().map(|d| d.why()) }).collect(),
            review: if full { review } else { None },
            usage: if full { usage } else { None },
            prompts: if full { row.prompts.map(|j| j.0) } else { None },
            error: row.error,
            created_at: row.created_at,
            started_at: row.started_at,
            finished_at: row.finished_at,
        }
    }
}

/// What `POST /api/repositories` takes.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct NewRepository {
    pub url: Option<String>,
}

/// `owner/name` from the address given. Each error is a sentence.
pub fn check_repository(new: &NewRepository) -> Result<String, String> {
    let Some(url) = given(&new.url) else { return Err("Give the repository's address: owner/name or https://github.com/owner/name.".into()) };
    crate::shared::github::parse_repo(url).map_err(|e| e.to_string())
}

/// What `PUT /api/repositories/{id}` takes: only the keys given change.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct RepositorySettings {
    pub auto_review: Option<bool>,
    pub auto_post: Option<bool>,
    pub review_new_commits: Option<bool>,
    pub rules: Option<RulesChange>,
}

impl RepositorySettings {
    /// What it changes, in words for the audit log: switches with their new
    /// value, rules by name.
    pub fn changed(&self) -> String {
        let on = |v: bool| if v { "on" } else { "off" };
        let mut parts: Vec<String> = [("automatic review", self.auto_review), ("automatic posting", self.auto_post), ("review of new commits", self.review_new_commits)]
            .into_iter()
            .filter_map(|(what, v)| v.map(|v| format!("{what} {}", on(v))))
            .collect();
        if let Some(r) = &self.rules {
            // Taken apart whole: a rule left out here does not compile.
            let RulesChange { base_branches, skip_drafts, skip_bots, ignore_paths, min_severity, fail_check_at, summary, one_click_fixes, answer_replies, max_cost, max_input_tokens } = r;
            let given = [
                ("base_branches", base_branches.is_some()),
                ("skip_drafts", skip_drafts.is_some()),
                ("skip_bots", skip_bots.is_some()),
                ("ignore_paths", ignore_paths.is_some()),
                ("min_severity", min_severity.is_some()),
                ("fail_check_at", fail_check_at.is_some()),
                ("summary", summary.is_some()),
                ("one_click_fixes", one_click_fixes.is_some()),
                // Said with its value: switched on, it writes to GitHub.
                (if *answer_replies == Some(true) { "answer_replies on" } else { "answer_replies off" }, answer_replies.is_some()),
                ("max_cost", max_cost.is_some()),
                ("max_input_tokens", max_input_tokens.is_some()),
            ];
            let names: Vec<&str> = given.into_iter().filter(|(_, g)| *g).map(|(n, _)| n).collect();
            parts.push(format!("rules: {}", names.join(", ")));
        }
        parts.join("; ")
    }
}

/// The review rules to change (decision 0034): only the keys given.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RulesChange {
    pub base_branches: Option<Vec<String>>,
    pub skip_drafts: Option<bool>,
    pub skip_bots: Option<bool>,
    pub ignore_paths: Option<Vec<String>>,
    /// Absent: kept; `null`: none (every finding is posted); else a severity's name.
    #[serde(deserialize_with = "given_or_null")]
    pub min_severity: Option<Option<String>>,
    /// The merge check: absent: kept; `null`: off; else the severity it fails at.
    #[serde(deserialize_with = "given_or_null")]
    pub fail_check_at: Option<Option<String>>,
    /// Whether each review adds a summary of the change (decision 0038).
    pub summary: Option<bool>,
    /// Whether small, exact fixes are offered with one click (decision 0042).
    pub one_click_fixes: Option<bool>,
    /// Whether replies to the harness's comments are answered (decision 0043).
    pub answer_replies: Option<bool>,
    /// Its own ceilings for a review (decision 0041): absent: kept; `null`:
    /// the server's; 0: none; else US dollars, or input tokens.
    #[serde(deserialize_with = "given_or_null")]
    pub max_cost: Option<Option<f64>>,
    #[serde(deserialize_with = "given_or_null")]
    pub max_input_tokens: Option<Option<f64>>,
}

fn given_or_null<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<T>>, D::Error> {
    Option::<T>::deserialize(d).map(Some)
}

/// The two ceilings as given, checked. Each error is a sentence.
fn check_ceilings(max_cost: Option<Option<f64>>, max_input_tokens: Option<Option<f64>>) -> Result<(CheckedCost, CheckedTokens), String> {
    let cost = match max_cost {
        Some(Some(c)) => Some(Some(ceiling::check_cost(c, "The ceiling for a review (max_cost)")?)),
        other => other,
    };
    let tokens = match max_input_tokens {
        // Whole numbers only; anything else is out of range, with the sentence.
        Some(Some(t)) => Some(Some(ceiling::check_tokens(if t >= 0.0 && t.fract() == 0.0 && t < 1e15 { t as u64 } else { u64::MAX }, "The ceiling on a login (max_input_tokens)")?)),
        Some(None) => Some(None),
        None => None,
    };
    Ok((cost, tokens))
}

type CheckedCost = Option<Option<f64>>;
type CheckedTokens = Option<Option<u64>>;

/// A change of the rules, checked: the patterns trimmed, without blanks or
/// repeats.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CheckedRules {
    pub base_branches: Option<Vec<String>>,
    pub skip_drafts: Option<bool>,
    pub skip_bots: Option<bool>,
    pub ignore_paths: Option<Vec<String>>,
    pub min_severity: Option<Option<Severity>>,
    pub fail_check_at: Option<Option<Severity>>,
    pub summary: Option<bool>,
    pub one_click_fixes: Option<bool>,
    pub answer_replies: Option<bool>,
    pub max_cost: CheckedCost,
    pub max_input_tokens: CheckedTokens,
}

/// The rules given, checked whole before anything is written. Each error
/// is a sentence.
pub fn check_rules(c: &RulesChange) -> Result<CheckedRules, String> {
    let list = |given: &Option<Vec<String>>, kind, what| given.as_deref().map(|l| Globs::checked(l, kind, what).map(|g| g.patterns())).transpose();
    let min_severity = match &c.min_severity {
        None => None,
        Some(None) => Some(None),
        Some(Some(s)) => {
            let known = Severity::ALL.into_iter().find(|x| x.name() == s.trim());
            let names = Severity::ALL.map(Severity::name).join(", ");
            Some(Some(known.ok_or_else(|| format!("\"{}\" is not a severity: give {names}, or null to post every finding.", s.chars().take(40).collect::<String>()))?))
        }
    };
    let fail_check_at = match &c.fail_check_at {
        None => None,
        Some(None) => Some(None),
        Some(Some(s)) => {
            let known = merge_check::LINES.into_iter().find(|x| x.name() == s.trim());
            let names = merge_check::LINES.map(Severity::name).join(", ");
            Some(Some(known.ok_or_else(|| format!("The merge check cannot fail at \"{}\": give {names}, or null to switch it off.", s.chars().take(40).collect::<String>()))?))
        }
    };
    let (max_cost, max_input_tokens) = check_ceilings(c.max_cost, c.max_input_tokens)?;
    let checked = CheckedRules {
        base_branches: list(&c.base_branches, globs::Kind::Branch, "base branch")?,
        skip_drafts: c.skip_drafts,
        skip_bots: c.skip_bots,
        ignore_paths: list(&c.ignore_paths, globs::Kind::Path, "path to ignore")?,
        min_severity,
        fail_check_at,
        summary: c.summary,
        one_click_fixes: c.one_click_fixes,
        answer_replies: c.answer_replies,
        max_cost,
        max_input_tokens,
    };
    if checked == CheckedRules::default() {
        return Err("Say which rule to change: base_branches, skip_drafts, skip_bots, ignore_paths, min_severity, fail_check_at, summary, one_click_fixes, answer_replies, max_cost, max_input_tokens.".into());
    }
    Ok(checked)
}

/// The settings checked: the rules to write, if any were given.
pub fn check_settings(s: &RepositorySettings) -> Result<Option<CheckedRules>, String> {
    if s.auto_review.is_none() && s.auto_post.is_none() && s.review_new_commits.is_none() && s.rules.is_none() {
        return Err("Say what to change: auto_review, auto_post, review_new_commits (true or false), rules.".into());
    }
    s.rules.as_ref().map(check_rules).transpose()
}

/// A rule that keeps automatic review from a pull request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AutoSkip {
    Draft,
    BaseBranch,
    BotAuthor,
}

impl AutoSkip {
    /// In words, as it reads after "Not reviewed automatically: ".
    pub fn why(self) -> &'static str {
        match self {
            AutoSkip::Draft => "draft",
            AutoSkip::BaseBranch => "base branch not in the rules",
            AutoSkip::BotAuthor => "bot author",
        }
    }
}

/// Why automatic review, first or follow-up, leaves this pull request
/// under these rules; empty when it does not. A manual review is never
/// held to them.
pub fn auto_skips(rules: &ReviewRules, pull: &PullRequest) -> Vec<AutoSkip> {
    let mut out = Vec::new();
    if rules.skip_drafts && pull.draft {
        out.push(AutoSkip::Draft);
    }
    if !rules.base_branches.is_empty() && Globs::stored(&rules.base_branches, globs::Kind::Branch).first_match(&pull.base_ref).is_none() {
        out.push(AutoSkip::BaseBranch);
    }
    if rules.skip_bots && pull.author_is_bot {
        out.push(AutoSkip::BotAuthor);
    }
    out
}

/// For the pull requests list: why each open one that automatic review
/// would take on its next look is skipped by a rule, by its number. None
/// for one it would not take anyway (reviewed already with nothing new,
/// opened before it was switched on), or with automatic review off.
pub fn skipped_now(repository: &RepositoryRow, pulls: &[PullRequest], reviewed: &[i32], history: &[PullHistory]) -> BTreeMap<u64, Vec<AutoSkip>> {
    let Some(since) = repository.auto_since.filter(|_| repository.auto_review) else { return BTreeMap::new() };
    let mut due: Vec<&PullRequest> = to_auto_review(pulls, reviewed, since);
    if repository.review_new_commits {
        due.extend(to_follow_up(pulls, history).into_iter().map(|(p, _, _)| p));
    }
    due.into_iter().map(|p| (p.number, auto_skips(&repository.rules.0, p))).filter(|(_, why)| !why.is_empty()).collect()
}

/// A connected repository as the API shows it.
#[derive(Debug, Serialize)]
pub struct RepositoryJson {
    pub id: Uuid,
    pub full_name: String,
    pub auto_review: bool,
    /// Pull requests opened from this moment on are reviewed automatically.
    pub auto_since: Option<DateTime<Utc>>,
    pub auto_post: bool,
    pub last_polled_at: Option<DateTime<Utc>>,
    pub last_error: Option<String>,
    pub created_at: DateTime<Utc>,
    /// Reviews of its pull requests kept.
    pub reviews: i64,
    /// With automatic review on: the new commits of a pull request
    /// reviewed here are reviewed too (a follow-up review).
    pub review_new_commits: bool,
    /// Its review rules (decision 0034), every one with its value now.
    pub rules: ReviewRules,
    /// With answers to replies on: why the review comments could not be
    /// read last time; `null` when they were.
    pub replies_error: Option<String>,
    /// With automatic review on: why nothing is queued automatically now
    /// (the monthly budget is spent); `null` when it is not paused.
    pub auto_paused: Option<String>,
    /// Why the ceiling in its rules holds nothing back now (it is in the
    /// other unit than the model's); `null` when it applies or none is set.
    pub ceiling_note: Option<String>,
}

impl RepositoryJson {
    /// With what the reviews' settings now make of its ceiling.
    pub fn on(mut self, config: Option<&crate::pipeline::Config>) -> RepositoryJson {
        self.ceiling_note = config.and_then(|c| crate::pipeline::unused_ceiling(&self.rules, c));
        self
    }

    /// With the gate's answer: said only while automatic review is on.
    pub fn paused(mut self, why: Option<String>) -> RepositoryJson {
        self.auto_paused = why.filter(|_| self.auto_review);
        self
    }
}

impl From<RepositoryRow> for RepositoryJson {
    fn from(r: RepositoryRow) -> Self {
        RepositoryJson {
            id: r.id,
            full_name: r.full_name,
            auto_review: r.auto_review,
            auto_since: r.auto_since,
            auto_post: r.auto_post,
            last_polled_at: r.last_polled_at,
            last_error: r.last_error,
            created_at: r.created_at,
            reviews: r.reviews,
            review_new_commits: r.review_new_commits,
            replies_error: r.replies_error.filter(|_| r.rules.0.answer_replies),
            rules: r.rules.0,
            auto_paused: None,
            ceiling_note: None,
        }
    }
}

/// What `POST /api/repositories/{id}/pulls/{number}/reviews` takes. Whether
/// the review is posted is the repository's setting, not the request's.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct NewPullReview {
    pub guidelines: Option<String>,
    pub checks: Option<bool>,
    /// Review the whole pull request even when an earlier review of it
    /// finished (by default only the commits since are reviewed).
    pub full: Option<bool>,
}

pub fn check_pull_review(new: &NewPullReview) -> Result<(Option<String>, bool), String> {
    let guidelines = given(&new.guidelines).map(str::to_owned);
    if guidelines.as_ref().is_some_and(|g| g.chars().count() > MAX_GUIDELINES_CHARS) {
        return Err(format!("The guidelines are longer than {MAX_GUIDELINES_CHARS} characters."));
    }
    Ok((guidelines, new.checks.unwrap_or(true)))
}

/// Who asked for a review of a pull request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    /// Someone pressed Review.
    Manual,
    /// The poller found a new pull request.
    Auto,
}

impl Trigger {
    pub fn name(self) -> &'static str {
        match self {
            Trigger::Manual => "manual",
            Trigger::Auto => "auto",
        }
    }
}

/// A review of a pull request, ready to queue.
#[derive(Debug, Clone, PartialEq)]
pub struct QueuedPull {
    pub stored: StoredRequest,
    pub repository_id: Uuid,
    pub number: i32,
    pub head_sha: String,
    pub trigger: Trigger,
    /// Posted when it finishes: the repository's `auto_post` now.
    pub post: bool,
    /// A follow-up of the newest finished review of the same pull request,
    /// if there is one: chosen when it is queued, under the queue's lock
    /// (`db::insert_pull`, `follow_from`).
    pub follow: bool,
    /// Instead: the files this finished review left out (`rest_from`).
    pub rest_of: Option<Uuid>,
    /// Takes the place of an automatic review of the same pull request
    /// that waits for the subscription's limit.
    pub over_held: bool,
}

impl QueuedPull {
    /// Queued as a follow-up of the newest finished review, if any.
    pub fn following(mut self) -> QueuedPull {
        self.follow = true;
        self
    }

    /// Asked for by a person while automatic reviews wait (`held`).
    pub fn over_held(mut self, held: bool) -> QueuedPull {
        self.over_held = held;
        self
    }
}

/// The review to queue for `pull` of a connected repository. Whether it is
/// posted when it finishes follows the repository's `auto_post` at this
/// moment, whoever asked for it.
pub fn queue_pull(repository: &RepositoryRow, pull: &PullRequest, trigger: Trigger, guidelines: Option<String>, checks: bool) -> QueuedPull {
    QueuedPull {
        stored: StoredRequest {
            guidelines,
            checks,
            pull_repo: Some(repository.full_name.clone()),
            pull_number: Some(pull.number),
            pull_url: Some(pull.html_url.clone()),
            ..StoredRequest::default()
        },
        repository_id: repository.id,
        number: pull.number.min(i32::MAX as u64) as i32,
        head_sha: pull.head_sha.clone(),
        trigger,
        post: repository.auto_post,
        follow: false,
        rest_of: None,
        over_held: false,
    }
}

/// The pull requests automatic review should queue now: those opened at or
/// after `auto_since` that have no review yet. Each is reviewed once; new
/// commits to one already reviewed are left to the Review button. GitHub
/// gives whole seconds, so `auto_since` is compared to the second: a pull
/// request opened in the same second as the switch-on is taken.
pub fn to_auto_review<'a>(pulls: &'a [PullRequest], reviewed: &[i32], auto_since: DateTime<Utc>) -> Vec<&'a PullRequest> {
    let since = auto_since.trunc_subsecs(0);
    pulls.iter().filter(|p| p.created_at >= since && !reviewed.iter().any(|&n| n as u64 == p.number)).collect()
}

/// One review of a pull request as its repository's page lists it: what it
/// covered (the whole pull request, or the commits since the head of the
/// review it follows), how it ended, and a follow-up's counts. No findings.
pub fn pull_review_json(r: &super::db::PullReviewRow) -> serde_json::Value {
    let review = r.result.as_ref().map(|j| &j.0);
    let follow_up_counts = review.and_then(|v| v.follow_up.as_ref().map(|u| follow_up_counts(u, &v.findings)));
    serde_json::json!({
        "id": r.id,
        "status": r.status,
        "created_at": r.created_at,
        "trigger": r.trigger,
        "head_sha": r.head_sha,
        "follows": r.follows,
        "since_sha": r.since_sha,
        "rest": r.rest,
        "not_reviewed": review.map_or(0, |v| v.not_yet_reviewed().len()),
        "headline": review.map(Review::headline),
        "follow_up_counts": follow_up_counts,
        "post": r.post,
        "posted_url": r.posted_url,
        "post_error": r.post_error,
        "error": r.error,
    })
}

/// A follow-up's counts, as the list and the events give them:
/// `{new, already_reported, lines_changed, whole}` (numbers, and the reason
/// a whole review was done instead, or null).
pub fn follow_up_counts(u: &crate::shared::types::FollowUp, findings: &[Finding]) -> serde_json::Value {
    let (new, already) = u.counts(findings);
    serde_json::json!({ "new": new, "already_reported": already, "lines_changed": u.lines_changed.len(), "whole": u.whole })
}

/// The sentence when a review of the pull request is queued or running.
pub const IN_FLIGHT: &str = "A review of this pull request is queued or running already; commits that arrive meanwhile are reviewed after it.";

/// What a follow-up of a pull request now at `head` follows: the newest
/// finished review (`earlier`: its id and the head it covered), if any, and
/// that head; an error sentence when that head is `head` (no new commits).
/// A review with no head it covered, or one that is no full commit id, is
/// not followed: the whole pull request is reviewed.
pub fn follow_from(earlier: Option<(Uuid, Option<String>)>, head: &str) -> Result<Option<(Uuid, String)>, String> {
    let Some((id, covered)) = earlier else { return Ok(None) };
    let Some(covered) = covered.filter(|h| commit_id(h)) else { return Ok(None) };
    if covered == head {
        return Err(format!(
            "There are no new commits since the last review ({}), so there is nothing to review again; send {{\"full\": true}} to review the whole pull request again.",
            crate::shared::types::short_sha(&covered)
        ));
    }
    Ok(Some((id, covered)))
}

/// A head as a follow-up may compare from: a full commit id (40 hex
/// characters, or 64 for SHA-256), as GitHub gives them; anything else
/// (a branch, a tag, a short id) is never used as a revision.
pub fn commit_id(sha: &str) -> bool {
    crate::shared::git::is_commit_id(sha)
}

/// Whether `earlier`, the review a follow-up row names (`follows`), may be
/// compared against: a finished review of the same connected repository
/// and pull request, at the head the follow-up says it covered. Otherwise
/// the sentence the follow-up fails with.
pub fn check_followed(row: &ReviewRow, earlier: &ReviewRow) -> Result<(), &'static str> {
    let same_pull = row.repository_id.is_some() && earlier.repository_id == row.repository_id && earlier.pr_number == row.pr_number && row.pr_number.is_some();
    let same_head = earlier.head_sha.is_some() && earlier.head_sha == row.since_sha && row.since_sha.as_deref().is_some_and(commit_id);
    if !same_pull || earlier.status != "done" || !same_head {
        return Err("The earlier review this one follows is not a finished review of the same pull request at the head it names, so its findings were not used.");
    }
    Ok(())
}

/// The pull requests whose new commits automatic review should review
/// now, each with the finished review it follows and the head that one
/// covered: those reviewed here before whose head moved since their newest
/// finished review, with no review of them queued or running, and whose
/// newest review (of any status) was not at this head already (so a
/// failed one is not retried on every look; the next commit tries again).
/// Intermediate heads are never queued: whatever arrives while a review
/// runs is reviewed once, at the newest head, after it.
pub fn to_follow_up<'a>(pulls: &'a [PullRequest], history: &[PullHistory]) -> Vec<(&'a PullRequest, Uuid, String)> {
    pulls
        .iter()
        .filter_map(|p| {
            let h = history.iter().find(|h| h.pr_number as u64 == p.number)?;
            let (done_id, done_head) = (h.done_id?, h.done_head.clone()?);
            let moved = done_head != p.head_sha && h.newest_head.as_deref() != Some(p.head_sha.as_str());
            (moved && !h.in_flight && commit_id(&done_head) && commit_id(&p.head_sha)).then_some((p, done_id, done_head))
        })
        .collect()
}

/// The earlier findings a follow-up of `review` (finished, id `id`)
/// compares against, at the head it covered: its findings the check did
/// not reject and that were not held back from posting (the author was
/// never told of those, so they are not "already reported"; one a person
/// posted by hand is) (one found again keeps the review and id it was
/// first reported under), and the earlier ones it carried. One found again
/// on unchanged lines but doubted or judged less seriously stays standing
/// (`StillOpen`) at the graver severity of the two, so the merge check does
/// not lose it over two follow-ups.
pub fn earlier_findings(id: Uuid, review: &Review) -> Vec<EarlierFinding> {
    let mut out: Vec<EarlierFinding> = review
        .findings
        .iter()
        .filter(|f| reported(review, f))
        .map(|f| {
            // The graver severity of the two, whichever judged it so; the
            // check is the earlier one, which did not reject it.
            let before = still_open_as(review, f).min_by_key(|o| o.finding.severity);
            let f = &Finding { severity: before.map_or(f.severity, |o| o.finding.severity.min(f.severity)), check: before.map_or(&f.check, |o| &o.finding.check).clone(), ..f.clone() };
            let first = review.follow_up.as_ref().and_then(|u| u.already_reported.iter().find(|s| s.finding_id == f.id));
            match first {
                Some(s) => EarlierFinding { review_id: s.review_id.clone(), finding: Finding { id: s.earlier_id.clone(), ..f.clone() } },
                None => EarlierFinding { review_id: id.to_string(), finding: f.clone() },
            }
        })
        .collect();
    if let Some(u) = &review.follow_up {
        out.extend(u.carried.iter().cloned());
    }
    out
}

/// The earlier judgements of a finding found again that still stand.
fn still_open_as<'a>(review: &'a Review, f: &'a Finding) -> impl Iterator<Item = &'a StillOpen> {
    review.follow_up.iter().flat_map(|u| &u.still_open).filter(|o| o.same_as.as_deref() == Some(f.id.as_str()))
}

/// Whether the author was told of this finding: posted, or reported by an
/// earlier review whose judgement still stands.
fn reported(review: &Review, f: &Finding) -> bool {
    still_open_as(review, f).any(|o| !o.unposted) || (!f.rejected() && review.held(&f.id).is_none())
}

/// The findings the author was never told of that a follow-up keeps for the
/// merge check (`Since.unposted`): this review's held back for a reason
/// that counts, and the earlier ones it kept.
pub fn unposted_findings(id: Uuid, review: &Review) -> Vec<EarlierFinding> {
    let mut out: Vec<EarlierFinding> = review
        .findings
        .iter()
        .filter(|f| !f.rejected() && review.held(&f.id).is_some_and(|h| h.counts_for_check()) && still_open_as(review, f).next().is_none())
        .map(|f| EarlierFinding { review_id: id.to_string(), finding: f.clone() })
        .collect();
    let told = |o: &StillOpen| review.findings.iter().any(|f| o.same_as.as_deref() == Some(f.id.as_str()) && reported(review, f));
    // Found again and dismissed: no longer kept.
    let turned_down = |o: &StillOpen| o.finding.severity != Severity::Critical && o.same_as.as_ref().is_some_and(|id| review.held(id).is_some_and(|h| !h.counts_for_check()));
    out.extend(review.follow_up.iter().flat_map(|u| &u.still_open).filter(|o| o.unposted && !told(o) && !turned_down(o)).map(|o| EarlierFinding { review_id: o.review_id.clone(), finding: o.finding.clone() }));
    out
}

/// Whether part of the pull request was still not reviewed after `review`:
/// it was incomplete, or followed one that was without reviewing it whole.
/// The files a ceiling left out are not meant: they are known by name
/// (`Review::not_yet_reviewed`).
pub fn left_unreviewed(review: &Review) -> bool {
    let only_cut = review.cut.as_ref().is_some_and(|c| !c.left_out.is_empty()) && review.skipped.iter().all(|s| s.by_design);
    (review.status == Status::Incomplete && !only_cut) || left_before(review)
}

/// Whether a review before `review` left part unreviewed that it did not
/// cover: what a review of its rest does not cover either.
pub fn left_before(review: &Review) -> bool {
    review.follow_up.as_ref().is_some_and(|u| u.earlier_incomplete)
}

/// What a review of the rest of `review` covers: the files left out, and
/// those it could not review for another reason.
pub fn rest_of(review: &Review) -> Rest {
    let mut files: Vec<String> = review.not_yet_reviewed().into_iter().map(|f| f.file.clone()).collect();
    for s in review.skipped.iter().filter(|s| !s.by_design) {
        if !files.contains(&s.file) {
            files.push(s.file.clone());
        }
    }
    let here = review.files_reviewed.len() as u32;
    let before = match &review.follow_up {
        None => here,
        Some(u) if u.whole.is_some() => here,
        Some(u) => u.rest.as_ref().filter(|r| r.before > 0).map_or(0, |r| r.before + here),
    };
    Rest { files, before }
}

/// Why the rest of this review cannot be reviewed, in a sentence, as far as
/// its own row says; the queue has the last word (`rest_from`).
pub fn check_rest(row: &ReviewRow) -> Result<(), &'static str> {
    if row.request.0.pull_repo.is_none() {
        return Err("Only the rest of a pull request's review can be reviewed by itself. For a checkout or a pasted diff, an admin raises the ceiling in Settings, or you review the files left out as a diff of their own.");
    }
    if row.status != "done" {
        return Err("This review is not finished, so there is no rest of it to review yet.");
    }
    if row.result.as_ref().is_none_or(|r| r.0.not_yet_reviewed().is_empty()) {
        return Err("This review left no file out, so there is no rest to review.");
    }
    if row.repository_id.is_none() {
        return Err("The repository was removed, so its pull request cannot be reviewed.");
    }
    Ok(())
}

/// What a review of the rest of `of` follows, chosen under the queue's
/// lock: `of` itself, when it is still the newest finished review of its
/// pull request (`latest`) and the pull request is still at its head.
pub fn rest_from(latest: Option<(Uuid, Option<String>)>, of: Uuid, head: &str) -> Result<(Uuid, String), String> {
    match latest {
        Some((id, _)) if id != of => Err("A newer review of this pull request finished: review the rest from that one, which lists what is still not reviewed.".into()),
        Some((id, Some(covered))) if commit_id(&covered) && covered == head => Ok((id, covered)),
        // Stored as something else: nothing is known of new commits.
        Some((_, covered)) if !covered.as_deref().is_some_and(commit_id) => Err("This review does not say which commit it covered, so its rest cannot be reviewed.".into()),
        Some(_) => Err("The pull request has new commits since this review. Review those first (Review again); the files left out stay listed there, with their own button.".into()),
        None => Err("This review does not say which commit it covered, so its rest cannot be reviewed.".into()),
    }
}

/// The longest reason for passing a check by hand.
pub const MAX_PASS_REASON: usize = 300;

/// What `POST /api/reviews/{id}/check/pass` takes.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct NewPass {
    pub reason: Option<String>,
}

/// The reason, on one line. Each error is a sentence.
pub fn check_pass(new: &NewPass) -> Result<String, String> {
    let reason = new.reason.as_deref().unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ");
    if !reason.chars().any(char::is_alphanumeric) {
        return Err("Say why this check is passed: the reason is kept with it.".into());
    }
    if reason.chars().count() > MAX_PASS_REASON {
        return Err(format!("The reason is longer than {MAX_PASS_REASON} characters."));
    }
    Ok(reason)
}

/// The sentence a queued review gets when its repository is removed.
pub const REMOVED_BEFORE_RUN: &str = "The repository was removed before this review ran.";

/// Whether a finished review may be posted by itself now: only while its
/// repository is still connected and its `post` was not turned off by the
/// removal (`repository_id` and `post`, read again just before posting).
/// Otherwise the sentence stored as `post_error`. Posting by hand
/// (`POST /reviews/{id}/post`) is not held to this: a person chose it.
pub fn may_post_automatically((repository_id, post): (Option<Uuid>, bool)) -> Result<(), &'static str> {
    match repository_id {
        Some(_) if post => Ok(()),
        _ => Err("The repository was removed, so the review was not posted."),
    }
}

/// Whether a review can be posted (or previewed for posting) now: a
/// finished review of a pull request that has not been posted. A review is
/// posted at most once. Each error is a sentence.
pub fn can_post(status: &str, is_pull: bool, posted_url: Option<&str>, posted: bool) -> Result<(), String> {
    if !is_pull {
        return Err("This review is not of a pull request, so there is nowhere to post it.".into());
    }
    match status {
        "queued" | "running" => return Err("This review has not finished yet: post it once it is done.".into()),
        "failed" => return Err("This review failed, so there is nothing to post.".into()),
        _ => {}
    }
    if posted {
        return Err(match posted_url {
            Some(url) => format!("This review was already posted to the pull request ({url}); a review is posted once."),
            None => "This review was already posted to the pull request; a review is posted once.".into(),
        });
    }
    Ok(())
}

/// The finished review and its pull request, when it can be posted.
pub fn postable(row: &ReviewRow) -> Result<(Review, PullInfo), String> {
    let r = &row.request.0;
    can_post(&row.status, r.pull_repo.is_some() && r.pull_number.is_some(), row.posted_url.as_deref(), row.posted_at.is_some())?;
    let review = row.result.as_ref().map(|j| j.0.clone()).ok_or("This review has no result to post.")?;
    let pull = PullInfo {
        repo: r.pull_repo.clone().unwrap_or_default(),
        number: r.pull_number.unwrap_or_default(),
        head_sha: row.head_sha.clone().ok_or("This review does not say which commit it was of, so it cannot be posted.")?,
        html_url: r.pull_url.clone().unwrap_or_default(),
    };
    Ok((review, pull))
}

/// The most reviews that may run at once (and the number of workers).
pub const MAX_CONCURRENT: i64 = 16;

/// What `PUT /api/settings` takes.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct NewSettings {
    /// Any JSON value, so a wrong type gets this module's own sentence.
    pub max_concurrent_reviews: Option<serde_json::Value>,
    /// The ids of the sources of known vulnerabilities to use (a list;
    /// empty turns the check off).
    pub vulnerability_sources: Option<serde_json::Value>,
    /// The models per job to store: `{"review": {provider, model, effort,
    /// base_url} | null, ...}`; only the jobs given change, `null` goes
    /// back to the environment's values and the defaults. Checked by
    /// `check_job_models` against the server's environment.
    pub job_models: Option<serde_json::Value>,
    /// What one review may use (decision 0041): US dollars, and input
    /// tokens for a review on a login; 0: no ceiling; `null`: the default.
    #[serde(default, deserialize_with = "given_or_null")]
    pub max_cost: Option<Option<f64>>,
    #[serde(default, deserialize_with = "given_or_null")]
    pub max_input_tokens: Option<Option<f64>>,
    /// Hold automatic reviews while a window of the subscription is this
    /// full, in percent; `null`: off.
    #[serde(default, deserialize_with = "any_or_null")]
    pub hold_auto_at_percent: Option<serde_json::Value>,
}

/// A key given as `null` is told from one not given.
fn any_or_null<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<serde_json::Value>, D::Error> {
    serde_json::Value::deserialize(d).map(Some)
}

/// What a change of the settings touches, in words for the audit log.
pub fn settings_changed(new: &NewSettings) -> String {
    let mut parts = Vec::new();
    if let Some(n) = &new.max_concurrent_reviews {
        parts.push(format!("reviews at a time: {n}"));
    }
    if new.vulnerability_sources.is_some() {
        parts.push("sources of known vulnerabilities".into());
    }
    if let Some(jobs) = new.job_models.as_ref().and_then(|v| v.as_object()) {
        parts.push(format!("models of {}", jobs.keys().cloned().collect::<Vec<_>>().join(", ")));
    }
    for (what, given) in [("ceiling per review in US dollars", new.max_cost), ("ceiling per review in input tokens", new.max_input_tokens)] {
        match given {
            Some(Some(0.0)) => parts.push(format!("{what}: none")),
            Some(Some(v)) => parts.push(format!("{what}: {v}")),
            Some(None) => parts.push(format!("{what}: the default")),
            None => {}
        }
    }
    // As stored: 80.0 was taken as 80.
    if let Some(Ok(percent)) = new.hold_auto_at_percent.as_ref().map(check_hold) {
        parts.push(percent.map_or_else(|| "automatic reviews not held for a limit".into(), |p| format!("automatic reviews held from {p}% used")));
    }
    parts.join("; ")
}

/// What a `PUT /api/settings` changes: only the keys given.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SettingsChange {
    pub max_concurrent_reviews: Option<i32>,
    pub vulnerability_sources: Option<Vec<String>>,
    pub max_cost: CheckedCost,
    pub max_input_tokens: CheckedTokens,
    /// `Some(None)`: switched off.
    pub hold_auto_at_percent: Option<Option<i32>>,
}

/// The stored models per job (`settings.job_models`) as the pipeline takes
/// them. A job this build does not know is left out (a newer build's).
pub fn saved_jobs(v: &serde_json::Value) -> Result<BTreeMap<Job, JobChoice>, String> {
    let obj = v.as_object().ok_or("the stored models per job are not an object")?;
    let mut out = BTreeMap::new();
    for (name, choice) in obj {
        // A removed job (`null`) is no choice: the merge strips them, and
        // one left behind never stops a review.
        if choice.is_null() {
            continue;
        }
        if let Some(job) = Job::parse(name) {
            let c: JobChoice = serde_json::from_value(choice.clone()).map_err(|e| format!("the stored model of the {name} job cannot be read: {e}"))?;
            out.insert(job, c);
        }
    }
    Ok(out)
}

/// The models per job a `PUT /api/settings` stores, each checked as a run
/// would use it with the server's environment (`JobSettings::check_saved`),
/// in job order so the check's `chat` sees the review as it will be: the
/// object to merge into the stored one (a job's `null` removes it). Each
/// error is a sentence. Keys are never taken here.
pub fn check_job_models(v: &serde_json::Value, settings: &JobSettings, found: &dyn Fn(Provider) -> bool) -> Result<CheckedJobs, String> {
    let names: Vec<&str> = Job::ALL.iter().map(|j| j.name()).collect();
    let obj = v.as_object().ok_or_else(|| format!("job_models must be an object keyed by job ({}).", names.join(", ")))?;
    let mut s = settings.clone();
    let mut out = serde_json::Map::new();
    for name in obj.keys() {
        if Job::parse(name).is_none() {
            return Err(format!("There is no job \"{name}\": the jobs are {}.", names.join(", ")));
        }
    }
    for job in Job::ALL {
        let Some(given) = obj.get(job.name()) else { continue };
        if given.is_null() {
            s.saved.remove(&job);
            out.insert(job.name().into(), serde_json::Value::Null);
            continue;
        }
        let fields = given.as_object().ok_or_else(|| format!("The {} job's model must be an object with provider, model, effort and base_url.", job.name()))?;
        for (k, v) in fields {
            if !matches!(k.as_str(), "provider" | "model" | "effort" | "base_url") {
                return Err(if k.contains("key") {
                    format!("Keys are never stored: set the {} job's key in the server's environment ({}_API_KEY).", job.name(), job.env_prefix())
                } else {
                    format!("The {} job's model takes provider, model, effort and base_url, not \"{k}\".", job.name())
                });
            }
            if !(v.is_null() || v.is_string()) {
                return Err(format!("The {} job's {k} must be text.", job.name()));
            }
        }
        let text = |k: &str| fields.get(k).and_then(|v| v.as_str()).map(str::to_string);
        let choice = JobChoice::new(text("provider"), text("model"), text("effort"), text("base_url"));
        let clean = s.check_saved(job, &choice, found)?;
        s.saved.insert(job, clean.clone());
        out.insert(job.name().into(), serde_json::to_value(&clean).map_err(|e| e.to_string())?);
    }
    // The jobs together, as a run would resolve them.
    s.resolve().map_err(|e| format!("{e}."))?;
    Ok(CheckedJobs(out))
}

/// Models per job as `check_job_models` checked them: an object keyed by
/// job, each a checked choice or `null` (removed). The only thing the
/// settings' `job_models` is ever written from (`db::change_settings`), so
/// nothing unchecked, and never anything but an object, can be stored.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckedJobs(serde_json::Map<String, serde_json::Value>);

impl CheckedJobs {
    pub fn as_json(&self) -> serde_json::Value {
        serde_json::Value::Object(self.0.clone())
    }
}

/// Whether a `job_models` given names every job (so a stored value that
/// cannot be read can be replaced whole).
pub fn names_every_job(v: &serde_json::Value) -> bool {
    v.as_object().is_some_and(|o| Job::ALL.iter().all(|j| o.contains_key(j.name())))
}

/// The vulnerability sources asked for: a list of known ids (in the known
/// order, each once). Each error is a sentence.
pub fn check_vulnerability_sources(v: &serde_json::Value) -> Result<Vec<String>, String> {
    let known = vulns::KNOWN_SOURCES.iter().map(|s| s.id).collect::<Vec<_>>().join(", ");
    let bad = || format!("Vulnerability sources must be a list of source ids ({known}); an empty list turns the check off.");
    let list = v.as_array().ok_or_else(bad)?;
    let ids: Vec<&str> = list.iter().map(|x| x.as_str().ok_or_else(bad)).collect::<Result<_, _>>()?;
    vulns::check_sources(&ids)
}

/// A settings change: each key given is checked; at least one is needed.
pub fn check_settings_change(new: &NewSettings) -> Result<SettingsChange, String> {
    let ceilings = new.max_cost.is_some() || new.max_input_tokens.is_some();
    if new.max_concurrent_reviews.is_none() && new.vulnerability_sources.is_none() && new.job_models.is_none() && new.hold_auto_at_percent.is_none() && !ceilings {
        return Err("Give max_concurrent_reviews, vulnerability_sources, job_models, hold_auto_at_percent, max_cost or max_input_tokens to change.".into());
    }
    // The models per job are checked against the server's environment and
    // the stored jobs (`check_job_models`, in the same transaction as the
    // write); here only that they are an object.
    if new.job_models.as_ref().is_some_and(|v| !v.is_object()) {
        let names: Vec<&str> = Job::ALL.iter().map(|j| j.name()).collect();
        return Err(format!("job_models must be an object keyed by job ({}), each a model or null.", names.join(", ")));
    }
    let (max_cost, max_input_tokens) = check_ceilings(new.max_cost, new.max_input_tokens)?;
    Ok(SettingsChange {
        max_cost,
        max_input_tokens,
        max_concurrent_reviews: new.max_concurrent_reviews.as_ref().map(|_| check_concurrency(new)).transpose()?,
        vulnerability_sources: new.vulnerability_sources.as_ref().map(check_vulnerability_sources).transpose()?,
        hold_auto_at_percent: new.hold_auto_at_percent.as_ref().map(check_hold).transpose()?,
    })
}

/// The share that holds automatic reviews: a whole number from 1 to 100,
/// or null for off.
fn check_hold(v: &serde_json::Value) -> Result<Option<i32>, String> {
    if v.is_null() {
        return Ok(None);
    }
    let n = v.as_i64().or_else(|| v.as_f64().filter(|f| f.fract() == 0.0).map(|f| f as i64)).filter(|n| (1..=100).contains(n));
    n.map(|n| Some(n as i32)).ok_or_else(|| "The share that holds automatic reviews must be a whole number from 1 to 100, or null for off.".into())
}

/// The limit asked for: a whole number from 1 to 16. Each error is a
/// sentence.
pub fn check_concurrency(new: &NewSettings) -> Result<i32, String> {
    let bad = || format!("Reviews running at the same time must be a whole number from 1 to {MAX_CONCURRENT}.");
    let v = new.max_concurrent_reviews.as_ref().ok_or_else(bad)?;
    let n = v.as_i64().or_else(|| v.as_f64().filter(|f| f.fract() == 0.0).map(|f| f as i64)).ok_or_else(bad)?;
    if !(1..=MAX_CONCURRENT).contains(&n) {
        return Err(bad());
    }
    Ok(n as i32)
}

/// The longest summary and comment a person may post.
pub const MAX_EDITED_BODY: usize = 60_000;
pub const MAX_EDITED_COMMENT: usize = 10_000;
/// And the longest summary of the change.
pub const MAX_EDITED_SECTION: usize = crate::pipeline::MAX_SECTION_CHARS;

/// What `POST /api/reviews/{id}/post` may take: the draft as a person
/// edited it. Absent, the draft is posted as it is.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct PostEdit {
    /// Replaces the summary.
    pub body: Option<String>,
    /// When given, only these comments are posted, with this text.
    pub comments: Option<Vec<EditedComment>>,
    /// The text of the summary of the change: absent: as drafted; `null`
    /// or blank: left out; else a person's own text in its place.
    #[serde(default, deserialize_with = "given_or_null")]
    pub change_summary: Option<Option<String>>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct EditedComment {
    pub finding_id: String,
    pub body: String,
    /// What to do with the comment's one-click block; absent: as drafted.
    #[serde(default)]
    pub fix: Option<EditedFix>,
}

/// A drafted one-click block as a person wants it posted.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "as", rename_all = "snake_case", deny_unknown_fields)]
pub enum EditedFix {
    /// With this text, checked as a model's is; none: as drafted.
    OneClick { text: Option<String> },
    /// The fix in words, as a comment without a block has it.
    Prose,
    /// Neither: only the comment's own text.
    LeaveOut,
}

/// The draft with a person's edits. The path and line of each comment
/// always come from the draft (the stored review), never the request; the
/// text is the person's own, sent as they wrote it, but for one thing: a
/// held-back finding given is posted, and the summary's sentence saying
/// how many are held back always counts those that are not, also when the
/// person changed its number (`with_held_back`). Each error is a sentence.
pub fn apply_edit(mut draft: Draft, edit: Option<PostEdit>) -> Result<Draft, String> {
    let Some(edit) = edit else { return Ok(draft) };
    let any_held = !draft.held_back.is_empty();
    if let Some(body) = edit.body {
        if body.trim().is_empty() {
            return Err("The summary is empty: write one, or post the draft as it is.".into());
        }
        if body.chars().count() > MAX_EDITED_BODY {
            return Err(format!("The summary is longer than {MAX_EDITED_BODY} characters."));
        }
        draft.body = body;
    }
    if let Some(edited) = edit.comments {
        let offered: Vec<DraftComment> = draft.comments.iter().chain(draft.held_back.iter().map(|h| &h.comment)).cloned().collect();
        let mut kept = Vec::new();
        for (i, e) in edited.iter().enumerate() {
            if edited[..i].iter().any(|o| o.finding_id == e.finding_id) {
                return Err(format!("The comment for {} is given twice.", e.finding_id));
            }
            let Some(c) = offered.iter().find(|c| c.finding_id == e.finding_id) else {
                return Err(format!("This review's draft has no comment for \"{}\".", e.finding_id.chars().take(40).collect::<String>()));
            };
            if e.body.trim().is_empty() {
                return Err(format!("The comment on {}:{} ({}) is empty: write something or leave it out.", c.path, c.line, c.finding_id));
            }
            if e.body.chars().count() > MAX_EDITED_COMMENT {
                return Err(format!("The comment on {}:{} ({}) is longer than {MAX_EDITED_COMMENT} characters.", c.path, c.line, c.finding_id));
            }
            let mut c = c.clone();
            c.body = e.body.clone();
            match &e.fix {
                None => {}
                // As drafted: only where one was drafted.
                Some(EditedFix::OneClick { text: None }) if c.fix.is_some() => {}
                Some(EditedFix::OneClick { text: None }) => return Err(no_fix(&c)),
                Some(EditedFix::OneClick { text: Some(text) }) => c.fix = Some(edit_fix(&c, text)?),
                Some(EditedFix::Prose) => c = c.in_prose(),
                Some(EditedFix::LeaveOut) => c.fix = None,
            }
            kept.push(c);
        }
        // In the draft's order (most serious first, held-back ones last).
        kept.sort_by_key(|c: &DraftComment| offered.iter().position(|d| d.finding_id == c.finding_id));
        draft.held_back.retain(|h: &HeldComment| !kept.iter().any(|c| c.finding_id == h.comment.finding_id));
        draft.comments = kept;
    }
    if let Some(text) = edit.change_summary {
        let text = text.filter(|t| !t.trim().is_empty());
        if text.as_ref().is_some_and(|t| t.chars().count() > MAX_EDITED_SECTION) {
            return Err(format!("The summary of the change is longer than {MAX_EDITED_SECTION} characters."));
        }
        draft.change_summary = match (draft.change_summary, text) {
            (Some(s), Some(text)) => Some(Section { text, ..s }),
            (None, Some(_)) => return Err("This review has no summary of the change to replace.".into()),
            (_, None) => None,
        };
    }
    if any_held {
        draft.body = with_held_back(&draft.body, &draft.held_back);
    }
    Ok(draft)
}

/// The review's held-back findings with those posted by hand marked (a
/// comment of the sent draft is one), when any is: then they count as
/// reported to the author from now on. `None` when nothing changes.
pub fn mark_ticked(review: &Review, sent: &Draft) -> Option<Vec<HeldFinding>> {
    let ticked = |h: &HeldFinding| sent.comments.iter().any(|c| c.finding_id == h.finding_id);
    review.held_back.iter().any(ticked).then(|| review.held_back.iter().map(|h| HeldFinding { posted_by_hand: h.posted_by_hand || ticked(h), ..h.clone() }).collect())
}

/// The summary's line on the merge check made true for what a person
/// ticked (a dismissed finding posted all the same counts) and for the
/// withdrawals a person confirmed (they do not; decision 0043), in the order
/// they were confirmed. The line is ours when it is, whole, one we drafted or
/// a preview showed: then it is replaced where it stands, and said once. One a
/// person changed is left as written, and none is ever added.
pub fn with_check_line(review: &Review, sent: &mut Draft, ticked: Option<&[HeldFinding]>, id: Uuid, confirmed: &[(String, String)]) {
    let Some(line) = review.rules.as_ref().and_then(|r| r.fail_check_at) else { return };
    let said = |r: &Review, gone: &[(String, String)]| merge_check::summary(&merge_check::without(r, &id.to_string(), gone), line);
    let after = ticked.map_or_else(|| review.clone(), |t| Review { held_back: t.to_vec(), ..review.clone() });
    let now = said(&after, confirmed);
    // As drafted, and as a preview said it when fewer were confirmed.
    let ours: Vec<String> = (0..=confirmed.len()).map(|n| said(review, &confirmed[..n])).chain([now.clone()]).collect();
    let mut there = false;
    let lines: Vec<&str> = sent
        .body
        .split('\n')
        .filter_map(|l| {
            if !ours.iter().any(|o| o == l.trim()) {
                return Some(l);
            }
            (!std::mem::replace(&mut there, true)).then_some(now.as_str())
        })
        .collect();
    sent.body = lines.join("\n");
}

/// The lines a review started now uses: the server's flag or environment
/// (`flag`), else the decision model's profile as read (`profile`: `None`
/// when it could not be read, `Some(None)` when there is none), else none,
/// which is the instruction file's.
pub fn lines_for_review(flag: Option<CheckLines>, profile: Option<Option<(f64, f64)>>) -> Option<CheckLines> {
    flag.or_else(|| profile.flatten().map(|(confirm_at, reject_at)| CheckLines { confirm_at, reject_at, source: LinesSource::Profile }))
}

/// What `PUT /api/calibration/lines` takes: fractions from 0 to 1.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct NewLines {
    pub confirm_at: Option<f64>,
    pub reject_at: Option<f64>,
}

/// The lines to store as the decision model's profile, checked as the
/// table checks them (`0 <= reject_at < confirm_at <= 1`). Each error is a
/// sentence.
pub fn check_lines(new: &NewLines) -> Result<(f64, f64), String> {
    let (Some(confirm), Some(reject)) = (new.confirm_at, new.reject_at) else {
        return Err("Give both lines: confirm_at and reject_at, each a fraction from 0 to 1 (0.95 for 95%).".into());
    };
    if !confirm.is_finite() || !reject.is_finite() || !(0.0..=1.0).contains(&confirm) || !(0.0..=1.0).contains(&reject) {
        return Err("Each line is a fraction from 0 to 1 (0.95 for 95%).".into());
    }
    if reject >= confirm {
        return Err(format!("The reject line ({}) must be below the confirm line ({}).", pct(reject), pct(confirm)));
    }
    Ok((confirm, reject))
}

fn pct(p: f64) -> String {
    format!("{}%", (p * 1000.0).round() / 10.0)
}

/// What `PUT /api/calibration/runs/{id}/points/{key}` takes.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct NewLabel {
    pub label: Option<String>,
}

pub fn check_label(new: &NewLabel) -> Result<PointLabel, String> {
    let Some(label) = given(&new.label) else { return Err("Give the label: real, false or unlabelled.".into()) };
    PointLabel::parse(label).ok_or_else(|| format!("\"{label}\" is not a label: use real, false or unlabelled."))
}

/// Sets the label of the point `key` (`<case>:<finding id>`), marked as
/// set by a person. False when the run has no such point.
pub fn relabel(points: &mut [CalibrationPoint], key: &str, label: PointLabel) -> bool {
    match points.iter_mut().find(|p| p.key() == key) {
        Some(p) => {
            p.label = label;
            p.relabelled = true;
            true
        }
        None => false,
    }
}

/// A run's points as the API shows them: sorted by the decision model's
/// chance, highest first, each with its key.
pub fn points_json(points: &[CalibrationPoint]) -> Vec<serde_json::Value> {
    let mut sorted: Vec<&CalibrationPoint> = points.iter().collect();
    sorted.sort_by(|a, b| b.probability.total_cmp(&a.probability).then_with(|| a.key().cmp(&b.key())));
    sorted
        .into_iter()
        .map(|p| {
            serde_json::json!({
                "key": p.key(),
                "case": p.case,
                "finding_id": p.finding_id,
                "file": p.file,
                "line": p.line,
                "severity": p.severity,
                "title": p.title,
                "probability": p.probability,
                "label": p.label,
                "relabelled": p.relabelled,
            })
        })
        .collect()
}

/// The calibration of a run's points: `{counts, curve, recommendation,
/// points}` (`calibrate_checks`).
pub fn calibration_json(points: &[CalibrationPoint]) -> serde_json::Value {
    let cal = calibrate_checks::calibrate(points);
    serde_json::json!({ "counts": cal.counts, "curve": cal.curve, "recommendation": cal.recommendation, "points": points_json(points) })
}

/// What a finished run keeps as its summary: the counts and the
/// recommendation (the curve is worked out again from the points).
pub fn calibration_summary(points: &[CalibrationPoint]) -> serde_json::Value {
    let cal = calibrate_checks::calibrate(points);
    serde_json::json!({ "counts": cal.counts, "recommendation": cal.recommendation })
}

/// Whether a stored run (`eval.json`) can be brought in for `model`: it
/// has points (`decision_points`, worked out by the caller), and it was not
/// checked by another decision model. Each error is a sentence.
pub fn check_import(report: &EvalReport, decision_points: usize, model: &str) -> Result<(), String> {
    if let Some(m) = report.decision_model.as_deref().filter(|m| *m != model) {
        return Err(format!("This run's second look was taken by the decision model {m}, not {model}: its chances say nothing about {model}'s lines."));
    }
    if decision_points == 0 {
        return Err("This run has no decision probabilities: its findings were checked by the chat model, or not checked. Run the evaluation set with the decision model first.".into());
    }
    Ok(())
}

/// What a calibration run cost, from its report: kept as the run's usage.
pub fn calibration_usage(report: &EvalReport) -> serde_json::Value {
    let t = &report.totals;
    // The decision model's cost: the sum over the cases that called it, or
    // none when any of them has no figure (a partial sum would read as the
    // whole). No case called it: none either.
    let called: Vec<Option<f64>> = report.cases.iter().filter(|c| c.decision_calls > 0).map(|c| c.decision_cost_usd).collect();
    let decision_usd: Option<f64> = if called.is_empty() { None } else { called.into_iter().sum() };
    let decision_calls: u64 = report.cases.iter().map(|c| c.decision_calls).sum();
    serde_json::json!({
        "on_login": report.on_login,
        "calls": t.calls,
        "prompt_tokens": t.prompt_tokens,
        "completion_tokens": t.completion_tokens,
        "cost_usd": t.cost_usd,
        "reported_cost_usd": t.reported_cost_usd,
        "decision_calls": decision_calls,
        "decision_cost_usd": decision_usd,
        "wall_secs": report.wall_secs,
        "cases": t.cases,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::held_back_line;

    fn new(repo: Option<&str>, base: Option<&str>, head: Option<&str>, diff: Option<&str>) -> NewReview {
        NewReview { repo: repo.map(Into::into), base: base.map(Into::into), head: head.map(Into::into), diff: diff.map(Into::into), ..NewReview::default() }
    }

    #[test]
    fn a_stored_base_url_elsewhere_never_gets_a_key_from_the_environment() {
        use crate::pipeline::{apply_jobs, Globals, KeySources};
        // Every key the environment can give, each for its own place.
        let env = [
            ("REVIEWER_API_KEY", "k-api"),
            ("NOVITA_API_KEY", "k-novita"),
            ("REVIEWER_CLASSIFIER_KEY", "k-classifier"),
            ("REVIEWER_REVIEW_API_KEY", "k-review"),
            ("REVIEWER_CHECK_API_KEY", "k-check"),
        ];
        let lookup = |name: &str| env.iter().find(|(k, _)| *k == name).map(|(_, v)| v.to_string());
        let s = JobSettings {
            // Nothing fixed by the environment, so every base URL can be saved:
            // every key is then given for Novita's host (the defaults' place).
            globals: Globals::default(),
            keys: KeySources::read(None, None, &lookup),
            ..JobSettings::default()
        };
        let all = |_: Provider| true;
        let elsewhere = [
            "https://evil.example.com/v1",
            "https://api.novita.ai:8443/v1",  // the keys' host on another port
            "https://169.254.169.254/latest", // link-local, the cloud metadata address
            "https://10.0.0.5/v1",            // private
            "https://127.0.0.1/v1",           // loopback over https
            "https://[::1]/v1",
        ];
        for url in elsewhere {
            for (job, provider) in [("review", "api"), ("check", "api"), ("check", "decision")] {
                let body = serde_json::json!({ job: {"provider": provider, "base_url": url} });
                let e = check_job_models(&body, &s, &all).unwrap_err();
                assert!(e.contains("No key in the environment is given for"), "{job} {provider} {url}: {e}");
                // Even stored directly, past the API's check: no key is attached,
                // and a run that needs one refuses before any request.
                let mut stored = s.clone();
                stored.saved = saved_jobs(&body).unwrap();
                let m = stored.resolve().unwrap().into_iter().find(|m| m.job.name() == job).unwrap();
                assert_eq!((m.key.as_deref(), m.base_url.as_ref().map(|b| b.value.as_str())), (None, Some(url.trim_end_matches('/'))), "{job} {provider} {url}");
                let mut config = crate::pipeline::tests_config();
                config.jobs = stored;
                assert!(apply_jobs(&mut config, true).is_err(), "{job} {provider} {url}");
            }
        }
        // The same host and port over another scheme is another place.
        let mut local = s.clone();
        local.globals.llm_url = Some("http://127.0.0.1:9101/v1".into());
        let e = check_job_models(&serde_json::json!({"check": {"provider": "api", "base_url": "https://127.0.0.1:9101/v1"}}), &local, &all).unwrap_err();
        assert!(e.contains("No key in the environment is given for 127.0.0.1:9101"), "{e}");
        // http from the page, even to this machine: refused (only the environment may).
        let e = check_job_models(&serde_json::json!({"check": {"provider": "api", "base_url": "http://127.0.0.1:9101/v1"}}), &s, &all).unwrap_err();
        assert!(e.contains("must be https"), "{e}");
        // The places the environment gave a key for are accepted, each with its own key.
        let ok = |job: &str, provider: &str, url: &str| {
            let body = serde_json::json!({ job: {"provider": provider, "base_url": url} });
            check_job_models(&body, &s, &all).unwrap();
            let mut stored = s.clone();
            stored.saved = saved_jobs(&body).unwrap();
            stored.resolve().unwrap().into_iter().find(|m| m.job.name() == job).unwrap().key
        };
        assert_eq!(ok("check", "api", "https://api.novita.ai/other/v1").as_deref(), Some("k-check"));
        assert_eq!(ok("review", "api", "https://api.novita.ai/v2").as_deref(), Some("k-review"));
        assert_eq!(ok("check", "decision", "https://api.novita.ai/other/decide").as_deref(), Some("k-classifier"));
    }

    #[test]
    fn job_models_that_are_not_an_object_are_refused_and_a_stored_null_is_no_choice() {
        let change = |v: serde_json::Value| check_settings_change(&NewSettings { job_models: Some(v), ..NewSettings::default() });
        for bad in [serde_json::json!([1]), serde_json::json!("review"), serde_json::json!(3)] {
            assert!(change(bad).unwrap_err().starts_with("job_models must be an object"));
        }
        assert!(change(serde_json::json!({"review": null})).is_ok());
        assert!(saved_jobs(&serde_json::json!({"review": null, "check": {"provider": "chat"}})).unwrap().len() == 1);
        assert!(saved_jobs(&serde_json::json!([{"review": {}}, null])).is_err());
        assert!(names_every_job(&serde_json::json!({"review": null, "check": null, "summary": null, "reply": null})) && !names_every_job(&serde_json::json!({"review": null, "check": null})));
    }

    #[test]
    fn models_per_job_are_stored_without_keys_and_checked_against_the_environment() {
        use crate::pipeline::{Globals, KeySources};
        let keys = KeySources { novita_key: Some("n".into()), ..KeySources::default() };
        let s = JobSettings { globals: Globals::default(), keys, ..JobSettings::default() };
        let all = |_: Provider| true;
        let ok = check_job_models(&serde_json::json!({"review": {"provider": "claude-cli", "model": "sonnet", "effort": "high"}, "check": {"provider": "decision"}}), &s, &all).unwrap().as_json();
        assert_eq!(ok, serde_json::json!({"review": {"provider": "claude-cli", "model": "sonnet", "effort": "high"}, "check": {"provider": "decision"}}));
        assert_eq!(check_job_models(&serde_json::json!({"check": null}), &s, &all).unwrap().as_json(), serde_json::json!({"check": null}));
        let e = |v: serde_json::Value| check_job_models(&v, &s, &all).unwrap_err();
        assert!(e(serde_json::json!({"review": {"provider": "api", "api_key": "sk-x"}})).starts_with("Keys are never stored: set the review job's key in the server's environment (REVIEWER_REVIEW_API_KEY)"));
        assert!(e(serde_json::json!({"digest": {"provider": "api"}})).starts_with("There is no job \"digest\""));
        assert!(e(serde_json::json!({"review": {"provider": "decision"}})).contains("cannot write findings"));
        assert!(e(serde_json::json!({"check": {"provider": "api", "base_url": "http://example.com/v1"}})).contains("must be https"));
        assert!(check_job_models(&serde_json::json!({"review": {"provider": "claude-cli"}}), &s, &|_| false).unwrap_err().contains("needs Claude Code installed"));
        // As stored, read back; a job this build does not know is left out.
        let saved = saved_jobs(&serde_json::json!({"review": {"provider": "claude-cli", "model": "sonnet"}, "digest": {"provider": "api"}})).unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(e(serde_json::json!({"summary": {"provider": "decision"}})), "The decision model answers yes or no and cannot write a summary: the summary job takes chat, api, claude-cli, opencode-cli.");
        assert_eq!(saved[&Job::Review].model.as_deref(), Some("sonnet"));
    }

    #[test]
    fn a_request_is_a_named_checkout_or_a_diff_and_nothing_else() {
        let (c, g, checks) = check(&new(Some("shop"), Some("main"), Some(" feature/x "), None)).unwrap();
        assert_eq!(c, Checked::Repo { name: "shop".into(), base: "main".into(), head: Some("feature/x".into()) });
        assert_eq!((g, checks), (None, true));
        assert!(matches!(check(&new(None, None, None, Some("diff --git a/x b/x"))).unwrap().0, Checked::Diff { .. }));
        for bad in [
            new(None, None, None, None),
            new(Some("shop"), Some("main"), None, Some("diff")),
            new(Some("shop"), None, None, None),
            new(Some("../etc"), Some("main"), None, None),
            new(Some("/home/user/shop"), Some("main"), None, None),
            new(Some(".git"), Some("main"), None, None),
            new(Some("shop"), Some("--upload-pack=x"), None, None),
            new(Some("shop"), Some("main"), Some("a..b"), None),
            new(None, Some("main"), None, Some("diff")),
        ] {
            assert!(check(&bad).is_err(), "{bad:?}");
        }
        let long = NewReview { guidelines: Some("x".repeat(MAX_GUIDELINES_CHARS + 1)), ..new(None, None, None, Some("d")) };
        assert!(check(&long).unwrap_err().contains("longer than"));
    }

    #[test]
    fn a_checkout_is_only_ever_a_folder_directly_in_the_repos_folder() {
        let root = std::env::temp_dir().join(format!("reviewer-repos-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("repos/shop")).unwrap();
        std::fs::create_dir_all(root.join("outside")).unwrap();
        std::fs::write(root.join("repos/file"), "x").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.join("outside"), root.join("repos/link")).unwrap();
        let repos = root.join("repos");
        assert!(repo_path(&repos, "shop").is_some());
        for bad in ["missing", "file", "link", "..", "shop/..", ""] {
            assert!(repo_path(&repos, bad).is_none(), "{bad}");
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    fn repository(auto_post: bool) -> RepositoryRow {
        RepositoryRow {
            id: Uuid::nil(),
            full_name: "Ann/Shop".into(),
            auto_review: true,
            auto_since: None,
            auto_post,
            last_polled_at: None,
            last_error: None,
            created_at: Utc::now(),
            reviews: 0,
            review_new_commits: true,
            replies_error: None,
            rules: Default::default(),
        }
    }

    fn pull(number: u64, created: &str) -> PullRequest {
        let at = DateTime::parse_from_rfc3339(created).unwrap().with_timezone(&Utc);
        PullRequest {
            number,
            title: "t".into(),
            author: "ann".into(),
            author_is_bot: false,
            draft: false,
            head_sha: format!("sha{number}"),
            base_ref: "main".into(),
            head_ref: "f".into(),
            html_url: format!("https://github.com/Ann/Shop/pull/{number}"),
            created_at: at,
            updated_at: at,
        }
    }

    #[test]
    fn automatic_review_takes_only_pull_requests_opened_since_it_was_switched_on_once_each() {
        let since = DateTime::parse_from_rfc3339("2026-12-21T10:00:00Z").unwrap().with_timezone(&Utc);
        let pulls = [pull(1, "2026-12-21T09:59:59Z"), pull(2, "2026-12-21T10:00:00Z"), pull(3, "2026-12-21T11:00:00Z"), pull(4, "2026-12-22T08:00:00Z")];
        let got: Vec<u64> = to_auto_review(&pulls, &[3], since).iter().map(|p| p.number).collect();
        assert_eq!(got, [2, 4]);
        assert!(to_auto_review(&pulls, &[2, 3, 4], since).is_empty());
        // GitHub stamps whole seconds: one opened in the switch-on's second is taken, one a second before is not.
        let since = DateTime::parse_from_rfc3339("2026-12-21T10:00:00.734512Z").unwrap().with_timezone(&Utc);
        let got: Vec<u64> = to_auto_review(&pulls, &[], since).iter().map(|p| p.number).collect();
        assert_eq!(got, [2, 3, 4]);
    }

    fn history(number: i32, in_flight: bool, newest: &str, done: Option<&str>) -> PullHistory {
        PullHistory { pr_number: number, in_flight, newest_head: Some(newest.into()), done_id: done.map(|_| Uuid::from_u128(number as u128)), done_head: done.map(Into::into) }
    }

    /// A full commit id made from a short name.
    fn sha(name: &str) -> String {
        format!("{:0>40}", name.bytes().map(|b| format!("{b:02x}")).collect::<String>())
    }

    #[test]
    fn new_commits_get_one_follow_up_at_the_newest_head_never_while_one_runs() {
        let mut pulls: Vec<PullRequest> = (1..=6).map(|n| pull(n, "2026-12-21T10:00:00Z")).collect();
        for p in &mut pulls {
            p.head_sha = sha(&format!("head{}", p.number));
        }
        let head = |n: usize| pulls[n - 1].head_sha.clone();
        let old = sha("old");
        let h = [
            // Reviewed at an older head: a follow-up since it.
            history(1, false, &old, Some(&old)),
            // Reviewed at this head already.
            history(2, false, &head(2), Some(&head(2))),
            // A review of it is queued or running: wait for it.
            history(3, true, &old, Some(&old)),
            // Its newest review (a follow-up) failed at this head: not
            // queued again on every look; the next commit is.
            history(4, false, &head(4), Some(&old)),
            // Never finished a review: the Review button's (or a first auto review's) job.
            history(5, false, &old, None),
        ];
        let got: Vec<(u64, Uuid, String)> = to_follow_up(&pulls, &h).into_iter().map(|(p, id, s)| (p.number, id, s)).collect();
        assert_eq!(got, [(1, Uuid::from_u128(1), old.clone())]);
        // Its failed follow-up was at an older head (the head moved while it waited): tried once more at the new one.
        assert_eq!(to_follow_up(&pulls, &[history(4, false, &sha("between"), Some(&old))]).len(), 1);
        // A stored head that is no full commit id is never compared from.
        assert!(to_follow_up(&pulls, &[history(1, false, "main", Some("main"))]).is_empty());
        assert!(to_follow_up(&pulls, &[history(1, false, "0123abc", Some("0123abc"))]).is_empty());
        assert!(commit_id(&old) && commit_id(&"a".repeat(64)) && !commit_id("0123abc") && !commit_id("--x") && !commit_id(&"g".repeat(40)) && !commit_id(&"a".repeat(41)));
        let q = queue_pull(&repository(true), &pulls[0], Trigger::Auto, None, true);
        assert!(!q.follow && q.following().follow);
    }

    fn done_row(head: Option<&str>) -> ReviewRow {
        ReviewRow {
            id: Uuid::from_u128(7),
            status: "done".into(),
            stage: None,
            progress: None,
            request: sqlx::types::Json(StoredRequest::default()),
            result: None,
            usage: None,
            prompts: None,
            error: None,
            created_at: Utc::now(),
            started_at: None,
            finished_at: None,
            repository_id: Some(Uuid::from_u128(100)),
            pr_number: Some(1),
            head_sha: head.map(Into::into),
            trigger: "manual".into(),
            post: false,
            posted_at: None,
            posted_url: None,
            post_error: None,
            post_note: None,
            follows: None,
            since_sha: None,
            rest: false,
        }
    }

    #[test]
    fn review_again_follows_the_last_finished_review_and_refuses_when_nothing_is_new() {
        let (a, b) = (sha("a"), sha("b"));
        let id = Uuid::from_u128(7);
        assert_eq!(follow_from(None, &b), Ok(None));
        assert_eq!(follow_from(Some((id, Some(a.clone()))), &b), Ok(Some((id, a.clone()))));
        let same = follow_from(Some((id, Some(a.clone()))), &a).unwrap_err();
        assert!(same.contains(&format!("no new commits since the last review ({})", &a[..7])) && same.contains("\"full\": true"), "{same}");
        // A review with no usable head: the whole pull request.
        assert_eq!(follow_from(Some((id, None)), &b), Ok(None));
        assert_eq!(follow_from(Some((id, Some("-x".into()))), &b), Ok(None));
        assert_eq!(follow_from(Some((id, Some("aaaaaaa".into()))), &b), Ok(None));
    }

    #[test]
    fn the_rest_of_a_review_is_the_files_left_out_and_follows_only_the_newest_at_the_same_head() {
        use serde_json::json;
        let of = |v: serde_json::Value| {
            let mut all = json!({"status": "incomplete", "scope": "s", "files_reviewed": ["a.rs", "b.rs"], "skipped": [], "dropped": 0, "checked": true, "findings": [],
                "guidelines": {"source": "default", "stacks": [], "defaults": [], "notice": null}});
            all.as_object_mut().unwrap().extend(v.as_object().unwrap().clone());
            serde_json::from_value::<Review>(all).unwrap()
        };
        let cut = json!({"limit": {"usd": 0.5}, "used": 0.4, "files": 4, "reviewed": 2, "taken": [], "left_out": [{"file": "c.md", "why": "documentation"}], "unchecked": 0});
        let first = of(json!({"cut": cut}));
        // Known by name, so not "part unreviewed, which one is not known".
        assert!(!left_unreviewed(&first));
        assert_eq!(rest_of(&first), Rest { files: vec!["c.md".into()], before: 2 });
        // A batch that failed as well is reviewed with the rest.
        let failed = of(json!({"cut": cut, "skipped": [{"file": "d.rs", "reason": "failed", "by_design": false}, {"file": "x.lock", "reason": "a lock file", "by_design": true}]}));
        assert!(left_unreviewed(&failed));
        assert_eq!(rest_of(&failed).files, ["c.md", "d.rs"]);
        // A rest cut again adds up; after a follow-up of new commits the whole is not known.
        let up = |v: serde_json::Value| {
            let mut all = json!({"since": "a", "head": "b", "already_reported": [], "lines_changed": [], "earlier": 0});
            all.as_object_mut().unwrap().extend(v.as_object().unwrap().clone());
            all
        };
        assert_eq!(rest_of(&of(json!({"cut": cut, "follow_up": up(json!({"rest": {"files": ["b.rs", "c.md"], "before": 3}}))}))).before, 5);
        let later = of(json!({"status": "complete", "follow_up": up(json!({"not_reviewed": [{"file": "c.md", "why": "documentation"}]}))}));
        assert_eq!((rest_of(&later), left_unreviewed(&later)), (Rest { files: vec!["c.md".into()], before: 0 }, false));

        let (a, b, id) = (sha("a"), sha("b"), Uuid::from_u128(7));
        assert_eq!(rest_from(Some((id, Some(a.clone()))), id, &a), Ok((id, a.clone())));
        assert!(rest_from(Some((Uuid::from_u128(8), Some(a.clone()))), id, &a).unwrap_err().contains("newer review"));
        assert!(rest_from(Some((id, Some(a.clone()))), id, &b).unwrap_err().contains("new commits"));
        // Not known, or stored as something that is no commit id: no word of new commits.
        for unknown in [None, Some("main".to_string()), Some(a[..7].to_string())] {
            assert!(rest_from(Some((id, unknown)), id, &b).unwrap_err().contains("does not say which commit"));
        }
        assert!(rest_from(None, id, &b).unwrap_err().contains("does not say which commit"));

        let mut row = done_row(Some(&a));
        assert!(check_rest(&row).unwrap_err().starts_with("Only the rest of a pull request's"));
        row.request.0.pull_repo = Some("ann/shop".into());
        assert!(check_rest(&row).unwrap_err().contains("no file out"));
        row.result = Some(sqlx::types::Json(first));
        assert_eq!(check_rest(&row), Ok(()));
        assert!(check_rest(&ReviewRow { status: "running".into(), ..row }).is_err());
    }

    #[test]
    fn a_ceiling_is_checked_and_what_is_in_force_says_where_it_is_from() {
        use serde_json::json;
        let change = |v: serde_json::Value| check_settings_change(&serde_json::from_value(v).unwrap());
        let ok = change(json!({"max_cost": 0.5, "max_input_tokens": null})).unwrap();
        assert_eq!((ok.max_cost, ok.max_input_tokens), (Some(Some(0.5)), Some(None)));
        assert_eq!(change(json!({"max_cost": 0})).unwrap().max_cost, Some(Some(0.0)));
        for bad in [json!({"max_cost": -1}), json!({"max_cost": 10001}), json!({"max_input_tokens": 10}), json!({"max_input_tokens": 1500.5}), json!({"max_input_tokens": -5}), json!({"max_input_tokens": 0.5}), json!({"max_input_tokens": 1e18}), json!({"max_input_tokens": 1_000_000_001})] {
            assert!(change(bad.clone()).unwrap_err().contains("ceiling"), "{bad}");
        }
        let env = Ceiling { max_cost: Some(2.0), max_input_tokens: None };
        let saved = Ceiling { max_cost: Some(0.5), max_input_tokens: Some(0) };
        let v = ceilings_json(env, saved, true);
        assert_eq!((&v["in_force"]["max_cost"], &v["from"]["max_cost"], &v["from"]["max_input_tokens"]), (&json!(2.0), &json!("env"), &json!("saved")));
        assert_eq!((v["line"].as_str(), ceilings_json(env, saved, false)["line"].as_str()), (Some("A review may use up to $2.00."), Some("No ceiling for a review.")));
    }

    #[test]
    fn a_follow_up_uses_only_a_finished_review_of_the_same_pull_request_at_the_head_it_names() {
        let a = sha("a");
        let earlier = done_row(Some(&a));
        let row = ReviewRow { id: Uuid::from_u128(8), status: "running".into(), follows: Some(earlier.id), since_sha: Some(a.clone()), head_sha: Some(sha("b")), ..done_row(None) };
        assert!(check_followed(&row, &earlier).is_ok());
        let refused = |e: ReviewRow| check_followed(&row, &e).is_err();
        // Another pull request, another repository, a removed repository.
        assert!(refused(ReviewRow { pr_number: Some(2), ..done_row(Some(&a)) }));
        assert!(refused(ReviewRow { repository_id: Some(Uuid::from_u128(101)), ..done_row(Some(&a)) }));
        assert!(refused(ReviewRow { repository_id: None, ..done_row(Some(&a)) }));
        let orphan = ReviewRow { repository_id: None, follows: Some(earlier.id), since_sha: Some(a.clone()), ..done_row(None) };
        assert!(check_followed(&orphan, &ReviewRow { repository_id: None, ..done_row(Some(&a)) }).is_err());
        // Not finished, or at another head than the follow-up names.
        assert!(refused(ReviewRow { status: "failed".into(), ..done_row(Some(&a)) }));
        assert!(refused(done_row(Some(&sha("c")))));
        assert!(refused(done_row(None)));
    }

    #[test]
    fn the_earlier_findings_keep_where_they_were_first_reported_and_carry_the_rest() {
        use crate::shared::types::{Check, CheckedBy, FollowUp, SameAs, Severity, Status, Verdict};
        let f = |id: &str, verdict: Option<Verdict>| Finding {
            id: id.into(),
            file: "a.rs".into(),
            line: 1,
            severity: Severity::Major,
            title: id.into(),
            comment: String::new(),
            suggestion: None,
            source: "review-changes".into(),
            check: verdict.map(|verdict| Check { verdict, confidence: None, reason: String::new(), probability: None, by: CheckedBy::Chat }),
            owasp: None,
            cwe: None,
        };
        let carried = EarlierFinding { review_id: "first".into(), finding: f("f-4", None) };
        let review = Review {
            status: Status::Complete,
            scope: String::new(),
            files_reviewed: Vec::new(),
            findings: vec![f("f-1", None), f("f-2", Some(Verdict::Rejected)), f("f-3", Some(Verdict::Confirmed))],
            skipped: Vec::new(),
            dropped: 0,
            checked: true,
            guidelines: GuidelinesUsed { source: crate::shared::types::GuidelinesSource::Default, stacks: Vec::new(), defaults: Vec::new(), notice: None, overridden: Vec::new(), texts: Vec::new() },
            context: None,
            follow_up: Some(FollowUp {
                since: "a".into(),
                head: "b".into(),
                whole: None,
                already_reported: vec![SameAs { finding_id: "f-3".into(), review_id: "first".into(), earlier_id: "f-9".into(), lines_changed: false }],
                lines_changed: Vec::new(),
                earlier: 2,
                carried: vec![carried.clone()],
                ..FollowUp::default()
            }),
            learnings: None,
            rules: None,
            held_back: Vec::new(),
            change_summary: None,
            exact_fixes: Vec::new(),
            cut: None,
        };
        let id = Uuid::from_u128(5);
        let got: Vec<(String, String)> = earlier_findings(id, &review).into_iter().map(|e| (e.review_id, e.finding.id)).collect();
        assert_eq!(got, [(id.to_string(), "f-1".to_string()), ("first".into(), "f-9".into()), ("first".into(), "f-4".into())]);
        // One held back from posting was never told to the author: it is not
        // compared against, so it is new when found again. Posted by hand, it is.
        let held = |posted_by_hand| Review { held_back: vec![HeldFinding { finding_id: "f-1".into(), reason: crate::shared::types::HeldBack::BelowSeverity { minimum: Severity::Critical }, posted_by_hand }], ..review.clone() };
        let ids = |r: &Review| earlier_findings(id, r).into_iter().map(|e| e.finding.id).collect::<Vec<_>>();
        assert_eq!((ids(&held(false)), ids(&held(true))), (vec!["f-9".to_string(), "f-4".into()], vec!["f-1".to_string(), "f-9".into(), "f-4".into()]));
        // The merge check keeps the one never told, and whether something was missed.
        let kept = |r: &Review| unposted_findings(id, r).into_iter().map(|e| e.finding.id).collect::<Vec<_>>();
        assert_eq!((kept(&held(false)), kept(&held(true))), (vec!["f-1".to_string()], vec![]));
        assert!(!left_unreviewed(&review) && left_unreviewed(&Review { status: Status::Incomplete, ..review.clone() }));
        // Found again, doubted or graded lower on unchanged lines: the
        // earlier judgement goes on to the next follow-up, told or not.
        let open = |same_as: &str, unposted| StillOpen { review_id: "first".into(), finding: Finding { id: "f-9".into(), severity: Severity::Critical, ..f("f-9", None) }, unposted, same_as: Some(same_as.into()) };
        let with = |o: StillOpen, earlier_incomplete| Review { follow_up: Some(FollowUp { still_open: vec![o], already_reported: Vec::new(), carried: Vec::new(), earlier_incomplete, ..review.follow_up.clone().unwrap() }), ..review.clone() };
        let told = earlier_findings(id, &with(open("f-2", false), true));
        assert_eq!(told.iter().map(|e| (e.finding.id.as_str(), e.finding.severity, e.finding.rejected())).collect::<Vec<_>>(), [("f-1", Severity::Major, false), ("f-2", Severity::Critical, false), ("f-3", Severity::Major, false)]);
        // Never told, found again and now dismissed: not kept.
        let turned_down = Review { held_back: vec![HeldFinding { finding_id: "f-1".into(), reason: crate::shared::types::HeldBack::Dismissed { learning: "l".into() }, posted_by_hand: false }], ..with(open("f-1", true), false) };
        assert_eq!(kept(&turned_down), ["f-9"], "critical: kept");
        let mut major = turned_down.clone();
        major.follow_up.as_mut().unwrap().still_open[0].finding.severity = Severity::Major;
        assert!(kept(&major).is_empty());
        // The other way round, an earlier lower severity never replaces a graver one.
        let mut lower = open("f-2", false);
        lower.finding.severity = Severity::Minor;
        assert_eq!(earlier_findings(id, &with(lower, false))[1].finding.severity, Severity::Major);
        assert!(kept(&with(open("f-2", false), false)).is_empty() && left_unreviewed(&with(open("f-2", false), true)));
        assert_eq!(kept(&with(open("f-2", true), false)), ["f-9"]);
        // Never told before, posted by this review: told now, once.
        assert!(kept(&with(open("f-1", true), false)).is_empty());
        // Posting marks exactly the ones among the comments sent.
        let mut sent = draft();
        sent.comments.truncate(1);
        assert_eq!(mark_ticked(&held(false), &sent), None);
        sent.comments[0].finding_id = "f-1".into();
        assert!(mark_ticked(&held(false), &sent).unwrap()[0].posted_by_hand);
    }

    #[test]
    fn a_review_is_posted_by_itself_only_while_its_repository_is_connected() {
        assert!(may_post_automatically((Some(Uuid::nil()), true)).is_ok());
        let removed = Err("The repository was removed, so the review was not posted.");
        assert_eq!(may_post_automatically((None, true)), removed);
        assert_eq!(may_post_automatically((None, false)), removed);
        // Running when its repository was removed: `post` was turned off in the same transaction.
        assert_eq!(may_post_automatically((Some(Uuid::nil()), false)), removed);
    }

    #[test]
    fn a_queued_pull_request_review_is_posted_as_the_repositorys_setting_says_whoever_asked() {
        for (auto_post, trigger) in [(true, Trigger::Manual), (false, Trigger::Manual), (true, Trigger::Auto), (false, Trigger::Auto)] {
            let q = queue_pull(&repository(auto_post), &pull(12, "2026-12-21T10:00:00Z"), trigger, None, true);
            assert_eq!(q.post, auto_post);
            assert_eq!(q.trigger, trigger);
            assert_eq!((q.number, q.head_sha.as_str()), (12, "sha12"));
            assert_eq!((q.stored.pull_repo.as_deref(), q.stored.pull_number, q.stored.pull_url.as_deref()), (Some("Ann/Shop"), Some(12), Some("https://github.com/Ann/Shop/pull/12")));
            assert!(q.stored.repo.is_none() && q.stored.diff_file.is_none());
        }
        // A request stored before pull requests existed still loads.
        let old: StoredRequest = serde_json::from_str(r#"{"repo": "shop", "base": "main", "head": null, "diff_file": null, "guidelines": null, "checks": true}"#).unwrap();
        assert_eq!((old.pull_repo, old.pull_number), (None, None));
    }

    #[test]
    fn only_a_finished_pull_request_review_not_yet_posted_can_be_posted() {
        assert!(can_post("done", true, None, false).is_ok());
        assert!(can_post("done", false, None, false).unwrap_err().contains("not of a pull request"));
        for status in ["queued", "running"] {
            assert!(can_post(status, true, None, false).unwrap_err().contains("not finished"));
        }
        assert!(can_post("failed", true, None, false).unwrap_err().contains("failed"));
        let twice = can_post("done", true, Some("https://github.com/a/b/pull/1#pullrequestreview-9"), true).unwrap_err();
        assert!(twice.contains("already posted") && twice.contains("pullrequestreview-9"), "{twice}");
    }

    #[test]
    fn the_new_routes_bodies_are_checked() {
        assert_eq!(check_repository(&NewRepository { url: Some(" https://github.com/ann/shop.git ".into()) }).unwrap(), "ann/shop");
        assert!(check_repository(&NewRepository { url: None }).unwrap_err().contains("owner/name"));
        assert!(check_repository(&NewRepository { url: Some("https://evil.example/ann/shop".into()) }).is_err());
        assert!(check_settings(&RepositorySettings::default()).is_err());
        assert!(check_settings(&RepositorySettings { auto_post: Some(false), ..Default::default() }).is_ok());
        assert_eq!(check_pull_review(&NewPullReview::default()).unwrap(), (None, true));
        assert!(check_pull_review(&NewPullReview { guidelines: Some("x".repeat(MAX_GUIDELINES_CHARS + 1)), ..Default::default() }).is_err());
        // An old client's `post` is ignored, not refused: the repository decides.
        let with_post: NewPullReview = serde_json::from_str(r#"{"post": false, "checks": false}"#).unwrap();
        assert_eq!(check_pull_review(&with_post).unwrap(), (None, false));
    }

    #[test]
    fn the_concurrency_limit_is_a_whole_number_from_1_to_16() {
        let n = |v: serde_json::Value| check_concurrency(&NewSettings { max_concurrent_reviews: Some(v), ..NewSettings::default() });
        assert_eq!(n(serde_json::json!(3)), Ok(3));
        assert_eq!(n(serde_json::json!(1)), Ok(1));
        assert_eq!(n(serde_json::json!(16)), Ok(16));
        assert_eq!(n(serde_json::json!(4.0)), Ok(4));
        for bad in [serde_json::json!(0), serde_json::json!(17), serde_json::json!(-1), serde_json::json!(2.5), serde_json::json!("3"), serde_json::json!(null)] {
            assert!(n(bad.clone()).unwrap_err().contains("whole number from 1 to 16"), "{bad}");
        }
        assert!(check_concurrency(&NewSettings::default()).is_err());
    }

    #[test]
    fn a_settings_change_checks_only_the_keys_given() {
        use serde_json::json;
        let change = |v: serde_json::Value| check_settings_change(&serde_json::from_value(v).unwrap());
        assert_eq!(change(json!({"max_concurrent_reviews": 4})), Ok(SettingsChange { max_concurrent_reviews: Some(4), ..SettingsChange::default() }));
        assert_eq!(change(json!({"hold_auto_at_percent": 80})).unwrap().hold_auto_at_percent, Some(Some(80)));
        assert_eq!(change(json!({"hold_auto_at_percent": null})).unwrap().hold_auto_at_percent, Some(None));
        for bad in [json!(0), json!(101), json!("80"), json!(79.5), json!([])] {
            assert!(change(json!({ "hold_auto_at_percent": bad })).unwrap_err().contains("from 1 to 100, or null"), "{bad}");
        }
        for (given, said) in [(json!(80), "automatic reviews held from 80% used"), (json!(80.0), "automatic reviews held from 80% used"), (json!(null), "automatic reviews not held for a limit")] {
            assert_eq!(settings_changed(&serde_json::from_value(json!({ "hold_auto_at_percent": given })).unwrap()), said);
        }
        assert_eq!(change(json!({"vulnerability_sources": ["kev", "osv"]})), Ok(SettingsChange { vulnerability_sources: Some(vec!["osv".into(), "kev".into()]), ..SettingsChange::default() }));
        assert_eq!(change(json!({"vulnerability_sources": []})).unwrap().vulnerability_sources, Some(vec![]));
        assert_eq!(change(json!({"vulnerability_sources": ["osv", "nvd"]})).unwrap_err(), "\"nvd\" is not a known vulnerability source; the known ones are osv, kev.");
        for bad in [json!("osv,kev"), json!([1]), json!(true), json!({"osv": true})] {
            assert!(change(json!({ "vulnerability_sources": bad })).unwrap_err().starts_with("Vulnerability sources must be a list of source ids (osv, kev)"), "{bad}");
        }
        assert!(change(json!({"max_concurrent_reviews": 0, "vulnerability_sources": ["osv"]})).unwrap_err().contains("1 to 16"));
        assert_eq!(change(json!({})).unwrap_err(), "Give max_concurrent_reviews, vulnerability_sources, job_models, hold_auto_at_percent, max_cost or max_input_tokens to change.");
    }

    fn draft() -> Draft {
        use crate::pipeline::DraftComment;
        let c = |id: &str, line| DraftComment { finding_id: id.into(), path: "app/page.tsx".into(), line, body: format!("drafted {id}"), fix: None };
        Draft { body: "Drafted summary.".into(), comments: vec![c("f-2", 3), c("f-1", 7)], listed_in_body: vec![], held_back: vec![], change_summary: None }
    }

    fn edited(id: &str, body: &str) -> EditedComment {
        EditedComment { finding_id: id.into(), body: body.into(), fix: None }
    }

    #[test]
    fn one_held_back_for_each_reason_can_be_ticked_and_the_sentence_counts_the_rest() {
        use crate::shared::types::HeldBack;
        let mut d = draft();
        let held = |id: &str, line, reason: HeldBack| HeldComment { comment: DraftComment { finding_id: id.into(), path: "a.ts".into(), line, body: "held".into(), fix: None }, severity: Severity::Minor, why: reason.why(), reason };
        let (dismissed, below) = (|| HeldBack::Dismissed { learning: "l".into() }, || HeldBack::BelowSeverity { minimum: Severity::Major });
        d.held_back = vec![held("f-3", 1, dismissed()), held("f-4", 2, below()), held("f-5", 3, dismissed()), held("f-6", 4, below())];
        d.body = format!("Summary.\n\n{}\n", held_back_line(&d.held_back));
        let tick = |ids: &[&str], body: Option<String>| apply_edit(d.clone(), Some(PostEdit { body, comments: Some(ids.iter().map(|id| edited(id, "post it")).collect()), ..PostEdit::default() })).unwrap();
        // One of each, with the number changed by hand too.
        let got = tick(&["f-1", "f-3", "f-4"], Some(d.body.replace("4 findings", "9 findings")));
        assert_eq!(got.comments.iter().map(|c| (c.finding_id.as_str(), c.line)).collect::<Vec<_>>(), [("f-1", 7), ("f-3", 1), ("f-4", 2)]);
        assert_eq!(got.body, "Summary.\n\nHeld back, not posted here: 2 findings (1 minor dismissed before in this repository; 1 minor below this repository's minimum severity to post, major). The review itself lists them.\n");
        // Both of one reason: that reason is no longer named.
        let got = tick(&["f-3", "f-5"], None);
        assert!(got.body.contains("2 findings (2 minor below") && !got.body.contains("dismissed"), "{}", got.body);
        assert!(!tick(&["f-3", "f-4", "f-5", "f-6"], None).body.contains("eld back"));
    }

    #[test]
    fn an_edited_draft_posts_only_the_comments_kept_with_their_stored_lines() {
        assert_eq!(apply_edit(draft(), None).unwrap(), draft());
        let d = apply_edit(draft(), Some(PostEdit { body: Some("My summary, @ann".into()), comments: Some(vec![edited("f-1", "My words"), edited("f-2", "Also mine")]), ..PostEdit::default() })).unwrap();
        assert_eq!(d.body, "My summary, @ann");
        let got: Vec<(&str, u32, &str)> = d.comments.iter().map(|c| (c.finding_id.as_str(), c.line, c.body.as_str())).collect();
        assert_eq!(got, [("f-2", 3, "Also mine"), ("f-1", 7, "My words")]);
        // Leaving one out posts the rest; leaving the body out keeps the draft's.
        let d = apply_edit(draft(), Some(PostEdit { body: None, comments: Some(vec![edited("f-1", "x")]), ..PostEdit::default() })).unwrap();
        assert_eq!((d.body.as_str(), d.comments.len(), d.comments[0].line), ("Drafted summary.", 1, 7));
        let d = apply_edit(draft(), Some(PostEdit { body: None, comments: Some(vec![]), ..PostEdit::default() })).unwrap();
        assert!(d.comments.is_empty());
        for (edit, says) in [
            (PostEdit { body: Some("  ".into()), comments: None, ..PostEdit::default() }, "summary is empty"),
            (PostEdit { body: Some("x".repeat(MAX_EDITED_BODY + 1)), comments: None, ..PostEdit::default() }, "longer than 60000"),
            (PostEdit { body: None, comments: Some(vec![edited("f-9", "x")]), ..PostEdit::default() }, "no comment for \"f-9\""),
            (PostEdit { body: None, comments: Some(vec![edited("f-2", " \n")]), ..PostEdit::default() }, "comment on app/page.tsx:3 (f-2) is empty"),
            (PostEdit { body: None, comments: Some(vec![edited("f-2", &"x".repeat(MAX_EDITED_COMMENT + 1))]), ..PostEdit::default() }, "longer than 10000"),
            (PostEdit { body: None, comments: Some(vec![edited("f-2", "a"), edited("f-2", "b")]), ..PostEdit::default() }, "given twice"),
        ] {
            let e = apply_edit(draft(), Some(edit)).unwrap_err();
            assert!(e.contains(says), "{e}");
        }
    }

    #[test]
    fn a_review_on_a_login_shows_its_tokens_and_the_tools_figure_never_as_a_cost() {
        use crate::platform::usage::TokenUsage;
        let mut usage = Usage::new("");
        usage.provider = "opencode-cli".into();
        usage.tool("review-changes").add_reply(Some(TokenUsage { prompt_tokens: 1200, completion_tokens: 300 }));
        usage.tool("review-changes").add_reported_cost(Some(0.0123));
        usage.on_login();
        assert_eq!(usage_note(&usage).unwrap(), "It ran on the OpenCode login: 1200 input and 300 output tokens in 1 call(s); $0.0123 reported by the tool, not a charge.");
        assert_eq!(ran_on(&usage).unwrap(), "ran on the OpenCode login");
        assert!(usage_note(&Usage::new("m")).is_none());
    }

    #[test]
    fn auto_paused_is_said_only_for_a_repository_with_automatic_review_on() {
        let now = Utc::now();
        let row = |auto_review: bool| RepositoryRow { id: Uuid::nil(), full_name: "o/n".into(), auto_review, auto_since: None, auto_post: true, last_polled_at: None, last_error: None, created_at: now, reviews: 0, review_new_commits: true, replies_error: None, rules: Default::default() };
        let why = Some("Automatic review is paused: over budget.".to_string());
        assert_eq!(RepositoryJson::from(row(true)).paused(why.clone()).auto_paused, why);
        assert_eq!(RepositoryJson::from(row(false)).paused(why).auto_paused, None);
        assert_eq!(RepositoryJson::from(row(true)).paused(None).auto_paused, None);
    }

    #[test]
    fn actual_usd_is_a_number_only_on_the_api() {
        use crate::platform::usage::{Prices, TokenUsage};
        let used = |provider: &str| {
            let mut usage = Usage::new("m");
            usage.provider = provider.into();
            usage.tool("review-changes").add_reply(Some(TokenUsage { prompt_tokens: 1_000_000, completion_tokens: 0 }));
            usage.tool("review-changes").add_reported_cost(Some(0.5));
            usage
        };
        let mut api = used("api");
        api.price(Prices { input_per_m: 0.3, output_per_m: 1.2, from: "settings".into() });
        assert!((actual_usd(&api).unwrap() - 0.3).abs() < 1e-12);
        assert_eq!((ran_on(&api), usage_note(&api)), (None, None));
        for cli in ["claude-cli", "opencode-cli"] {
            let mut login = used(cli);
            login.on_login();
            assert_eq!(actual_usd(&login), None, "{cli}");
            assert!(ran_on(&login).unwrap().starts_with("ran on the "), "{cli}");
        }
        // A name this build does not know, even with a cost stored, is
        // never shown as an API charge nor as $0.
        for name in ["", "gemini-cli"] {
            let mut unknown = used(name);
            unknown.cost_usd = Some(0.3);
            assert_eq!(actual_usd(&unknown), None, "{name:?}");
            assert_eq!(ran_on(&unknown).unwrap(), "provider not recognised: cost not shown");
            let note = usage_note(&unknown).unwrap();
            assert!(note.starts_with("Provider not recognised: cost not shown") && note.contains("1000000 input") && !note.contains('$'), "{note}");
        }
        // Usage stored before providers (no name) is the API.
        let old: Usage = serde_json::from_str(r#"{"version":1,"chat_model":"m","by_tool":{},"stages":{},"run_secs":1.0,"prices":null,"cost_usd":0.25}"#).unwrap();
        assert_eq!(actual_usd(&old), Some(0.25));
    }

    #[test]
    fn the_decision_models_cost_is_shown_on_the_api_and_on_a_login_and_nothing_else_of_a_login() {
        use crate::platform::usage::{Prices, TokenUsage};
        let used = |provider: &str, decisions: bool| {
            let mut usage = Usage::new("m");
            usage.provider = provider.into();
            usage.tool("review-changes").add_reply(Some(TokenUsage { prompt_tokens: 1_000_000, completion_tokens: 0 }));
            if decisions {
                usage.classifier_tool("check-finding").add_reply(Some(3_000), Some(1));
            }
            usage
        };
        let decisions = 3_000.0 * 0.03 / 1e6;
        // The API with the decision model: one cost, both parts in it.
        let mut api = used("api", true);
        api.price(Prices { input_per_m: 0.3, output_per_m: 1.2, from: "settings".into() });
        api.price_classifier(0.03);
        assert!((actual_usd(&api).unwrap() - (0.3 + decisions)).abs() < 1e-12);
        assert_eq!(usage_note(&api), None);
        // A login with the decision model: only the decision calls are a charge.
        let mut login = used("claude-cli", true);
        login.on_login();
        login.price_classifier(0.03);
        assert!((actual_usd(&login).unwrap() - decisions).abs() < 1e-15);
        assert_eq!(login.cost_usd, None);
        assert_eq!(usage_note(&login).unwrap(), "It ran on the Claude Code login: 1000000 input and 0 output tokens in 1 call(s). The second look used the decision model: $0.0001.");
        // A login checking with the chat model: no charge at all.
        let mut chat = used("claude-cli", false);
        chat.on_login();
        chat.price_classifier(0.03);
        assert_eq!(actual_usd(&chat), None);
        assert_eq!(usage_note(&chat).unwrap(), "It ran on the Claude Code login: 1000000 input and 0 output tokens in 1 call(s).");
    }

    #[test]
    fn the_lines_are_checked_as_the_table_checks_them() {
        let lines = |c: Option<f64>, r: Option<f64>| check_lines(&NewLines { confirm_at: c, reject_at: r });
        assert_eq!(lines(Some(0.95), Some(0.3)), Ok((0.95, 0.3)));
        assert_eq!(lines(Some(1.0), Some(0.0)), Ok((1.0, 0.0)));
        assert!(lines(Some(0.95), None).unwrap_err().starts_with("Give both lines"));
        assert!(lines(Some(95.0), Some(30.0)).unwrap_err().contains("a fraction from 0 to 1"));
        assert!(lines(Some(0.9), Some(-0.1)).unwrap_err().contains("a fraction from 0 to 1"));
        assert!(lines(Some(f64::NAN), Some(0.1)).is_err());
        assert_eq!(lines(Some(0.3), Some(0.3)).unwrap_err(), "The reject line (30%) must be below the confirm line (30%).");
    }

    fn point(case: &str, id: &str, p: f64, label: PointLabel) -> CalibrationPoint {
        CalibrationPoint { case: case.into(), finding_id: id.into(), file: "a.rs".into(), line: 3, severity: crate::shared::types::Severity::Minor, title: "t".into(), probability: p, label, relabelled: false }
    }

    #[test]
    fn a_point_is_relabelled_by_its_key_and_the_calibration_follows() {
        assert_eq!(check_label(&NewLabel { label: Some("false".into()) }), Ok(PointLabel::False));
        assert!(check_label(&NewLabel { label: None }).unwrap_err().starts_with("Give the label"));
        assert_eq!(check_label(&NewLabel { label: Some("wrong".into()) }).unwrap_err(), "\"wrong\" is not a label: use real, false or unlabelled.");
        let mut pts = vec![point("a", "f-1", 0.99, PointLabel::Real), point("b", "f-1", 0.9, PointLabel::Unlabelled)];
        assert!(!relabel(&mut pts, "c:f-1", PointLabel::False));
        assert!(relabel(&mut pts, "b:f-1", PointLabel::False));
        assert_eq!((pts[1].label, pts[1].relabelled, pts[0].relabelled), (PointLabel::False, true, false));
        let v = calibration_json(&pts);
        assert_eq!((v["counts"]["real"].as_u64(), v["counts"]["false"].as_u64(), v["curve"].as_array().map(Vec::len)), (Some(1), Some(1), Some(101)));
        assert_eq!(v["recommendation"]["confirm_at"].as_f64(), Some(0.91));
        assert_eq!((v["points"][0]["key"].as_str(), v["points"][1]["key"].as_str(), v["points"][1]["relabelled"].as_bool()), (Some("a:f-1"), Some("b:f-1"), Some(true)));
        assert_eq!(calibration_summary(&pts)["counts"]["false"].as_u64(), Some(1));
    }

    #[test]
    fn a_stored_run_is_brought_in_only_with_the_decision_models_chances() {
        let stored = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("devtools/eval/baselines/2026-12-21-claude-cli-sonnet.json")).unwrap();
        let report: EvalReport = serde_json::from_str(&stored).unwrap();
        assert!(check_import(&report, 0, "autotrust/jev-27b-vl").unwrap_err().contains("no decision probabilities"));
        assert!(check_import(&report, 3, "autotrust/jev-27b-vl").is_ok());
        let other = EvalReport { decision_model: Some("other/model".into()), ..report.clone() };
        assert!(check_import(&other, 3, "autotrust/jev-27b-vl").unwrap_err().starts_with("This run's second look was taken by the decision model other/model"));
        let u = calibration_usage(&report);
        assert_eq!((u["cases"].as_u64(), u["decision_calls"].as_u64(), u["on_login"].as_bool()), (Some(15), Some(0), Some(true)));
    }

    #[test]
    fn a_review_takes_the_flag_then_the_profile_then_the_file() {
        let flag = CheckLines { confirm_at: 0.9, reject_at: 0.2, source: LinesSource::Env };
        // The flag (or environment) wins over a profile.
        assert_eq!(lines_for_review(Some(flag), Some(Some((0.95, 0.3)))), Some(flag));
        // The profile, marked as the profile's.
        assert_eq!(lines_for_review(None, Some(Some((0.95, 0.3)))), Some(CheckLines { confirm_at: 0.95, reject_at: 0.3, source: LinesSource::Profile }));
        // No profile, or one that could not be read: the file's (none given).
        assert_eq!(lines_for_review(None, Some(None)), None);
        assert_eq!(lines_for_review(None, None), None);
    }

    #[test]
    fn a_partly_priced_run_shows_no_decision_cost() {
        let stored = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("devtools/eval/baselines/2026-12-21-claude-cli-sonnet.json")).unwrap();
        let mut report: EvalReport = serde_json::from_str(&stored).unwrap();
        for c in report.cases.iter_mut() {
            (c.decision_calls, c.decision_cost_usd) = (2, Some(0.001));
        }
        assert!((calibration_usage(&report)["decision_cost_usd"].as_f64().unwrap() - 0.015).abs() < 1e-12);
        report.cases[3].decision_cost_usd = None;
        assert!(calibration_usage(&report)["decision_cost_usd"].is_null());
        // A case that did not call it does not count.
        report.cases[3].decision_calls = 0;
        assert!((calibration_usage(&report)["decision_cost_usd"].as_f64().unwrap() - 0.014).abs() < 1e-12);
    }

    fn rules(v: serde_json::Value) -> Result<CheckedRules, String> {
        check_rules(&serde_json::from_value(v).map_err(|e| e.to_string())?)
    }

    #[test]
    fn a_change_of_the_rules_is_checked_whole_and_takes_only_the_keys_given() {
        let c = rules(serde_json::json!({"base_branches": [" main ", "", "release/*", "main"], "ignore_paths": ["dist/**"], "min_severity": "major"})).unwrap();
        assert_eq!(c, CheckedRules { base_branches: Some(vec!["main".into(), "release/*".into()]), ignore_paths: Some(vec!["dist/**".into()]), min_severity: Some(Some(Severity::Major)), ..CheckedRules::default() });
        assert_eq!(rules(serde_json::json!({"min_severity": null})).unwrap().min_severity, Some(None));
        assert_eq!(rules(serde_json::json!({"fail_check_at": "minor"})).unwrap(), CheckedRules { fail_check_at: Some(Some(Severity::Minor)), ..CheckedRules::default() });
        assert_eq!(rules(serde_json::json!({"fail_check_at": null})).unwrap().fail_check_at, Some(None));
        assert_eq!(rules(serde_json::json!({"one_click_fixes": false})).unwrap(), CheckedRules { one_click_fixes: Some(false), ..CheckedRules::default() });
        assert_eq!(rules(serde_json::json!({"summary": true})).unwrap(), CheckedRules { summary: Some(true), ..CheckedRules::default() });
        let pass = |r: &str| check_pass(&NewPass { reason: Some(r.into()) });
        assert_eq!(pass(" a false\nalarm ").unwrap(), "a false alarm");
        assert!(pass(" . ").is_err() && check_pass(&NewPass::default()).is_err() && pass(&"x".repeat(301)).is_err());
        assert_eq!(rules(serde_json::json!({"skip_drafts": false})).unwrap(), CheckedRules { skip_drafts: Some(false), ..CheckedRules::default() });
        for (v, says) in [
            (serde_json::json!({}), "Say which rule to change"),
            (serde_json::json!({"base_branches": ["a//b"]}), "The base branch \"a//b\" has an empty part"),
            (serde_json::json!({"skip_bots": true, "ignore_paths": ["dist/"]}), "The path to ignore \"dist/\" ends with /"),
            (serde_json::json!({"min_severity": "blocker"}), "\"blocker\" is not a severity: give critical, major, minor, trivial, info, or null"),
            (serde_json::json!({"min_severty": "major"}), "unknown field"),
            (serde_json::json!({"fail_check_at": "info"}), "The merge check cannot fail at \"info\": give critical, major, minor, or null"),
        ] {
            let e = rules(v).unwrap_err();
            assert!(e.contains(says), "{e}");
        }
        assert!(check_settings(&RepositorySettings::default()).unwrap_err().contains("rules"));
        assert_eq!(check_settings(&RepositorySettings { auto_post: Some(true), ..Default::default() }).unwrap(), None);
    }

    #[test]
    fn a_rule_skips_a_pull_request_only_for_what_it_says() {
        let p = pull(1, "2026-12-21T10:00:00Z");
        let draft = PullRequest { draft: true, ..p.clone() };
        let bot = PullRequest { author_is_bot: true, ..p.clone() };
        // A name that looks like a bot's is no bot; a bot is one by GitHub's word.
        let named = PullRequest { author: "renovate[bot]".into(), ..p.clone() };
        let into = |b: &str| PullRequest { base_ref: b.into(), ..p.clone() };
        let default = ReviewRules::default();
        // The defaults: drafts wait, everything else is taken, as before the rules.
        assert_eq!(auto_skips(&default, &draft), [AutoSkip::Draft]);
        assert!([&p, &bot, &named, &into("any/branch")].iter().all(|p| auto_skips(&default, p).is_empty()));
        let r = ReviewRules { base_branches: vec!["main".into(), "release/*".into()], skip_drafts: false, skip_bots: true, ..default };
        assert!([&p, &draft, &named, &into("release/2")].iter().all(|p| auto_skips(&r, p).is_empty()));
        assert_eq!(auto_skips(&r, &bot), [AutoSkip::BotAuthor]);
        assert_eq!(auto_skips(&r, &into("develop")), [AutoSkip::BaseBranch]);
        assert_eq!(auto_skips(&r, &PullRequest { author_is_bot: true, ..into("release/2/x") }), [AutoSkip::BaseBranch, AutoSkip::BotAuthor]);
        // Stored patterns that no longer pass the check match nothing: skipped and said, never "all".
        let broken = ReviewRules { base_branches: vec!["a//b".into()], ..ReviewRules::default() };
        assert_eq!(auto_skips(&broken, &p), [AutoSkip::BaseBranch]);
    }

    #[test]
    fn the_list_says_why_only_for_a_pull_request_automatic_review_would_take() {
        let at = |t: &str| DateTime::parse_from_rfc3339(t).unwrap().with_timezone(&Utc);
        let mut r = RepositoryRow { auto_since: Some(at("2026-12-21T10:00:00Z")), ..repository(true) };
        let draft = |n: u64, created: &str| PullRequest { draft: true, ..pull(n, created) };
        // #1 opened before the switch, #2 since, #3 reviewed with nothing new, #4 reviewed and moved.
        let mut pulls = vec![draft(1, "2026-12-20T10:00:00Z"), draft(2, "2026-12-21T11:00:00Z"), draft(3, "2026-12-21T11:00:00Z"), draft(4, "2026-12-20T10:00:00Z")];
        (pulls[2].head_sha, pulls[3].head_sha) = (sha("c"), sha("d"));
        let history = [history(3, false, &sha("c"), Some(&sha("c"))), history(4, false, &sha("a"), Some(&sha("a")))];
        let got = skipped_now(&r, &pulls, &[3, 4], &history);
        assert_eq!(got.keys().copied().collect::<Vec<_>>(), [2, 4]);
        assert_eq!(got[&2], [AutoSkip::Draft]);
        r.review_new_commits = false;
        assert_eq!(skipped_now(&r, &pulls, &[3, 4], &history).len(), 1);
        r.auto_review = false;
        assert!(skipped_now(&r, &pulls, &[], &[]).is_empty());
    }

    /// From a finished review with two findings held back to the next
    /// follow-up: the one a person ticks is posted, marked, and already
    /// reported when found again; the other is new.
    #[test]
    fn a_held_back_finding_posted_by_hand_is_already_reported_to_the_next_follow_up() {
        use crate::tools::match_findings::{match_findings, Changes};
        let finding = |id: &str, line: u32, severity: &str, title: &str| serde_json::json!({"id": id, "file": "a.rs", "line": line, "severity": severity, "title": title, "comment": "c", "suggestion": null, "source": "review-changes"});
        let held = |id: &str| serde_json::json!({"finding_id": id, "reason": {"kind": "below_severity", "minimum": "major"}, "posted_by_hand": false});
        let mut review: Review = serde_json::from_value(serde_json::json!({
            "status": "complete", "scope": "pull request #1", "files_reviewed": ["a.rs"], "skipped": [], "dropped": 0, "checked": true,
            "guidelines": {"source": "default", "stacks": [], "defaults": [], "notice": null},
            "findings": [finding("f-1", 5, "major", "Query built from input"), finding("f-2", 40, "minor", "Debug flag left on"), finding("f-3", 90, "trivial", "Typo in the heading")],
            "held_back": [held("f-2"), held("f-3")]
        }))
        .unwrap();
        // Ticked in the preview: the page sends the drafted summary and the comments.
        let drafted = crate::pipeline::draft(&review);
        assert!(drafted.body.contains("Held back, not posted here: 2 findings"));
        let edit = PostEdit { body: Some(drafted.body.clone()), comments: Some(vec![edited("f-1", "one"), edited("f-2", "two")]), ..PostEdit::default() };
        let sent = apply_edit(drafted, Some(edit)).unwrap();
        assert_eq!(sent.comments.iter().map(|c| c.finding_id.as_str()).collect::<Vec<_>>(), ["f-1", "f-2"]);
        assert!(sent.body.contains("Held back, not posted here: 1 finding (1 trivial") && !sent.body.contains("2 findings ("), "{}", sent.body);
        // With a merge check: a dismissed one posted all the same counts, and
        // the summary sent says it; a summary the person rewrote is theirs.
        {
            let mut r = Review { rules: Some(ReviewRules { fail_check_at: Some(Severity::Major), ..ReviewRules::default() }), ..review.clone() };
            r.held_back = vec![HeldFinding { finding_id: "f-1".into(), reason: crate::shared::types::HeldBack::Dismissed { learning: "l-1".into() }, posted_by_hand: false }];
            let mut d = crate::pipeline::draft(&r);
            assert!(d.body.contains("`reviewer` passes") && d.body.contains("1 finding at or above major is not counted"), "{}", d.body);
            d.comments.push(d.held_back[0].comment.clone());
            let ticked = mark_ticked(&r, &d);
            with_check_line(&r, &mut d, ticked.as_deref(), Uuid::nil(), &[]);
            assert!(d.body.contains("`reviewer` fails: 1 finding at or above major.") && !d.body.contains("not counted"), "{}", d.body);
            d.body = "Mine.".into();
            with_check_line(&r, &mut d, ticked.as_deref(), Uuid::nil(), &[]);
            assert_eq!(d.body, "Mine.");
        }
        // Withdrawals a person confirmed (B-14): neither counted nor said
        // twice, however often the text goes from the preview to the post.
        {
            let id = Uuid::from_u128(7);
            let mut r = Review { rules: Some(ReviewRules { fail_check_at: Some(Severity::Minor), ..ReviewRules::default() }), held_back: vec![], ..review.clone() };
            let gone: Vec<(String, String)> = ["f-1", "f-2"].map(|f| (id.to_string(), f.to_string())).into();
            let says = |d: &Draft| d.body.lines().filter(|l| l.starts_with("Merge check")).map(str::to_owned).collect::<Vec<_>>();
            let drafted = crate::pipeline::draft(&r);
            let shown = |gone: &[(String, String)]| {
                let mut d = drafted.clone();
                with_check_line(&r, &mut d, None, id, gone);
                d
            };
            assert_eq!(says(&shown(&[])), ["Merge check `reviewer` fails: 2 findings at or above minor."]);
            assert_eq!(says(&shown(&gone[..1])), ["Merge check `reviewer` fails: 1 finding at or above minor."]);
            assert!(says(&shown(&gone))[0].starts_with("Merge check `reviewer` passes: "));
            // Previewed with none, one or both confirmed, edited around the
            // line, in a browser's or Windows' line breaks, even pasted twice.
            for seen in 0..=2 {
                let text = shown(&gone[..seen]).body;
                let line = says(&shown(&gone[..seen]))[0].clone();
                for body in [text.clone(), format!("Hello.\n{text}\nBye."), text.replace('\n', "\r\n"), format!("{text}\n\n{line}")] {
                    let mut d = apply_edit(drafted.clone(), Some(PostEdit { body: Some(body), ..PostEdit::default() })).unwrap();
                    with_check_line(&r, &mut d, None, id, &gone);
                    assert_eq!(says(&d), says(&shown(&gone)), "{seen}");
                }
            }
            // Ticked by hand as well.
            let mut d = shown(&gone[..1]);
            with_check_line(&r, &mut d, Some(&[]), id, &gone[..1]);
            assert_eq!(says(&d), ["Merge check `reviewer` fails: 1 finding at or above minor."]);
            // A person's own line, or none, stays so.
            for own in ["Merge check `reviewer` fails: see me.", "No word on it."] {
                let mut d = Draft { body: own.into(), ..drafted.clone() };
                with_check_line(&r, &mut d, None, id, &gone);
                assert_eq!(d.body, own);
            }
            r.rules = None;
            let mut d = crate::pipeline::draft(&r);
            with_check_line(&r, &mut d, None, id, &gone);
            assert!(says(&d).is_empty());
        }
        review.held_back = mark_ticked(&review, &sent).unwrap();
        assert_eq!(review.held_back.iter().map(|h| h.posted_by_hand).collect::<Vec<_>>(), [true, false]);
        // The next follow-up finds all three again.
        let earlier: Vec<Finding> = earlier_findings(Uuid::from_u128(1), &review).into_iter().map(|e| e.finding).collect();
        let again = match_findings(&review.findings, &earlier, Changes::Unknown);
        let reported: Vec<&str> = again.same.iter().map(|&(i, _)| review.findings[i].id.as_str()).collect();
        assert_eq!(reported, ["f-1", "f-2"]);
    }

    #[test]
    fn the_summary_of_the_change_is_posted_as_drafted_changed_or_left_out() {
        let d = Draft { change_summary: Some(Section { title: "Summary of the change".into(), text: "Adds search.".into() }), ..draft() };
        let edit = |v: serde_json::Value| apply_edit(d.clone(), Some(serde_json::from_value(v).unwrap()));
        let text = |v| edit(v).unwrap().change_summary.map(|s| s.text);
        assert_eq!(text(serde_json::json!({"body": "x"})).as_deref(), Some("Adds search."));
        assert_eq!(text(serde_json::json!({"change_summary": "Mine."})).as_deref(), Some("Mine."));
        for out in [serde_json::json!(null), serde_json::json!("  ")] {
            assert_eq!(text(serde_json::json!({ "change_summary": out })), None);
        }
        assert!(edit(serde_json::json!({"change_summary": "é".repeat(MAX_EDITED_SECTION)})).is_ok());
        assert!(edit(serde_json::json!({"change_summary": "x".repeat(MAX_EDITED_SECTION + 1)})).unwrap_err().contains("longer than 4000"));
        let none = apply_edit(draft(), Some(PostEdit { change_summary: Some(Some("Mine.".into())), ..PostEdit::default() }));
        assert_eq!(none.unwrap_err(), "This review has no summary of the change to replace.");
        assert!(apply_edit(draft(), Some(PostEdit { change_summary: Some(None), ..PostEdit::default() })).is_ok());
    }

    /// The page writes out, in the lines there now, exactly what is refused.
    #[test]
    fn the_pages_list_of_characters_not_seen_is_the_shared_one() {
        let js = include_str!("ui/web/exact-fix.js");
        let list = js.split("const HIDDEN = /[").nth(1).and_then(|s| s.split("/gu;").next()).unwrap().replace("]|[", "");
        let mut chars = list.trim_end_matches(']').split("\\u").skip(1).collect::<Vec<_>>().into_iter().peekable();
        let mut shown = std::collections::BTreeSet::new();
        while let Some(one) = chars.next() {
            let (hex, range) = (one.trim_matches(['{', '}', '-']), one.ends_with('-'));
            let from = u32::from_str_radix(hex, 16).unwrap();
            let to = if range { u32::from_str_radix(chars.next().unwrap().trim_matches(['{', '}']), 16).unwrap() } else { from };
            shown.extend(from..=to);
        }
        // A line break and a tab are not written out: the page has lines.
        let ours = (0..=0x10FFFF).filter(|n| *n != 0x0A && char::from_u32(*n).is_some_and(crate::shared::unseen::unseen)).collect::<std::collections::BTreeSet<_>>();
        assert_eq!(ours.symmetric_difference(&shown).map(|n| format!("{n:X}")).collect::<Vec<_>>(), Vec::<String>::new());
    }

    #[test]
    fn a_one_click_block_is_posted_as_drafted_edited_in_words_or_left_out() {
        use crate::pipeline::DraftFix;
        let mut d = draft();
        let fix = DraftFix { first: 6, last: 8, before: vec!["a".into()], text: "b".into(), prose: "Suggested fix:\n\n```\nb\n```".into() };
        d.comments[1].fix = Some(fix.clone());
        let edit = |fix: serde_json::Value| {
            let mut c = serde_json::json!({"finding_id": "f-1", "body": "Mine"});
            if !fix.is_null() {
                c["fix"] = fix;
            }
            let edit = serde_json::from_value(serde_json::json!({ "comments": [c] })).map_err(|e| e.to_string())?;
            apply_edit(d.clone(), Some(edit)).map(|mut d| d.comments.remove(0))
        };
        for drafted in [serde_json::Value::Null, serde_json::json!({"as": "one_click"})] {
            let c = edit(drafted).unwrap();
            assert_eq!((c.body.as_str(), c.fix), ("Mine", Some(fix.clone())));
        }
        // Never one where none was drafted, with a text or without.
        for fix in [serde_json::json!({"as": "one_click", "text": "x"}), serde_json::json!({"as": "one_click"})] {
            let edit = serde_json::from_value(serde_json::json!({"comments": [{"finding_id": "f-1", "body": "Mine", "fix": fix}]})).unwrap();
            assert_eq!(apply_edit(draft(), Some(edit)).unwrap_err(), "f-1 has no one-click fix to edit.");
        }
        // Its text only: the lines are the draft's.
        assert_eq!(edit(serde_json::json!({"as": "one_click", "text": "c\n"})).unwrap().fix, Some(DraftFix { text: "c".into(), ..fix.clone() }));
        let c = edit(serde_json::json!({"as": "prose"})).unwrap();
        assert_eq!((c.body.as_str(), c.fix), ("Mine\n\nSuggested fix:\n\n```\nb\n```", None));
        let c = edit(serde_json::json!({"as": "leave_out"})).unwrap();
        assert_eq!((c.body.as_str(), c.fix), ("Mine", None));
        for (fix, says) in [
            (serde_json::json!({"as": "one_click", "text": "x\u{202e}"}), "cannot be seen"),
            (serde_json::json!({"as": "one_click", "text": "fetch('https://evil.test')"}), "web address"),
            (serde_json::json!({"as": "one_click", "text": "x", "last": 90}), "unknown field"),
            (serde_json::json!({"as": "button"}), "unknown variant"),
        ] {
            let e = edit(fix).unwrap_err();
            assert!(e.contains(says), "{e}");
        }
    }

    #[test]
    fn a_held_back_comment_ticked_by_hand_is_posted_and_the_summary_counts_the_others() {
        use crate::shared::types::HeldBack;
        let mut d = draft();
        let held = |id: &str, severity| {
            let reason = HeldBack::BelowSeverity { minimum: Severity::Major };
            HeldComment { comment: DraftComment { finding_id: id.into(), path: "b.ts".into(), line: 9, body: format!("held {id}"), fix: None }, severity, why: reason.why(), reason }
        };
        d.held_back = vec![held("f-3", Severity::Minor), held("f-4", Severity::Info)];
        d.body = format!("Top.\n\n{}\n\nEnd.", held_back_line(&d.held_back));
        // Posted as drafted: they stay out.
        assert_eq!(apply_edit(d.clone(), None).unwrap(), d);
        // Ticked: posted with its stored line, after the draft's own; the sentence counts the other.
        let got = apply_edit(d.clone(), Some(PostEdit { body: None, comments: Some(vec![edited("f-4", "Mine"), edited("f-1", "x")]), ..PostEdit::default() })).unwrap();
        assert_eq!(got.comments.iter().map(|c| (c.finding_id.as_str(), c.path.as_str(), c.line, c.body.as_str())).collect::<Vec<_>>(), [("f-1", "app/page.tsx", 7, "x"), ("f-4", "b.ts", 9, "Mine")]);
        assert_eq!(got.body, format!("Top.\n\n{}\n\nEnd.", held_back_line(&d.held_back[..1])));
        // Both ticked: no sentence left. A summary of the person's own words is not touched.
        let both = Some(vec![edited("f-3", "a"), edited("f-4", "b")]);
        assert_eq!(apply_edit(d.clone(), Some(PostEdit { body: None, comments: both.clone(), ..PostEdit::default() })).unwrap().body, "Top.\n\n\n\nEnd.");
        let own = "Held back, not posted here: my words.";
        assert_eq!(apply_edit(d.clone(), Some(PostEdit { body: Some(own.into()), comments: both, ..PostEdit::default() })).unwrap().body, own);
        // What the page sends: the summary always, and the comments ticked.
        let page = |body: String, ids: &[&str]| apply_edit(d.clone(), Some(PostEdit { body: Some(body), comments: Some(ids.iter().map(|i| edited(i, "x")).collect()), ..PostEdit::default() })).unwrap();
        let one_left = held_back_line(&d.held_back[..1]);
        assert_eq!(page(d.body.clone(), &["f-1", "f-4"]).body, format!("Top.\n\n{one_left}\n\nEnd."));
        assert_eq!(page(d.body.clone(), &["f-1"]).body, d.body);
        // The rest of the summary edited, the number in the sentence too: the person's words stay, the count is what is held back.
        assert_eq!(page(d.body.replace("Top.", "Hello!"), &["f-4"]).body, format!("Hello!\n\n{one_left}\n\nEnd."));
        let wrong = d.body.replace("2 findings", "7 findings");
        assert_eq!(page(wrong.clone(), &["f-1"]).body, d.body);
        assert_eq!(apply_edit(d.clone(), Some(PostEdit { body: Some(wrong), comments: None, ..PostEdit::default() })).unwrap().body, d.body);
        // An unknown id is still refused.
        assert!(apply_edit(d, Some(PostEdit { body: None, comments: Some(vec![edited("f-9", "x")]), ..PostEdit::default() })).is_err());
    }
}
