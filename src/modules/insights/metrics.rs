//! The server's health in numbers: `GET /api/metrics` (JSON) and
//! `GET /api/metrics/prometheus` (Prometheus's text format), both from one
//! `Figures` (decision 0044).
//!
//! What was counted since the server started comes from `server::counters`
//! and only grows; what is read from the database or from the last answers
//! of others is a gauge. Database reads are shared: however many ask at
//! once, one reads and the rest wait for it, and a reading is used again
//! for `QUEUE_FOR` or `DAY_FOR`, a failed one too, so scrapes cannot pile
//! up. GitHub and the models are never asked.

use super::model::{self, Window};
use super::{InsightsState, QueueNow, Subscription};
use crate::platform::log::{self, Why};
use crate::server::counters::{Counted, Counters, Used, BUCKETS};
use crate::shared::github::{last_rate_limit, RateLimit};
use chrono::{DateTime, Duration, Utc};
use serde_json::{json, Value};
use std::fmt::Write as _;
use std::future::Future;
use std::time::{Duration as Wait, Instant};
use tokio::sync::Mutex;

/// How long a reading of the queue, and one of the last day, is used.
const QUEUE_FOR: Wait = Wait::from_secs(5);
const DAY_FOR: Wait = Wait::from_secs(60);
/// The longest a reading may take.
/// Less than a scrape waits (10 s by default): with the database away it
/// still gets the rest.
const READ_WITHIN: Wait = Wait::from_secs(5);
/// The longest a model's name is as a label.
const MODEL_CHARS: usize = 100;

/// One reading, shared: the lock is held while it is read.
struct Shared<T>(Mutex<Option<(Instant, Option<T>)>>);

impl<T> Default for Shared<T> {
    fn default() -> Self {
        Shared(Mutex::new(None))
    }
}

impl<T: Clone> Shared<T> {
    /// The last reading while it is fresh, else a new one; `None`: it could
    /// not be read (said in the log once for each try, not for each caller).
    async fn get(&self, for_how_long: Wait, what: &'static str, read: impl Future<Output = anyhow::Result<T>>) -> Option<T> {
        let mut last = self.0.lock().await;
        if let Some((at, value)) = last.as_ref() {
            // A failure is tried again sooner.
            if at.elapsed() < if value.is_some() { for_how_long } else { QUEUE_FOR } {
                return value.clone();
            }
        }
        let failed = |why: Why| log::error("metrics.read_failed", "the metrics could not be read").word("what", what).reason(why).write();
        let value = match tokio::time::timeout(READ_WITHIN, read).await {
            Ok(Ok(v)) => Some(v),
            Ok(Err(e)) => {
                failed(log::Reason::why(&e));
                None
            }
            Err(_) => {
                failed(log::Reason::why(&"no answer in time"));
                None
            }
        };
        *last = Some((Instant::now(), value.clone()));
        value
    }
}

#[derive(Clone)]
struct Now {
    queue: QueueNow,
    subscription: Option<Subscription>,
}

#[derive(Clone)]
struct Recent {
    hour: Window,
    day: Window,
    truncated: bool,
}

/// The shared readings.
#[derive(Default)]
pub struct Readings {
    now: Shared<Now>,
    recent: Shared<Recent>,
}

/// What the database gave; `None`: that read failed.
struct Read {
    now: Option<Now>,
    recent: Option<Recent>,
}

/// Everything both answers are made from.
pub struct Figures {
    at: DateTime<Utc>,
    started: DateTime<Utc>,
    /// `None`: no module that runs reviews is on.
    reviews: Option<Read>,
    counted: Option<Counted>,
    rate_limit: Option<RateLimit>,
}

