//! What the server has counted since it started: reviews ended, what their
//! model calls used, findings, webhook deliveries, looks for pull requests
//! (decision 0044). In memory only: every figure starts at 0 with the
//! server and only grows while it runs, which is what a Prometheus counter
//! is. One copy is shared, like the event bus: the code reviewer counts,
//! the insights module answers `GET /api/metrics` and
//! `/api/metrics/prometheus` from a `snapshot`.
//!
//! Every label is a word fixed here or in the code that counts, so their
//! number is bounded. The one name that is not, the repository, is counted
//! only when the operator asks for it (`REVIEWER_METRICS_REPOSITORIES`) and
//! only for so many; the rest are `other`.

use crate::platform::usage::Usage;
use crate::shared::types::{Review, Severity, Verdict};
use chrono::{DateTime, Utc};
use serde::Serialize;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};

/// The upper ends of the duration's buckets, in seconds.
pub const BUCKETS: [f64; 9] = [10.0, 30.0, 60.0, 120.0, 300.0, 600.0, 1200.0, 1800.0, 3600.0];
/// How a review may end.
pub const OUTCOMES: [&str; 4] = ["complete", "incomplete", "nothing_to_review", "failed"];
/// What a finding's second look may say; `unchecked`: it had none.
const VERDICTS: [&str; 5] = ["confirmed", "unsure", "rejected", "not_checked", "unchecked"];
/// What may come of a webhook delivery, and of a look for pull requests.
const WEBHOOKS: [&str; 17] = ["queued", "in_flight", "reply", "replies_off", "nothing_new", "skipped", "not_open", "auto_off", "not_connected", "paused", "failed", "ping", "ignored", "repeated", "unreadable", "not_written", "refused"];
/// How a reply to a review comment may end.
const REPLIES: [&str; 6] = ["answered", "withdrawn", "nothing", "skipped", "failed", "dropped"];
const POLLS: [&str; 4] = ["queued", "nothing_new", "failed", "paused"];
/// The notification channels, and how a message to one may end.
pub const CHANNELS: [&str; 4] = ["slack", "line", "email", "webhook"];
const NOTIFICATIONS: [&str; 5] = ["sent", "refused", "gave_up", "unsure", "expired"];
/// The most repositories the setting may ask for.
pub const MAX_REPOSITORIES: usize = 200;
const PROVIDERS: [&str; 4] = ["api", "claude-cli", "opencode-cli", "decision"];

/// A model job on a kind of provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Calls {
    pub job: &'static str,
    pub provider: &'static str,
}

/// What one job used on one kind of provider.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Used {
    /// Requests by what came of them; asked again ones are each counted.
    pub answered: u64,
    pub no_answer: u64,
    pub out_of_tokens: u64,
    pub unusable: u64,
    pub given_up: u64,
    pub retries: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    /// What was billed per call, as far as it is known.
    pub cost_usd: f64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Counted {
    /// Reviews ended, by outcome.
    pub reviews: BTreeMap<&'static str, u64>,
    /// Of the incomplete ones, those that are only because their ceiling
    /// left files out (`Review::only_cut`): nothing went wrong.
    pub cut_by_ceiling: u64,
    /// By repository and outcome; empty unless asked for.
    pub by_repository: BTreeMap<(String, &'static str), u64>,
    /// Reviews by the first bucket their duration fits (the last: longer).
    pub durations: [u64; BUCKETS.len() + 1],
    pub duration_secs: f64,
    pub used: BTreeMap<Calls, Used>,
    /// Reviews, and tries at a reply, that made calls whose cost is not known.
    pub cost_unknown: u64,
    /// By severity and the second look's verdict.
    pub findings: BTreeMap<(&'static str, &'static str), u64>,
    pub webhooks: BTreeMap<&'static str, u64>,
    pub polls: BTreeMap<&'static str, u64>,
    /// Replies to review comments dealt with, by what came of them.
    pub replies: BTreeMap<&'static str, u64>,
    /// Notifications that ended, by channel and by what came of them.
    pub notifications: BTreeMap<(&'static str, &'static str), u64>,
    /// The model each job was last set to: configuration, never an answer.
    pub models: BTreeMap<Calls, String>,
}

#[derive(Debug)]
struct Inner {
    started: DateTime<Utc>,
    /// Repositories counted by name; 0: none.
    repositories: usize,
    counted: Mutex<Counted>,
}

#[derive(Debug, Clone)]
pub struct Counters(Arc<Inner>);

impl Default for Counters {
    fn default() -> Counters {
        Counters::new(0)
    }
}

/// The job a tool's calls belong to.
fn job_of(tool: &str) -> &'static str {
    match tool {
        "review-changes" => "review",
        "check-finding" => "check",
        "summarize-changes" => "summary",
        "answer-reply" => "reply",
        "match-learnings" => "learnings",
        _ => "other",
    }
}

