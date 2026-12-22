//! The record of one review: what a finished (or failed) review already
//! knows, in one plain, queryable shape, for adding reviews up (the
//! insights module) without reading the review's own JSON. Built from
//! what the run stored (`Review`, `Usage`, `PromptsUsed`) and the row's
//! facts the caller knows (when, where from, what it cost); no model text
//! is copied in (no title, comment or reason), only ids, labels, counts
//! and times.
//!
//! Layer 3, beside the run: the code reviewer builds records from its
//! rows, and the shell hands them to the insights module, so neither
//! module imports the other.

use crate::platform::prompts::PromptsUsed;
use crate::platform::provider::{Provider, StoredProvider};
use crate::platform::usage::{LinesUsed, Usage};
use crate::shared::types::{CheckedBy, Review, Status, Verdict};
use chrono::{DateTime, Utc};
use serde::Serialize;
use std::collections::BTreeMap;
use uuid::Uuid;

/// One review as the record has it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ReviewRecord {
    pub id: Uuid,
    /// `done` or `failed` (the row's status).
    pub status: String,
    /// How a done review ended: `complete`, `incomplete` or
    /// `nothing_to_review`; `None` for a failed one.
    pub outcome: Option<String>,
    pub created_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    /// Seconds it waited in the queue.
    pub wait_secs: Option<f64>,
    /// Seconds it ran: the run's own clock, else start to finish.
    pub duration_secs: Option<f64>,
    /// Seconds per stage (`fetching`, `splitting`, `dependencies`,
    /// `indexing`, `reviewing`, `checking`).
    pub stages: BTreeMap<String, f64>,
    /// `pull`, `checkout` or `pasted`.
    pub source: String,
    /// `owner/name` for a pull request, the checkout's folder name for a
    /// checkout; `None` for a pasted diff.
    pub repository: Option<String>,
    pub pull_number: Option<u64>,
    /// `manual` or `auto`.
    pub trigger: String,
    /// `api`, `claude-cli`, `opencode-cli`; `None` when nothing was used.
    pub provider: Option<String>,
    /// The chat model asked; `None` when a command-line agent used its own default.
    pub chat_model: Option<String>,
    /// The decision model, when the second look used it.
    pub decision_model: Option<String>,
    /// The models of each job that bears on the findings (not the
    /// summary's) in one line, efforts and base URLs included
    /// (`Usage::combination`), so two combinations never read as one; `None`
    /// for a review stored before they were recorded.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub models: Option<String>,
    /// The fingerprint of the instructions the run used.
    pub instructions: Option<String>,
    /// `request`, `repository` or `default`.
    pub guidelines: Option<String>,
    /// The default guideline files used (`general`, `owasp`, `react`, ...).
    pub guideline_files: Vec<String>,
    /// The stacks detected.
    pub stacks: Vec<String>,
    /// What it was billed (`None` when unknown or on a login with nothing billed).
    pub cost_usd: Option<f64>,
    /// What it was billed, split by model, and how: on the API, on a
    /// login, never run, or unknown (for the costs module).
    pub charges: Charges,
    pub requests: Requests,
    /// Findings the reviewer proposed that pointed at no line of the diff.
    pub dropped: u32,
    /// Files (or parts) that should have been reviewed and were not.
    pub not_reviewed: u32,
    pub second_look: SecondLook,
    /// Findings per severity (every severity present, 0 included).
    pub severities: BTreeMap<String, u32>,
    pub findings: Vec<FindingRecord>,
    /// The head commit the review covered (a pull request's).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head_sha: Option<String>,
    /// For a follow-up: the earlier review it follows and how its findings
    /// relate to the earlier ones, by ids only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub follow_up: Option<FollowUpRecord>,
    /// When it was posted to its pull request.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub posted_at: Option<DateTime<Utc>>,
    /// Where its line comments are on the git host, to read their
    /// reactions; not answered (it holds paths from the repository).
    #[serde(skip)]
    pub posted: Option<PostedComments>,
}

/// A finding of an earlier review, by ids: the review that first reported
/// it and its id there.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct EarlierRef {
    pub review_id: String,
    pub finding_id: String,
}

/// A finding of this review that an earlier one reported first.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SameAsRecord {
    /// This review's finding.
    pub finding_id: String,
    /// The finding as first reported.
    pub first: EarlierRef,
}