/// The figures now. What the database does not give is left out and said to
/// be; what is counted in memory is always there.
pub async fn figures(state: &InsightsState) -> Figures {
    let reviews = match &state.reviews {
        None => None,
        Some(r) => {
            let now = state.readings.now.get(QUEUE_FOR, "the queue", async {
                let subscription = match &state.handed.subscription {
                    Some(ask) => Some(ask().await?),
                    None => None,
                };
                Ok(Now { queue: (r.queue_now)().await?, subscription })
            });
            let recent = state.readings.recent.get(DAY_FOR, "the last day's reviews", async {
                let now = Utc::now();
                let (records, truncated) = (r.finished_since)(now - Duration::days(1)).await?;
                Ok(Recent { hour: model::window(&records, now - Duration::hours(1)), day: model::window(&records, now - Duration::days(1)), truncated })
            });
            let (now, recent) = tokio::join!(now, recent);
            Some(Read { now, recent })
        }
    };
    let counters = state.handed.counters.as_ref();
    Figures { at: Utc::now(), started: counters.map_or(state.started, Counters::started), reviews, counted: counters.map(Counters::snapshot), rate_limit: last_rate_limit() }
}

fn used_json(u: &Used, job: &str, provider: &str) -> Value {
    let mut v = json!(u);
    v["job"] = json!(job);
    v["provider"] = json!(provider);
    v
}

impl Read {
    /// Each read by a fixed name, and whether it gave its figures.
    fn each(&self) -> [(&'static str, bool); 2] {
        [("queue", self.now.is_some()), ("last_day", self.recent.is_some())]
    }
}

impl Figures {
    pub fn json(&self) -> Value {
        let (now, recent) = (self.reviews.as_ref().and_then(|r| r.now.as_ref()), self.reviews.as_ref().and_then(|r| r.recent.as_ref()));
        json!({
            "at": self.at,
            "reviews_available": self.reviews.is_some(),
            "database_reads_failed": self.reviews.iter().flat_map(Read::each).filter(|(_, ok)| !ok).map(|(name, _)| name).collect::<Vec<_>>(),
            "queue": now.map(|n| &n.queue),
            "last_hour": recent.map(|r| &r.hour),
            "last_day": recent.map(|r| &r.day),
            "truncated": recent.is_some_and(|r| r.truncated),
            "github": {"rate_limit": self.rate_limit},
            "subscription": now.and_then(|n| n.subscription.as_ref()).map(|s| json!({
                "windows": s.windows.iter().map(|(w, used)| json!({"window": w, "used": used})).collect::<Vec<_>>(),
                "automatic_reviews_held": {"subscription": s.held, "budget": s.paused},
            })),
            "started_at": self.started,
            "since_start": self.counted.as_ref().map(|c| json!({
                "reviews": c.reviews,
                "review_secs": c.duration_secs,
                "cut_by_ceiling": c.cut_by_ceiling,
                "cost_unknown": c.cost_unknown,
                "models": c.used.iter().map(|(k, u)| used_json(u, k.job, k.provider)).collect::<Vec<_>>(),
                "findings": c.findings.iter().map(|((severity, verdict), n)| json!({"severity": severity, "verdict": verdict, "count": n})).collect::<Vec<_>>(),
                "webhook_deliveries": c.webhooks,
                "polls": c.polls,
                "replies": c.replies,
                "notifications": c.notifications.iter().map(|((channel, result), n)| json!({"channel": channel, "result": result, "count": n})).collect::<Vec<_>>(),
            })),
        })
    }