fn provider_of(name: &str) -> &'static str {
    PROVIDERS.iter().find(|p| **p == name).copied().unwrap_or("unknown")
}

impl Counters {
    /// `repositories`: how many are counted by name (at most `MAX_REPOSITORIES`).
    pub fn new(repositories: usize) -> Counters {
        // Every fixed name is there at 0: Prometheus sees a first one only
        // as an increase of a figure it knew.
        let zeros = |names: &[&'static str]| names.iter().map(|n| (*n, 0)).collect::<BTreeMap<_, _>>();
        let counted = Counted {
            reviews: zeros(&OUTCOMES),
            webhooks: zeros(&WEBHOOKS),
            polls: zeros(&POLLS),
            replies: zeros(&REPLIES),
            notifications: CHANNELS.iter().flat_map(|c| NOTIFICATIONS.iter().map(|r| ((*c, *r), 0))).collect(),
            findings: Severity::ALL.iter().flat_map(|s| VERDICTS.iter().map(|v| ((s.name(), *v), 0))).collect(),
            ..Counted::default()
        };
        Counters(Arc::new(Inner { started: Utc::now(), repositories: repositories.min(MAX_REPOSITORIES), counted: Mutex::new(counted) }))
    }

    pub fn started(&self) -> DateTime<Utc> {
        self.0.started
    }

    fn lock(&self) -> MutexGuard<'_, Counted> {
        self.0.counted.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn snapshot(&self) -> Counted {
        self.lock().clone()
    }

    /// A review ended: once for each, also when that could not be saved.
    pub fn review(&self, outcome: &'static str, secs: f64, repository: Option<&str>, review: Option<&Review>) {
        let mut c = self.lock();
        *c.reviews.entry(outcome).or_default() += 1;
        c.cut_by_ceiling += u64::from(review.is_some_and(Review::only_cut));
        let secs = if secs.is_finite() { secs.max(0.0) } else { 0.0 };
        c.durations[BUCKETS.iter().position(|b| secs <= *b).unwrap_or(BUCKETS.len())] += 1;
        c.duration_secs += secs;
        if self.0.repositories > 0 {
            let name = self.repository(&c, repository);
            *c.by_repository.entry((name, outcome)).or_default() += 1;
        }
        for f in review.map(|r| r.findings.as_slice()).unwrap_or_default() {
            let verdict = f.check.as_ref().map_or("unchecked", |k| Verdict::name(k.verdict));
            *c.findings.entry((Severity::name(f.severity), verdict)).or_default() += 1;
        }
    }

    /// The name counted under: the first so many seen keep theirs.
    fn repository(&self, c: &Counted, name: Option<&str>) -> String {
        let Some(name) = name.map(str::to_lowercase) else { return "none".into() };
        // A connected repository is `owner/name`, so `none` and `other` are
        // no one's, and any other name gets no place of its own.
        let mut seen: Vec<&str> = c.by_repository.keys().map(|(n, _)| n.as_str()).filter(|n| n.contains('/')).collect();
        seen.dedup();
        if seen.contains(&name.as_str()) || (name.contains('/') && seen.len() < self.0.repositories) {
            name
        } else {
            "other".into()
        }
    }

    /// What a run's model calls used, however it ended (one put back in the
    /// queue too), or a try at a reply's.
    pub fn used(&self, u: &Usage) {
        let mut c = self.lock();
        let mut unknown = false;
        for (tool, chat) in &u.by_tool {
            let job = job_of(tool);
            // A check on the review's own chat model has no provider of its own.
            let named = u.jobs.get(job).map(|j| j.provider.as_str()).filter(|p| *p != "decision").unwrap_or(&u.provider);
            let to = c.used.entry(Calls { job, provider: provider_of(named) }).or_default();
            to.answered += chat.calls.saturating_sub(chat.out_of_tokens + chat.unusable_replies);
            to.no_answer += chat.failed_calls;
            to.out_of_tokens += chat.out_of_tokens;
            to.unusable += chat.unusable_replies;
            to.given_up += chat.given_up;
            to.retries += chat.retries;
            to.input_tokens += chat.prompt_tokens;
            to.output_tokens += chat.completion_tokens;
            match u.billed_for(tool) {
                Some(cost) => to.cost_usd += cost.max(0.0),
                None => unknown = true,
            }
        }
        for (tool, d) in &u.classifier_by_tool {
            let to = c.used.entry(Calls { job: job_of(tool), provider: "decision" }).or_default();
            to.answered += d.calls;
            to.no_answer += d.failed_calls;
            to.retries += d.retries;
            to.input_tokens += d.prompt_tokens;
            to.output_tokens += d.completion_tokens;
            match u.classifier_price_per_m {
                Some(per_m) => to.cost_usd += (d.prompt_tokens as f64 * per_m / 1_000_000.0).max(0.0),
                None => unknown |= d.calls > 0,
            }
        }
        c.cost_unknown += u64::from(unknown);
        for job in ["review", "check", "summary", "reply"] {
            if let Some(j) = u.jobs.get(job) {
                c.models.retain(|k, _| k.job != job);
                c.models.insert(Calls { job, provider: provider_of(&j.provider) }, j.model.clone());
            }
        }
    }

    pub fn webhook(&self, result: &'static str) {
        *self.lock().webhooks.entry(result).or_default() += 1;
    }

    /// A reply came to its end: once for each.
    pub fn reply(&self, outcome: &'static str) {
        *self.lock().replies.entry(outcome).or_default() += 1;
    }

    /// A message to a channel came to its end: once for each.
    pub fn notification(&self, channel: &'static str, result: &'static str) {
        *self.lock().notifications.entry((channel, result)).or_default() += 1;
    }

    pub fn poll(&self, result: &'static str) {
        *self.lock().polls.entry(result).or_default() += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::usage::{JobUsed, Prices, TokenUsage};

    #[test]
    fn a_runs_calls_are_counted_by_job_and_provider_and_an_unknown_cost_is_said() {
        let c = Counters::default();
        let mut u = Usage { provider: "claude-cli".into(), ..Usage::default() };
        u.tool("review-changes").add_reply(Some(TokenUsage { prompt_tokens: 100, completion_tokens: 10 }));
        u.tool("review-changes").calls += 1;
        u.tool("review-changes").unusable_replies = 1;
        u.tool("review-changes").failed_calls = 2;
        u.on_login();
        u.classifier_tool("check-finding").add_reply(Some(2_000_000), Some(5));
        u.price_classifier(0.1);
        u.tool("summarize-changes").add_reply(Some(TokenUsage { prompt_tokens: 1_000_000, completion_tokens: 0 }));
        u.price_tool("summarize-changes", Prices { input_per_m: 0.3, output_per_m: 1.0, from: "settings".into() });
        u.jobs.insert("review".into(), JobUsed { provider: "claude-cli".into(), model: "opus".into(), ..JobUsed::default() });
        u.jobs.insert("summary".into(), JobUsed { provider: "api".into(), model: "m".into(), ..JobUsed::default() });
        c.used(&u);
        let s = c.snapshot();
        let of = |job, provider| s.used[&Calls { job, provider }].clone();
        let review = of("review", "claude-cli");
        assert_eq!((review.answered, review.unusable, review.no_answer, review.input_tokens, review.cost_usd), (1, 1, 2, 100, 0.0));
        assert_eq!((of("check", "decision").output_tokens, of("check", "decision").cost_usd, of("summary", "api").cost_usd), (5, 0.2, 0.3));
        assert_eq!((s.cost_unknown, s.models[&Calls { job: "review", provider: "claude-cli" }].as_str()), (0, "opus"));
        // No price known, and a provider and a tool this build does not know: bounded words.
        let mut odd = Usage { provider: "some\nthing".into(), ..Usage::default() };
        odd.tool("a tool of tomorrow").add_reply(None);
        c.used(&odd);
        let s = c.snapshot();
        assert!(s.used.contains_key(&Calls { job: "other", provider: "unknown" }) && s.cost_unknown == 1);
    }

    #[test]
    fn a_review_only_its_ceiling_cut_is_told_from_one_where_something_went_wrong() {
        let review = |left: bool, failed: bool| -> Review {
            let skipped = if failed { serde_json::json!([{"file": "c.rs", "reason": "no answer", "by_design": false}]) } else { serde_json::json!([{"file": "x.lock", "reason": "a lock file", "by_design": true}]) };
            let left_out = if left { serde_json::json!([{"file": "b.md", "why": "documentation"}]) } else { serde_json::json!([]) };
            serde_json::from_value(serde_json::json!({"status": if left || failed { "incomplete" } else { "complete" }, "scope": "s", "files_reviewed": ["a.rs"], "skipped": skipped, "dropped": 0, "checked": true, "findings": [],
                "guidelines": {"source": "default", "stacks": [], "defaults": [], "notice": null},
                "cut": {"limit": {"usd": 0.5}, "used": 0.4, "files": 2, "reviewed": 1, "taken": [], "left_out": left_out, "unchecked": 1}})).unwrap()
        };
        let c = Counters::default();
        // Cut; cut and a request failed; only failed; only second looks did not fit.
        for (left, failed, outcome, cut) in [(true, false, "incomplete", 1), (true, true, "incomplete", 1), (false, true, "incomplete", 1), (false, false, "complete", 1), (true, false, "incomplete", 2)] {
            c.review(outcome, 1.0, None, Some(&review(left, failed)));
            assert_eq!(c.snapshot().cut_by_ceiling, cut, "{left} {failed}");
        }
        assert_eq!(c.snapshot().reviews["incomplete"], 4);
    }

    #[test]
    fn the_cap_on_repositories_holds_for_every_name() {
        let two = Counters::new(2);
        for i in 0..300 {
            for name in [format!("plain{i}"), "none".into(), "other".into(), String::new(), format!("a/{i}"), format!("a\n{i}")] {
                two.review("failed", 1.0, Some(&name), None);
            }
        }
        let s = two.snapshot();
        let names: Vec<&str> = s.by_repository.keys().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["a/0", "a/1", "other"]);
        assert_eq!(s.by_repository.values().sum::<u64>(), 1800);
    }

    #[test]
    fn repositories_are_counted_only_when_asked_and_only_so_many() {
        let off = Counters::default();
        off.review("failed", 3.0, Some("a/b"), None);
        assert!(off.snapshot().by_repository.is_empty());
        let two = Counters::new(2);
        for name in [Some("A/One"), Some("a/two"), Some("a/three"), Some("a/one"), None, Some("a/four")] {
            two.review("complete", 45.0, name, None);
        }
        let s = two.snapshot();
        let of: Vec<(&str, u64)> = s.by_repository.iter().map(|((n, _), k)| (n.as_str(), *k)).collect();
        assert_eq!(of, [("a/one", 2), ("a/two", 1), ("none", 1), ("other", 2)]);
        assert_eq!((s.durations[2], s.duration_secs), (6, 270.0));
        // Longer than every bucket, and a figure that is none.
        two.review("failed", 99_999.0, None, None);
        two.review("failed", f64::NAN, None, None);
        let s = two.snapshot();
        assert_eq!((s.durations[BUCKETS.len()], s.durations[0], s.duration_secs), (1, 1, 270.0 + 99_999.0));
    }
}