/// What a follow-up said about the earlier findings (`review.follow_up`),
/// by ids only (decision 0029).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FollowUpRecord {
    /// The earlier review it follows.
    pub follows: Option<Uuid>,
    /// The whole pull request was reviewed instead of the new commits
    /// (a rewritten history, a failed comparison, the base merged in):
    /// earlier lines could not be followed.
    pub whole: bool,
    pub already_reported: Vec<SameAsRecord>,
    /// Earlier findings whose lines the new commits changed or removed and
    /// that were not found again.
    pub lines_changed: Vec<EarlierRef>,
    /// Earlier findings not found again whose lines were left as they were.
    pub carried: Vec<EarlierRef>,
}

/// A posted review's line comments as drafted: which finding each is on,
/// and where.
#[derive(Debug, Clone, PartialEq)]
pub struct PostedComments {
    /// The host's id of the posted review (from its address), when known.
    pub host_review_id: Option<u64>,
    /// (finding id, path, line) of each line comment the draft has.
    pub comments: Vec<(String, String, u32)>,
}

/// The host's id of a posted review from its address
/// (`...#pullrequestreview-123`).
pub fn host_review_id(url: &str) -> Option<u64> {
    let (_, id) = url.rsplit_once("#pullrequestreview-")?;
    id.parse().ok().filter(|n| *n > 0)
}

/// What a review was billed, split into the chat model and the decision
/// model, and how it ran. A figure is `None` when it is not known, never 0
/// in its place; a login's own reported figure is kept apart and is not a
/// charge.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Charges {
    /// `api`: every call billed per call; `login`: the chat calls ran on a
    /// subscription's login (Claude Code, OpenCode) and are not charged,
    /// only the decision model's calls are; `none`: it never started, so
    /// nothing was called; `unknown`: nothing stored though it ran, or a
    /// provider this build does not know.
    pub billing: String,
    /// The chat model's calls billed: on a login only a second look or
    /// a summary on a chat model of its own on the API (0 with none); 0 with no call;
    /// `None` when not known (no price).
    pub chat_usd: Option<f64>,
    /// Of `chat_usd`, the summary of the change; `None` when not known.
    pub summary_usd: Option<f64>,
    /// Calls given up before an answer that may have been billed (the
    /// summary's): in none of these figures, which are then the least it was.
    pub given_up: u64,
    /// The decision model's calls billed (on a login too): 0 with no call;
    /// `None` when it was called and has no price.
    pub decision_usd: Option<f64>,
    /// On a login: the tool's own reported figure. Not a charge: never
    /// part of a billed sum.
    pub reported_usd: Option<f64>,
}

impl Charges {
    /// Chat and decision together; `None` when either is not known.
    pub fn billed_usd(&self) -> Option<f64> {
        Some(self.chat_usd? + self.decision_usd?)
    }
}

/// The charges of a review from its stored usage; `ran` is whether it
/// started at all.
pub fn charges(usage: Option<&Usage>, ran: bool) -> Charges {
    let unknown = |billing: &str| Charges { billing: billing.into(), chat_usd: None, summary_usd: None, decision_usd: None, reported_usd: None, given_up: 0 };
    let Some(u) = usage else {
        return if ran { unknown("unknown") } else { Charges { billing: "none".into(), chat_usd: Some(0.0), summary_usd: Some(0.0), decision_usd: Some(0.0), reported_usd: None, given_up: 0 } };
    };
    // Only calls that got a reply are counted in tokens and priced.
    let decision = if u.classifier_total().calls == 0 { Some(0.0) } else { u.classifier_cost_usd };
    let summary_usd = u.billed_for(super::summary::TOOL);
    let given_up = u.given_up_billed();
    match Provider::from_stored(&u.provider) {
        StoredProvider::Known(Provider::Api) => {
            // `cost_usd` is the chat calls plus the decision model's cost when priced.
            let chat = match u.cost_usd {
                Some(all) => Some((all - u.classifier_cost_usd.unwrap_or(0.0)).max(0.0)),
                None if u.total().calls == 0 => Some(0.0),
                None => None,
            };
            Charges { billing: "api".into(), chat_usd: chat, summary_usd, decision_usd: decision, reported_usd: None, given_up }
        }
        // On a login the chat calls are not charged, except a second look or
        // a summary on a chat model of its own on the API (decisions 0032 and
        // 0038), billed per call.
        StoredProvider::Known(_) => Charges { billing: "login".into(), chat_usd: Some(u.other_billed_usd.unwrap_or(0.0)), summary_usd, decision_usd: decision, reported_usd: u.reported_cost_usd, given_up },
        StoredProvider::Unknown(_) => unknown("unknown"),
    }
}