    /// Prometheus's text exposition format, version 0.0.4.
    pub fn prometheus(&self) -> String {
        let mut t = Text::default();
        t.gauge("reviewer_build_info", "The running build; always 1.");
        t.line("", &[("version", env!("CARGO_PKG_VERSION"))], 1.0);
        t.gauge("reviewer_start_time_seconds", "When the server started, in Unix time: the counters below begin at 0 then.");
        t.line("", &[], seconds(self.started));
        if let Some(read) = &self.reviews {
            t.gauge("reviewer_metrics_read_failed", "1 when the last read of the database for these metrics failed, by what was read: queue (the queue, and why automatic reviews are held) or last_day (reviewer_reviews_last_day). The gauges read there are then missing; the counters are not from the database.");
            for (name, ok) in read.each() {
                t.line("", &[("read", name)], u8::from(!ok).into());
            }
        }
        if let Some(now) = self.reviews.as_ref().and_then(|r| r.now.as_ref()) {
            now_lines(&mut t, now);
        }
        if let Some(recent) = self.reviews.as_ref().and_then(|r| r.recent.as_ref()) {
            t.gauge("reviewer_reviews_last_day", "Reviews that ended in the last 24 hours, by outcome, read from the database (every minute at most). It falls as they age.");
            let d = &recent.day;
            for (outcome, n) in [("complete", d.done.saturating_sub(d.incomplete)), ("incomplete", d.incomplete), ("failed", d.failed)] {
                t.line("", &[("outcome", outcome)], n.into());
            }
        }
        if let Some(c) = &self.counted {
            counted_lines(&mut t, c);
        }
        if let Some(r) = &self.rate_limit {
            t.gauge("reviewer_github_rate_limit_remaining", "Requests GitHub's rate limit still allowed, as its last answer to this server said. Nothing is asked to learn it.");
            t.line("", &[], r.remaining as f64);
            if let Some(limit) = r.limit {
                t.gauge("reviewer_github_rate_limit", "Requests GitHub's rate limit allows in a window, as its last answer said.");
                t.line("", &[], limit as f64);
            }
            if let Some(at) = r.resets_at {
                t.gauge("reviewer_github_rate_limit_reset_time_seconds", "When GitHub's rate limit starts again, in Unix time, as its last answer said.");
                t.line("", &[], seconds(at));
            }
        }
        t.0
    }
}

fn now_lines(t: &mut Text, now: &Now) {
    let q = &now.queue;
    t.gauge("reviewer_queue_reviews", "Reviews waiting or running now, read from the database.");
    t.line("", &[("state", "queued")], q.queued as f64);
    t.line("", &[("state", "running")], q.running as f64);
    t.gauge("reviewer_queue_running_limit", "Reviews that may run at once (the Settings page), read from the database.");
    t.line("", &[], q.limit.into());
    t.gauge("reviewer_queue_oldest_wait_seconds", "How long the oldest queued review has waited; 0 with none queued. Read from the database.");
    t.line("", &[], q.oldest_wait_secs.unwrap_or(0.0));
    let Some(s) = &now.subscription else { return };
    if !s.windows.is_empty() {
        t.gauge("reviewer_subscription_used_ratio", "The share of the Claude subscription's limit used, 0 to 1, by window, as the last review on it reported. Left out when not reported, since reset, or when the review job does not run on it.");
        for (window, used) in &s.windows {
            t.line("", &[("window", window)], *used);
        }
    }
    t.gauge("reviewer_automatic_reviews_held", "1 while automatic reviews wait, by why: the subscription's limit, or the monthly budget (as the last poll found it).");
    t.line("", &[("reason", "subscription")], u8::from(s.held).into());
    t.line("", &[("reason", "budget")], u8::from(s.paused).into());
}

fn counted_lines(t: &mut Text, c: &Counted) {
    t.counter("reviewer_reviews_finished_total", "Reviews that ended since the server started, by outcome: one for each review, also when saving how it ended failed. One put back in the queue has not ended.");
    for (outcome, n) in &c.reviews {
        t.line("", &[("outcome", outcome)], *n as f64);
    }
    t.counter("reviewer_reviews_cut_by_ceiling_total", "Of the incomplete reviews in reviewer_reviews_finished_total, those incomplete only because their ceiling left files out: nothing went wrong. A review of the files left out is a review of its own.");
    t.line("", &[], c.cut_by_ceiling as f64);
    if !c.by_repository.is_empty() {
        t.counter("reviewer_repository_reviews_finished_total", "The same by repository, for the first REVIEWER_METRICS_REPOSITORIES of them; the rest are `other`, and a review of no pull request is `none`.");
        for ((repository, outcome), n) in &c.by_repository {
            t.line("", &[("repository", repository), ("outcome", outcome)], *n as f64);
        }
    }
    t.family("reviewer_review_duration_seconds", "histogram", "How long the reviews that ended since the server started ran, the failed ones too.");
    let mut so_far = 0;
    for (n, le) in c.durations.iter().zip(BUCKETS.iter().map(|b| b.to_string()).chain(["+Inf".to_string()])) {
        so_far += n;
        t.line("_bucket", &[("le", &le)], so_far as f64);
    }
    t.line("_sum", &[], c.duration_secs);
    t.line("_count", &[], so_far as f64);
    if !c.used.is_empty() {
        t.counter("reviewer_model_tokens_total", "Tokens the reviews' and replies' model calls used since the server started, by job, kind of provider and direction. Counted when a review, or a try at a reply, ends.");
        for (k, u) in &c.used {
            for (direction, n) in [("input", u.input_tokens), ("output", u.output_tokens)] {
                t.line("", &[("model_job", k.job), ("provider", k.provider), ("direction", direction)], n as f64);
            }
        }
        t.counter("reviewer_model_cost_usd_total", "US dollars the reviews' and replies' model calls were billed since the server started, as far as it is known; calls on a subscription's login are not billed. Counted when a review, or a try at a reply, ends.");
        for (k, u) in &c.used {
            t.line("", &[("model_job", k.job), ("provider", k.provider)], u.cost_usd);
        }
        t.counter("reviewer_model_requests_total", "Requests the reviews and replies made to a model since the server started, by what came of each: answered, no_answer (the provider's error), out_of_tokens, unusable, given_up. Counted when a review, or a try at a reply, ends.");
        for (k, u) in &c.used {
            for (outcome, n) in [("answered", u.answered), ("no_answer", u.no_answer), ("out_of_tokens", u.out_of_tokens), ("unusable", u.unusable), ("given_up", u.given_up)] {
                t.line("", &[("model_job", k.job), ("provider", k.provider), ("outcome", outcome)], n as f64);
            }
        }
        t.counter("reviewer_model_retries_total", "Of those requests, the ones that asked again after a failure.");
        for (k, u) in &c.used {
            t.line("", &[("model_job", k.job), ("provider", k.provider)], u.retries as f64);
        }
    }
    t.counter("reviewer_model_cost_unknown_total", "Reviews, and tries at a reply, since the server started with calls whose cost is not known, so reviewer_model_cost_usd_total is the least it was.");
    t.line("", &[], c.cost_unknown as f64);
    if !c.models.is_empty() {
        t.gauge("reviewer_model_info", "The model each job of the last review, or the last reply, was set to use (a setting, not a model's answer; empty: the agent's own default); always 1.");
        for (k, model) in &c.models {
            let model: String = model.chars().take(MODEL_CHARS).collect();
            t.line("", &[("model_job", k.job), ("provider", k.provider), ("model", &model)], 1.0);
        }
    }
    t.counter("reviewer_findings_total", "Findings of the reviews that ended since the server started, by severity and the second look's verdict (unchecked: never sent to it).");
    for ((severity, verdict), n) in &c.findings {
        t.line("", &[("severity", severity), ("verdict", verdict)], *n as f64);
    }
    t.counter("reviewer_webhook_deliveries_total", "GitHub's webhook deliveries since the server started, one for each delivery, by what came of it (refused: the signature was not right; not_written: the database did not take it; repeated: it came before).");
    for (result, n) in &c.webhooks {
        t.line("", &[("result", result)], *n as f64);
    }
    t.counter("reviewer_polls_total", "Looks for new pull requests by the poller since the server started: one for each repository in each round, by result (queued: at least one review was; paused: left out for the budget).");
    for (result, n) in &c.polls {
        t.line("", &[("result", result)], *n as f64);
    }
    t.counter("reviewer_replies_total", "Replies on GitHub to the reviewer's comments dealt with since the server started, by what came of each, once: answered, withdrawn (answered, and the finding withdrawn), nothing (nothing to say), skipped (not one to answer), failed, dropped (a person dropped the draft). A draft waiting for a person is counted when it is sent or dropped.");
    for (outcome, n) in &c.replies {
        t.line("", &[("outcome", outcome)], *n as f64);
    }
    t.counter("reviewer_notifications_total", "Notifications that ended since the server started, by channel and by what came of each, once: sent, refused (the service will not take it), gave_up (it could not be sent in five tries), unsure (no answer came, so it may have arrived), expired (not sent within a day). Tests are counted too.");
    for ((channel, result), n) in &c.notifications {
        t.line("", &[("channel", channel), ("result", result)], *n as f64);
    }
}

fn seconds(t: DateTime<Utc>) -> f64 {
    t.timestamp_millis() as f64 / 1000.0
}

/// The text format as it is written: a family's HELP and TYPE, then its lines.
#[derive(Default)]
struct Text(String, &'static str);

impl Text {
    fn family(&mut self, name: &'static str, kind: &str, help: &str) {
        self.1 = name;
        let help = help.replace('\\', "\\\\").replace('\n', "\\n");
        let _ = writeln!(self.0, "# HELP {name} {help}\n# TYPE {name} {kind}");
    }
    fn gauge(&mut self, name: &'static str, help: &str) {
        self.family(name, "gauge", help);
    }
    fn counter(&mut self, name: &'static str, help: &str) {
        self.family(name, "counter", help);
    }
    fn line(&mut self, suffix: &str, labels: &[(&str, &str)], value: f64) {
        let escaped = |v: &str| v.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n");
        let labels = labels.iter().map(|(k, v)| format!("{k}=\"{}\"", escaped(v))).collect::<Vec<_>>().join(",");
        let labels = if labels.is_empty() { labels } else { format!("{{{labels}}}") };
        let _ = writeln!(self.0, "{}{suffix}{labels} {value}", self.1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::usage::{JobUsed, TokenUsage, Usage};
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::atomic::{AtomicU32, Ordering};

    type Labels = BTreeMap<String, String>;
    /// Each family's type, and its samples: suffix, labels, value.
    type Families = BTreeMap<String, (String, Vec<(String, Labels, f64)>)>;

    /// Reads the format strictly, as promtool does: every line's grammar,
    /// HELP and TYPE once and before the samples, a family in one piece, no
    /// series twice, the names a type asks for, whole histograms.
    fn read(text: &str) -> Result<Families, String> {
        let mut families: Families = BTreeMap::new();
        let (mut now, mut help) = (String::new(), None::<String>);
        let mut series = BTreeSet::new();
        let name_ok = |n: &str| n.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !text.ends_with('\n') {
            return Err("no newline at the end".into());
        }
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("# HELP ") {
                let (name, words) = rest.split_once(' ').ok_or("HELP with no text")?;
                if words.trim().is_empty() || families.contains_key(name) {
                    return Err(format!("HELP: {line}"));
                }
                help = Some(name.to_string());
            } else if let Some(rest) = line.strip_prefix("# TYPE ") {
                let (name, kind) = rest.split_once(' ').ok_or("TYPE with no type")?;
                if help.as_deref() != Some(name) || !name_ok(name) || !["counter", "gauge", "histogram"].contains(&kind) || (kind == "counter") != name.ends_with("_total") {
                    return Err(format!("TYPE: {line}"));
                }
                if families.insert(name.to_string(), (kind.to_string(), Vec::new())).is_some() {
                    return Err(format!("twice: {name}"));
                }
                now = name.to_string();
            } else {
                let end = line.find(['{', ' ']).ok_or_else(|| format!("no value: {line}"))?;
                let (name, mut rest) = line.split_at(end);
                let (kind, samples) = families.get_mut(&now).ok_or("a sample before its TYPE")?;
                let suffix = name.strip_prefix(now.as_str()).ok_or_else(|| format!("not of its family: {line}"))?;
                if !(suffix.is_empty() && kind != "histogram" || kind == "histogram" && ["_bucket", "_sum", "_count"].contains(&suffix)) {
                    return Err(format!("name: {line}"));
                }
                let mut labels = Labels::new();
                if let Some(inside) = rest.strip_prefix('{') {
                    rest = inside;
                    loop {
                        let (label, after) = rest.split_once("=\"").ok_or_else(|| format!("label: {line}"))?;
                        let mut value = String::new();
                        let mut chars = after.char_indices();
                        let close = loop {
                            match chars.next().ok_or_else(|| format!("open: {line}"))? {
                                (i, '"') => break i,
                                (_, '\\') => match chars.next() {
                                    Some((_, 'n')) => value.push('\n'),
                                    Some((_, c @ ('\\' | '"'))) => value.push(c),
                                    _ => return Err(format!("escape: {line}")),
                                },
                                (_, c) => value.push(c),
                            }
                        };
                        if !name_ok(label) || labels.insert(label.to_string(), value).is_some() {
                            return Err(format!("label: {line}"));
                        }
                        rest = &after[close + 1..];
                        match rest.strip_prefix(',') {
                            Some(more) => rest = more,
                            None => break,
                        }
                    }
                    rest = rest.strip_prefix('}').ok_or_else(|| format!("not closed: {line}"))?;
                }
                let value: f64 = rest.strip_prefix(' ').and_then(|v| v.parse().ok()).ok_or_else(|| format!("value: {line}"))?;
                if !value.is_finite() || (kind != "gauge" && value < 0.0) || !series.insert((name.to_string(), labels.clone())) {
                    return Err(format!("value or twice: {line}"));
                }
                samples.push((suffix.to_string(), labels, value));
            }
        }
        for (name, (kind, samples)) in &families {
            if samples.is_empty() {
                return Err(format!("no samples: {name}"));
            }
            if kind == "histogram" {
                let buckets: Vec<(f64, f64)> = samples.iter().filter(|s| s.0 == "_bucket").map(|s| (s.1["le"].parse().unwrap(), s.2)).collect();
                let count = samples.iter().find(|s| s.0 == "_count").ok_or("no _count")?.2;
                if !buckets.windows(2).all(|w| w[0].0 < w[1].0 && w[0].1 <= w[1].1) || buckets.last() != Some(&(f64::INFINITY, count)) || !samples.iter().any(|s| s.0 == "_sum") {
                    return Err(format!("histogram: {name}"));
                }
            }
        }
        Ok(families)
    }

    fn full(model: &str) -> (Counters, Figures) {
        let counters = Counters::new(1);
        let mut usage = Usage::default();
        usage.tool("review-changes").add_reply(Some(TokenUsage { prompt_tokens: 1200, completion_tokens: 30 }));
        usage.jobs.insert("review".into(), JobUsed { provider: "api".into(), model: model.into(), ..JobUsed::default() });
        counters.used(&usage);
        counters.review("complete", 42.0, Some("o/a"), None);
        counters.review("failed", 4000.0, Some("o/b"), None);
        counters.webhook("queued");
        let now = Now { queue: QueueNow { queued: 2, running: 1, limit: 3, oldest_wait_secs: Some(12.5) }, subscription: Some(Subscription { windows: vec![("five_hour", 0.25)], held: true, paused: false }) };
        let recent = Recent { hour: Window::default(), day: Window { done: 5, incomplete: 2, failed: 1, ..Window::default() }, truncated: false };
        let rate = RateLimit { remaining: 4999, limit: Some(5000), resets_at: Some(Utc::now()), seen_at: Utc::now() };
        let f = Figures { at: Utc::now(), started: counters.started(), reviews: Some(Read { now: Some(now), recent: Some(recent) }), counted: Some(counters.snapshot()), rate_limit: Some(rate) };
        (counters, f)
    }

    #[test]
    fn the_text_is_the_format_with_every_family_and_both_answers_agree() {
        let (_, f) = full("m");
        let text = f.prometheus();
        let families = read(&text).unwrap_or_else(|e| panic!("{e}\n{text}"));
        for name in ["build_info", "queue_reviews", "queue_running_limit", "queue_oldest_wait_seconds", "reviews_finished_total", "reviews_cut_by_ceiling_total", "review_duration_seconds", "model_tokens_total", "model_cost_usd_total", "model_requests_total", "findings_total", "webhook_deliveries_total", "polls_total", "replies_total", "notifications_total", "model_cost_unknown_total", "github_rate_limit_remaining", "subscription_used_ratio", "automatic_reviews_held"] {
            assert!(families.contains_key(&format!("reviewer_{name}")), "{name}\n{text}");
        }
        let of = |family: &str, label: &str, value: &str| families[&format!("reviewer_{family}")].1.iter().find(|s| s.1.get(label).is_some_and(|v| v == value)).map(|s| s.2);
        assert_eq!((of("queue_reviews", "state", "queued"), of("reviews_last_day", "outcome", "complete"), of("automatic_reviews_held", "reason", "subscription")), (Some(2.0), Some(3.0), Some(1.0)));
        assert_eq!((of("review_duration_seconds", "le", "60"), of("review_duration_seconds", "le", "3600"), of("review_duration_seconds", "le", "+Inf")), (Some(1.0), Some(1.0), Some(2.0)));
        assert_eq!((of("repository_reviews_finished_total", "repository", "o/a"), of("repository_reviews_finished_total", "repository", "other")), (Some(1.0), Some(1.0)));
        let v = f.json();
        assert_eq!((v["queue"]["queued"].as_u64(), v["last_day"]["done"].as_u64(), v["since_start"]["reviews"]["failed"].as_u64(), v["since_start"]["models"][0]["input_tokens"].as_u64()), (Some(2), Some(5), Some(1), Some(1200)));
        // A counter is there from the start, at 0: a first one is an increase.
        assert_eq!((of("reviews_finished_total", "outcome", "incomplete"), of("polls_total", "result", "failed")), (Some(0.0), Some(0.0)));
    }

    #[test]
    fn a_failed_read_leaves_out_its_gauges_and_is_said() {
        let (_, mut f) = full("m");
        let said = |f: &Figures| read(&f.prometheus()).unwrap()["reviewer_metrics_read_failed"].1.iter().map(|s| (s.1["read"].clone(), s.2)).collect::<BTreeMap<_, _>>();
        assert_eq!((said(&f)["queue"], said(&f)["last_day"], f.json()["database_reads_failed"].clone()), (0.0, 0.0, json!([])));
        f.reviews.as_mut().unwrap().now = None;
        assert_eq!((said(&f)["queue"], said(&f)["last_day"]), (1.0, 0.0));
        let families = read(&f.prometheus()).unwrap();
        assert!(!families.contains_key("reviewer_queue_reviews") && families.contains_key("reviewer_reviews_last_day") && families.contains_key("reviewer_reviews_finished_total"));
        f.reviews.as_mut().unwrap().recent = None;
        let (families, v) = (read(&f.prometheus()).unwrap(), f.json());
        assert!(!families.contains_key("reviewer_reviews_last_day") && families.contains_key("reviewer_model_tokens_total"));
        assert_eq!((v["database_reads_failed"].clone(), v["queue"].clone(), v["reviews_available"].clone(), v["since_start"]["reviews"]["complete"].clone()), (json!(["queue", "last_day"]), Value::Null, json!(true), json!(1)));
    }

    /// Through the routes: a database that gives nothing still leaves a 200
    /// with what was counted in memory.
    #[tokio::test]
    async fn with_the_database_away_both_routes_answer_the_counters() {
        use tower::ServiceExt;
        let pool = sqlx::postgres::PgPoolOptions::new().connect_lazy("postgres://nobody@127.0.0.1:1/none").unwrap();
        let reviews = super::super::Reviews {
            finished_since: std::sync::Arc::new(|_| Box::pin(async { anyhow::bail!("away") })),
            finished_one: std::sync::Arc::new(|_| Box::pin(async { Ok(None) })),
            of_pulls: std::sync::Arc::new(|_| Box::pin(async { Ok((Vec::new(), false)) })),
            queue_now: std::sync::Arc::new(|| Box::pin(async { anyhow::bail!("away") })),
        };
        let handed = super::super::Handed { counters: Some(full("m").0), ..Default::default() };
        let state = super::super::start(pool, crate::server::events::Events::new(), Some(reviews), None, handed);
        let get = |path: &'static str| {
            let app = super::super::router(state.clone());
            async move {
                let res = app.oneshot(axum::http::Request::get(path).body(axum::body::Body::empty()).unwrap()).await.unwrap();
                (res.status().as_u16(), String::from_utf8(axum::body::to_bytes(res.into_body(), 1 << 20).await.unwrap().to_vec()).unwrap())
            }
        };
        let (status, text) = get("/metrics/prometheus").await;
        let families = read(&text).unwrap();
        assert_eq!((status, families["reviewer_metrics_read_failed"].1.iter().map(|s| s.2).collect::<Vec<_>>()), (200, vec![1.0, 1.0]));
        assert!(families["reviewer_reviews_finished_total"].1.iter().any(|s| s.2 == 1.0));
        let (status, json) = get("/metrics").await;
        let v: Value = serde_json::from_str(&json).unwrap();
        assert_eq!((status, v["database_reads_failed"].clone(), v["since_start"]["reviews"]["failed"].clone()), (200, json!(["queue", "last_day"]), json!(1)));
    }

    #[test]
    fn a_label_cannot_forge_a_line_and_is_cut() {
        let name = format!("a\"}} 1\nforged_total{{x=\"\\\n# TYPE y gauge{}", "z".repeat(500));
        let text = full(&name).1.prometheus();
        let families = read(&text).unwrap();
        assert!(!families.contains_key("forged_total") && !families.contains_key("y"));
        let model = &families["reviewer_model_info"].1[0].1["model"];
        assert_eq!(*model, name.chars().take(MODEL_CHARS).collect::<String>());
    }

    #[test]
    fn the_reader_refuses_what_is_not_the_format() {
        let ok = "# HELP a_total x\n# TYPE a_total counter\na_total{b=\"c\"} 1\n";
        assert!(read(ok).is_ok());
        for bad in [ok.trim_end(), "a 1\n", "# HELP a x\n# TYPE a counter\na 1\n", "# HELP a x\n# TYPE a gauge\na 1\na 2\n", "# HELP a x\n# TYPE a gauge\na{b=c} 1\n", "# HELP a x\n# TYPE a gauge\nb 1\n", "# HELP a x\n# TYPE a gauge\na{b=\"\\q\"} 1\n", "# HELP a x\n# TYPE a gauge\na NaN\n", "# HELP a x\n# TYPE a histogram\na_bucket{le=\"1\"} 1\na_sum 1\na_count 1\n"] {
            assert!(read(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn counters_never_go_down() {
        let (counters, before) = full("m");
        counters.review("incomplete", 1.0, None, None);
        let after = Figures { counted: Some(counters.snapshot()), ..full("m").1 };
        let (a, b) = (read(&before.prometheus()).unwrap(), read(&after.prometheus()).unwrap());
        for (name, (kind, samples)) in a.iter().filter(|(_, f)| f.0 != "gauge") {
            for s in samples {
                let next = b[name].1.iter().find(|n| (&n.0, &n.1) == (&s.0, &s.1)).unwrap_or_else(|| panic!("{kind} {name} lost {:?}", s.1));
                assert!(next.2 >= s.2, "{name}");
            }
        }
    }

    #[tokio::test]
    async fn many_at_once_are_one_read_and_a_failed_one_is_not_tried_again_at_once() {
        let (shared, reads) = (Shared::<u32>::default(), AtomicU32::new(0));
        let ask = |fails: bool| {
            let (shared, reads) = (&shared, &reads);
            async move {
                shared.get(DAY_FOR, "test", async {
                    reads.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(Wait::from_millis(20)).await;
                    if fails { Err(anyhow::anyhow!("no")) } else { Ok(7) }
                }).await
            }
        };
        let all = futures_util::future::join_all((0..50).map(|_| ask(true))).await;
        assert!(all.iter().all(Option::is_none) && reads.load(Ordering::SeqCst) == 1);
        *shared.0.lock().await = None;
        let all = futures_util::future::join_all((0..50).map(|_| ask(false))).await;
        assert!(all.iter().all(|v| *v == Some(7)) && reads.load(Ordering::SeqCst) == 2);
    }
}