/// The model requests of a review, chat and decision.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Requests {
    /// Chat requests that got a reply.
    pub chat_calls: u64,
    /// Chat requests that got no reply at all (network or HTTP error).
    pub no_answer: u64,
    /// Chat replies that used every output token before answering.
    pub out_of_tokens: u64,
    /// Chat replies that came back but could not be used.
    pub unusable: u64,
    /// Chat requests asked again.
    pub retries: u64,
    /// Decision-model requests that got a reply.
    pub decision_calls: u64,
    /// Decision-model requests that got no reply.
    pub decision_no_answer: u64,
    /// Decision-model requests asked again.
    pub decision_retries: u64,
}

/// What the second look said, over the review's findings.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct SecondLook {
    /// `decision` or `chat`; `mixed` when some findings were checked by
    /// each; `None` when no finding was checked.
    pub by: Option<String>,
    /// The decision model's lines, when it checked.
    pub lines: Option<LinesUsed>,
    pub confirmed: u32,
    pub unsure: u32,
    pub rejected: u32,
    /// Checked, but the check could not be made.
    pub not_checked: u32,
    /// Never sent to the second look (secrets, dependencies, checks off).
    pub unchecked: u32,
}

/// One finding, without its words.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FindingRecord {
    /// `f-1`, as in the review.
    pub id: String,
    pub severity: String,
    /// The tool that made it (`review-changes`, `scan-secrets`, `scan-dependencies`).
    pub tool: String,
    /// The second look's verdict; `None` when it was not sent to it.
    pub verdict: Option<String>,
    /// The decision model's chance that it is real.
    pub probability: Option<f64>,
    /// The chat model's own confidence in its verdict.
    pub confidence: Option<f64>,
    pub owasp: Option<String>,
    /// A rule or a learning of the repository held it back from posting (and nobody
    /// posted it by hand), so its author was not shown it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub held_back: bool,
    /// It was held back and a person posted it by hand: its author was
    /// shown it. Never with `held_back`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub posted_by_hand: bool,
    /// The learning it matched (decision 0035): with `held_back`, why;
    /// without, a critical finding only labelled, or one posted by hand.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub learning: Option<String>,
    /// The model withdrew it after a reply (decision 0043): no mark of a
    /// person's, and never counted as one.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub withdrawn: bool,
}

/// The row's facts the caller knows.
#[derive(Debug, Clone)]
pub struct Row {
    pub id: Uuid,
    pub status: String,
    pub created_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    pub source: String,
    pub repository: Option<String>,
    pub pull_number: Option<u64>,
    pub trigger: String,
    pub cost_usd: Option<f64>,
    /// The earlier review a follow-up follows.
    pub follows: Option<Uuid>,
    pub head_sha: Option<String>,
    pub posted_at: Option<DateTime<Utc>>,
    pub posted_url: Option<String>,
}

fn secs(from: Option<DateTime<Utc>>, to: Option<DateTime<Utc>>) -> Option<f64> {
    let (a, b) = (from?, to?);
    Some(((b - a).num_milliseconds() as f64 / 1000.0).max(0.0))
}

fn some(s: &str) -> Option<String> {
    Some(s.trim()).filter(|s| !s.is_empty()).map(str::to_owned)
}

/// The draft's line comments, and those of held-back findings a person
/// ticked when posting (over the draft's limit too).
fn with_ticked(draft: super::Draft, review: &Review) -> Vec<super::DraftComment> {
    let mut comments = draft.comments;
    for h in review.held_back.iter().filter(|h| h.posted_by_hand) {
        if let Some(f) = review.findings.iter().find(|f| f.id == h.finding_id && !comments.iter().any(|c| c.finding_id == f.id)) {
            comments.push(super::DraftComment { finding_id: f.id.clone(), path: f.file.clone(), line: f.line, body: String::new(), fix: None });
        }
    }
    comments
}

/// The line comments a review is posted with, as drafted, to know them
/// again on the host.
pub fn posted_lines(review: &Review) -> Vec<super::DraftComment> {
    with_ticked(super::draft(review), review)
}

/// Where a comment may stand on the host: on its finding's line, and on
/// the last line of its one-click block when it was posted with one
/// (whether it was is not stored).
fn at_lines(review: &Review, c: super::DraftComment) -> Vec<(String, String, u32)> {
    let block = review.exact_fix(&c.finding_id).and_then(|x| x.fix()).map(|f| f.last).filter(|l| *l != c.line);
    std::iter::once(c.line).chain(block).map(|line| (c.finding_id.clone(), c.path.clone(), line)).collect()
}

/// The record of one review from what was stored with it.
pub fn record(row: Row, review: Option<&Review>, usage: Option<&Usage>, prompts: Option<&PromptsUsed>) -> ReviewRecord {
    let mut requests = Requests::default();
    if let Some(u) = usage {
        let chat = u.total();
        let decision = u.classifier_total();
        requests = Requests {
            chat_calls: chat.calls,
            no_answer: chat.failed_calls,
            out_of_tokens: chat.out_of_tokens,
            unusable: chat.unusable_replies,
            retries: chat.retries,
            decision_calls: decision.calls,
            decision_no_answer: decision.failed_calls,
            decision_retries: decision.retries,
        };
    }
    let mut severities: BTreeMap<String, u32> = crate::shared::types::Severity::ALL.iter().map(|s| (s.name().to_string(), 0)).collect();
    let mut look = SecondLook::default();
    let mut findings = Vec::new();
    for f in review.map(|r| r.findings.as_slice()).unwrap_or_default() {
        *severities.entry(f.severity.name().to_string()).or_default() += 1;
        match &f.check {
            None => look.unchecked += 1,
            Some(c) => {
                match c.verdict {
                    Verdict::Confirmed => look.confirmed += 1,
                    Verdict::Unsure => look.unsure += 1,
                    Verdict::Rejected => look.rejected += 1,
                    Verdict::NotChecked => look.not_checked += 1,
                }
                let by = match c.by {
                    CheckedBy::Decision => "decision",
                    CheckedBy::Chat => "chat",
                };
                // Checked partly by each model: said, not hidden behind the first.
                look.by = match look.by.as_deref() {
                    None => Some(by.to_string()),
                    Some(seen) if seen == by => look.by,
                    Some(_) => Some("mixed".to_string()),
                };
            }
        }
        findings.push(FindingRecord {
            id: f.id.clone(),
            severity: f.severity.name().to_string(),
            tool: f.source.clone(),
            verdict: f.check.as_ref().map(|c| c.verdict.name().to_string()),
            probability: f.check.as_ref().and_then(|c| c.probability),
            confidence: f.check.as_ref().and_then(|c| c.confidence),
            owasp: f.owasp.clone(),
            // `held` leaves out one posted by hand.
            held_back: review.is_some_and(|r| r.held(&f.id).is_some()),
            withdrawn: false,
            posted_by_hand: review.is_some_and(|r| r.held_back.iter().any(|h| h.finding_id == f.id && h.posted_by_hand)),
            learning: review.and_then(|r| r.learnings.as_ref()?.of(&f.id)).map(|m| m.learning.clone()),
        });
    }
    look.lines = usage.and_then(|u| u.decision_lines.clone());
    let outcome = review.map(|r| {
        match r.status {
            Status::Complete => "complete",
            Status::Incomplete => "incomplete",
            Status::NothingToReview => "nothing_to_review",
        }
        .to_string()
    });
    let follow_up = review.and_then(|r| r.follow_up.as_ref()).map(|u| {
        let earlier = |review_id: &str, finding_id: &str| EarlierRef { review_id: review_id.to_string(), finding_id: finding_id.to_string() };
        FollowUpRecord {
            follows: row.follows,
            whole: u.whole.is_some(),
            already_reported: u.already_reported.iter().map(|s| SameAsRecord { finding_id: s.finding_id.clone(), first: earlier(&s.review_id, &s.earlier_id) }).collect(),
            lines_changed: u.lines_changed.iter().map(|c| earlier(&c.review_id, &c.finding.id)).collect(),
            carried: u.carried.iter().map(|c| earlier(&c.review_id, &c.finding.id)).collect(),
        }
    });
    // The line comments a posted review has: its draft's (an edited post
    // may have left some out; those are simply not found on the host).
    let posted = match (row.posted_at, review) {
        (Some(_), Some(r)) if row.source == "pull" => Some(PostedComments {
            host_review_id: row.posted_url.as_deref().and_then(host_review_id),
            comments: with_ticked(super::draft(r), r).into_iter().flat_map(|c| at_lines(r, c)).collect(),
        }),
        _ => None,
    };
    let duration = usage.map(|u| u.run_secs).filter(|s| *s > 0.0).or_else(|| secs(row.started_at, row.finished_at));
    ReviewRecord {
        id: row.id,
        outcome: if row.status == "done" { outcome } else { None },
        status: row.status,
        created_at: row.created_at,
        started_at: row.started_at,
        finished_at: row.finished_at,
        wait_secs: secs(Some(row.created_at), row.started_at),
        duration_secs: duration,
        stages: usage.map(|u| u.stages.clone()).unwrap_or_default(),
        source: row.source,
        repository: row.repository,
        pull_number: row.pull_number,
        trigger: row.trigger,
        provider: usage.map(|u| u.provider.clone()),
        chat_model: usage.and_then(|u| some(&u.chat_model)),
        decision_model: usage.and_then(|u| some(&u.classifier_model)),
        models: usage.and_then(super::finding_models),
        instructions: prompts.and_then(|p| some(&p.fingerprint)),
        guidelines: review.and_then(|r| serde_json::to_value(r.guidelines.source).ok()).and_then(|v| v.as_str().map(str::to_owned)),
        guideline_files: review.map(|r| r.guidelines.defaults.clone()).unwrap_or_default(),
        stacks: review.map(|r| r.guidelines.stacks.clone()).unwrap_or_default(),
        cost_usd: row.cost_usd,
        charges: charges(usage, row.started_at.is_some()),
        requests,
        dropped: review.map(|r| r.dropped).unwrap_or(0),
        not_reviewed: review.map(|r| (r.skipped.iter().filter(|s| !s.by_design).count() + r.cut.as_ref().map_or(0, |c| c.left_out.len())) as u32).unwrap_or(0),
        second_look: look,
        severities,
        findings,
        head_sha: row.head_sha,
        follow_up,
        posted_at: row.posted_at,
        posted,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::usage::{LinesSource, TokenUsage};
    use serde_json::json;

    fn row(status: &str) -> Row {
        let t = |s: &str| DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc);
        Row {
            id: Uuid::nil(),
            status: status.into(),
            created_at: t("2026-12-20T10:00:00Z"),
            started_at: Some(t("2026-12-20T10:00:05Z")),
            finished_at: Some(t("2026-12-20T10:00:45Z")),
            source: "pull".into(),
            repository: Some("o/n".into()),
            pull_number: Some(3),
            trigger: "auto".into(),
            cost_usd: Some(0.01),
            follows: None,
            head_sha: None,
            posted_at: None,
            posted_url: None,
        }
    }

    /// A record is written out and never read back: it is made each time from
    /// the stored review, so it is that which has to load, however old.
    #[test]
    fn a_review_stored_before_there_were_withdrawals_makes_a_record() {
        let old = json!({"status": "complete", "scope": "x", "files_reviewed": ["a.rs"], "skipped": [], "dropped": 0, "checked": true,
            "guidelines": {"source": "default", "stacks": [], "defaults": [], "notice": null},
            "findings": [{"id": "f-1", "file": "a.rs", "line": 1, "severity": "major", "title": "T", "comment": "C", "suggestion": null, "source": "review-changes"}]});
        let review: Review = serde_json::from_value(old).unwrap();
        let r = record(row("done"), Some(&review), None, None);
        assert!(r.findings.len() == 1 && !r.findings[0].withdrawn);
        let written = serde_json::to_value(&r.findings[0]).unwrap();
        assert!(written.get("withdrawn").is_none(), "{written}");
    }

    fn review() -> Review {
        serde_json::from_value(json!({
            "status": "incomplete", "scope": "x", "files_reviewed": ["a.rs"], "dropped": 2, "checked": true,
            "skipped": [{"file": "b.rs", "reason": "r", "by_design": false}, {"file": "c.lock", "reason": "r", "by_design": true}],
            "guidelines": {"source": "default", "stacks": ["Rust"], "defaults": ["general", "owasp", "rust"], "notice": "n"},
            "findings": [
                {"id": "f-1", "file": "a.rs", "line": 1, "severity": "major", "title": "SECRET-TITLE", "comment": "C", "suggestion": null, "source": "review-changes",
                 "check": {"verdict": "confirmed", "confidence": null, "reason": "R", "probability": 0.97, "by": "decision"}, "owasp": "A05:2025"},
                {"id": "f-2", "file": "a.rs", "line": 2, "severity": "minor", "title": "T", "comment": "C", "suggestion": null, "source": "review-changes",
                 "check": {"verdict": "rejected", "confidence": null, "reason": "R", "probability": 0.01, "by": "decision"}},
                {"id": "f-3", "file": "a.rs", "line": 3, "severity": "critical", "title": "T", "comment": "C", "suggestion": null, "source": "scan-secrets", "check": null}
            ]
        }))
        .unwrap()
    }

    #[test]
    fn a_done_review_is_recorded_with_its_counts_and_no_words() {
        let mut usage = Usage::new("chat-m");
        usage.run_secs = 38.5;
        usage.stages.insert("reviewing".into(), 30.0);
        let c = usage.tool("review-changes");
        c.add_reply(Some(TokenUsage { prompt_tokens: 1, completion_tokens: 1 }));
        c.failed_calls = 1;
        c.retries = 2;
        c.out_of_tokens = 1;
        c.unusable_replies = 1;
        usage.classifier_model = "dec-m".into();
        let d = usage.classifier_tool("check-finding");
        d.add_reply(Some(5), None);
        d.retries = 1;
        usage.decision_lines = Some(LinesUsed { confirm_at: 0.95, reject_at: 0.3, source: LinesSource::Profile });
        let mut prompts = crate::platform::prompts::Prompts::built_in(&[]).used;
        prompts.fingerprint = "abc123".into();
        let r = record(row("done"), Some(&review()), Some(&usage), Some(&prompts));
        assert_eq!(r.outcome.as_deref(), Some("incomplete"));
        assert_eq!((r.wait_secs, r.duration_secs), (Some(5.0), Some(38.5)));
        assert_eq!(r.requests, Requests { chat_calls: 1, no_answer: 1, out_of_tokens: 1, unusable: 1, retries: 2, decision_calls: 1, decision_no_answer: 0, decision_retries: 1 });
        assert_eq!((r.dropped, r.not_reviewed), (2, 1));
        assert_eq!((r.second_look.confirmed, r.second_look.rejected, r.second_look.unchecked, r.second_look.by.as_deref()), (1, 1, 1, Some("decision")));
        assert_eq!(r.second_look.lines.as_ref().map(|l| l.confirm_at), Some(0.95));
        assert_eq!((r.severities["major"], r.severities["critical"], r.severities["info"]), (1, 1, 0));
        assert_eq!((r.guidelines.as_deref(), r.stacks.clone(), r.instructions.as_deref()), (Some("default"), vec!["Rust".to_string()], Some("abc123")));
        assert_eq!((r.chat_model.as_deref(), r.decision_model.as_deref(), r.provider.as_deref()), (Some("chat-m"), Some("dec-m"), Some("api")));
        assert_eq!(r.findings[2].tool, "scan-secrets");
        assert_eq!((r.findings[0].verdict.as_deref(), r.findings[0].probability), (Some("confirmed"), Some(0.97)));
        let text = serde_json::to_string(&r).unwrap();
        assert!(!text.contains("SECRET-TITLE"), "no model text in a record: {text}");
    }

    #[test]
    fn a_follow_up_and_a_post_are_recorded_by_ids_and_places_never_answered() {
        let mut r = review();
        r.follow_up = Some(serde_json::from_value(json!({
            "since": "a", "head": "b", "earlier": 3,
            "already_reported": [{"finding_id": "f-1", "review_id": "r0", "earlier_id": "f-7"}],
            "lines_changed": [{"review_id": "r0", "finding": {"id": "f-8", "file": "x.rs", "line": 4, "severity": "minor", "title": "SECRET-TITLE", "comment": "c", "suggestion": null, "source": "review-changes"}}],
            "carried": []
        })).unwrap());
        let mut rw = row("done");
        rw.follows = Some(Uuid::from_u128(5));
        rw.posted_at = Some(rw.created_at);
        rw.posted_url = Some("https://github.com/o/n/pull/3#pullrequestreview-77".into());
        let rec = record(rw, Some(&r), None, None);
        let u = rec.follow_up.clone().unwrap();
        assert_eq!((u.follows, u.whole), (Some(Uuid::from_u128(5)), false));
        assert_eq!(u.already_reported[0].first, EarlierRef { review_id: "r0".into(), finding_id: "f-7".into() });
        assert_eq!(u.lines_changed, [EarlierRef { review_id: "r0".into(), finding_id: "f-8".into() }]);
        // f-1 was reported before and f-2 rejected: the draft puts only f-3 on a line.
        let p = rec.posted.clone().unwrap();
        assert_eq!((p.host_review_id, p.comments), (Some(77), vec![("f-3".to_string(), "a.rs".to_string(), 3)]));
        let text = serde_json::to_string(&rec).unwrap();
        assert!(!text.contains("SECRET-TITLE") && !text.contains("a.rs") && !text.contains("x.rs"), "{text}");
        assert_eq!((host_review_id("https://x/pull/1#pullrequestreview-0"), host_review_id("https://x/pull/1"), host_review_id("u#pullrequestreview-x")), (None, None, None));
    }

    #[test]
    fn a_finding_held_back_and_one_posted_by_hand_are_told_apart() {
        let mut r = review();
        r.findings[1].check = None;
        let mut fourth = r.findings[1].clone();
        (fourth.id, fourth.line) = ("f-4".into(), 4);
        r.findings.push(fourth);
        // f-2 and f-4 held back; a person ticked f-4 when posting.
        let held = |id: &str, by_hand: bool| json!({"finding_id": id, "reason": {"kind": "below_severity", "minimum": "major"}, "posted_by_hand": by_hand});
        r.held_back = serde_json::from_value(json!([held("f-2", false), held("f-4", true)])).unwrap();
        r.learnings = serde_json::from_value(json!({"known": 1, "matches": [{"finding_id": "f-2", "learning": "l-9"}]})).unwrap();
        let mut rw = row("done");
        rw.posted_at = Some(rw.created_at);
        let rec = record(rw, Some(&r), None, None);
        let marks: Vec<(&str, bool, bool)> = rec.findings.iter().map(|f| (f.id.as_str(), f.held_back, f.posted_by_hand)).collect();
        assert_eq!(marks, [("f-1", false, false), ("f-2", true, false), ("f-3", false, false), ("f-4", false, true)]);
        // Posted: the draft's two and the one ticked, once; never the other.
        let lines: Vec<(String, u32)> = rec.posted.clone().unwrap().comments.into_iter().map(|(id, _, line)| (id, line)).collect();
        assert_eq!(lines, [("f-3".to_string(), 3), ("f-1".into(), 1), ("f-4".into(), 4)]);
        // In JSON a mark is there only when true.
        let v = serde_json::to_value(&rec.findings).unwrap();
        assert_eq!((&v[1]["held_back"], &v[3]["posted_by_hand"]), (&json!(true), &json!(true)));
        assert_eq!((&v[1]["learning"], v[3].get("learning")), (&json!("l-9"), None));
        assert!(v[0].get("held_back").is_none() && v[1].get("posted_by_hand").is_none() && v[3].get("held_back").is_none());
        // Not posted yet: nothing was, and both rules held.
        r.held_back[1].posted_by_hand = false;
        let rec = record(row("done"), Some(&r), None, None);
        assert_eq!((rec.posted, rec.findings[1].held_back, rec.findings[3].held_back), (None, true, true));
    }

    #[test]
    fn a_review_checked_partly_by_each_model_says_mixed() {
        let mut r = review();
        r.findings[1].check.as_mut().unwrap().by = CheckedBy::Chat;
        assert_eq!(record(row("done"), Some(&r), None, None).second_look.by.as_deref(), Some("mixed"));
        assert_eq!(record(row("done"), Some(&review()), None, None).second_look.by.as_deref(), Some("decision"));
    }

    #[test]
    fn a_second_look_on_its_own_api_is_charged_on_a_login_and_on_the_api() {
        use crate::platform::usage::{Prices, TokenUsage};
        let api = || Prices { input_per_m: 1.0, output_per_m: 0.0, from: "provider".into() };
        let mut login = Usage { provider: "claude-cli".into(), ..Usage::new("opus") };
        login.tool("review-changes").add_reply(Some(TokenUsage { prompt_tokens: 5_000, completion_tokens: 10 }));
        login.tool("check-finding").add_reply(Some(TokenUsage { prompt_tokens: 1_000_000, completion_tokens: 0 }));
        login.price_tool("check-finding", api());
        login.on_login();
        let c = charges(Some(&login), true);
        assert_eq!((c.billing.as_str(), c.chat_usd, c.billed_usd()), ("login", Some(1.0), Some(1.0)));
        // On the API both are in the chat charge, each at its own prices.
        let mut both = Usage::new("m");
        both.tool("review-changes").add_reply(Some(TokenUsage { prompt_tokens: 1_000_000, completion_tokens: 0 }));
        both.tool("check-finding").add_reply(Some(TokenUsage { prompt_tokens: 1_000_000, completion_tokens: 0 }));
        both.price_tool("check-finding", api());
        both.price(Prices { input_per_m: 0.3, output_per_m: 0.0, from: "settings".into() });
        assert!((charges(Some(&both), true).chat_usd.unwrap() - 1.3).abs() < 1e-12);
    }

    #[test]
    fn the_summarys_share_and_its_call_given_up_are_said_on_the_api_and_on_a_login() {
        use crate::platform::usage::{Prices, TokenUsage};
        use super::super::summary::TOOL;
        let price = |per_m| Prices { input_per_m: per_m, output_per_m: 0.0, from: "provider".into() };
        let used = |provider: &str, summary: bool| {
            let mut u = Usage { provider: provider.into(), ..Usage::new("m") };
            u.tool("review-changes").add_reply(Some(TokenUsage { prompt_tokens: 1_000_000, completion_tokens: 0 }));
            if summary {
                u.tool(TOOL).add_reply(Some(TokenUsage { prompt_tokens: 100_000, completion_tokens: 0 }));
            } else {
                u.tool(TOOL).given_up += 1;
            }
            u
        };
        let near = |c: &Charges, chat: f64, summary: Option<f64>, given_up: u64| {
            assert!((c.chat_usd.unwrap() - chat).abs() < 1e-12, "{c:?}");
            assert!(c.summary_usd.zip(summary).is_none_or(|(a, b)| (a - b).abs() < 1e-12), "{c:?}");
            assert_eq!((c.summary_usd.is_some(), c.given_up), (summary.is_some(), given_up), "{c:?}");
        };
        // On the API it is part of the chat charge; given up, the rest is
        // charged and its own share is not known.
        for (answered, chat, summary, given_up) in [(true, 0.33, Some(0.03), 0), (false, 0.3, None, 1)] {
            let mut u = used("api", answered);
            u.price(price(0.3));
            near(&charges(Some(&u), true), chat, summary, given_up);
        }
        // On the login too, nothing of it is charged.
        for answered in [true, false] {
            let mut u = used("claude-cli", answered);
            u.on_login();
            near(&charges(Some(&u), true), 0.0, Some(0.0), 0);
        }
        // On an API of its own, it is the login review's only chat charge.
        for (answered, chat, summary, given_up) in [(true, 0.2, Some(0.2), 0), (false, 0.0, None, 1)] {
            let mut u = used("claude-cli", answered);
            u.price_tool(TOOL, price(2.0));
            u.on_login();
            near(&charges(Some(&u), true), chat, summary, given_up);
        }
        // A review with no summary has none given up.
        let mut u = Usage::new("m");
        u.tool("review-changes").add_reply(Some(TokenUsage { prompt_tokens: 1_000_000, completion_tokens: 0 }));
        u.price(price(0.3));
        near(&charges(Some(&u), true), 0.3, Some(0.0), 0);
    }

    #[test]
    fn charges_are_split_by_model_and_unknown_is_never_zero() {
        use crate::platform::usage::Prices;
        let mut api = Usage::new("m");
        api.tool("review-changes").add_reply(Some(TokenUsage { prompt_tokens: 1_000_000, completion_tokens: 0 }));
        api.classifier_tool("check-finding").add_reply(Some(1_000_000), None);
        api.price(Prices { input_per_m: 0.3, output_per_m: 1.2, from: "settings".into() });
        api.price_classifier(0.05);
        let c = charges(Some(&api), true);
        assert_eq!(c.billing, "api");
        assert!((c.chat_usd.unwrap() - 0.3).abs() < 1e-12 && (c.decision_usd.unwrap() - 0.05).abs() < 1e-12);
        assert!((c.billed_usd().unwrap() - 0.35).abs() < 1e-12);
        // The decision model called with no price: the bill is not known.
        let mut unpriced = api.clone();
        unpriced.classifier_price_per_m = None;
        unpriced.classifier_cost_usd = None;
        unpriced.cost_usd = Some(0.3);
        let c = charges(Some(&unpriced), true);
        assert_eq!((c.decision_usd, c.billed_usd()), (None, None));
        // The API with no chat price: chat unknown; with no call at all: 0.
        let mut no_price = Usage::new("m");
        no_price.tool("review-changes").add_reply(None);
        assert_eq!(charges(Some(&no_price), true).chat_usd, None);
        assert_eq!(charges(Some(&Usage::new("m")), true).billed_usd(), Some(0.0));
        // A login: chat not charged, the decision model billed, the tool's figure apart.
        let mut login = Usage::new("");
        login.provider = "claude-cli".into();
        login.tool("review-changes").add_reported_cost(Some(0.42));
        login.tool("review-changes").add_reply(None);
        login.on_login();
        let c = charges(Some(&login), true);
        assert_eq!((c.billing.as_str(), c.chat_usd, c.decision_usd, c.reported_usd), ("login", Some(0.0), Some(0.0), Some(0.42)));
        assert_eq!(c.billed_usd(), Some(0.0));
        // Unknown provider, or nothing stored though it ran: unknown; never started: nothing.
        let mut other = Usage::new("m");
        other.provider = "gemini-cli".into();
        other.cost_usd = Some(1.0);
        assert_eq!(charges(Some(&other), true).billed_usd(), None);
        assert_eq!(charges(None, true).billing, "unknown");
        assert_eq!(charges(None, true).billed_usd(), None);
        assert_eq!((charges(None, false).billing.as_str(), charges(None, false).billed_usd()), ("none", Some(0.0)));
    }

    #[test]
    fn a_failed_review_with_nothing_stored_still_has_a_record() {
        let r = record(row("failed"), None, None, None);
        assert_eq!((r.outcome, r.provider, r.duration_secs), (None, None, Some(40.0)));
        assert!(r.findings.is_empty() && r.severities.values().all(|n| *n == 0));
    }
}
