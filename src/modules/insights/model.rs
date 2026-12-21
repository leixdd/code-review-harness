//! The insights module's JSON and pure logic: a person's mark on a finding,
//! the dashboard (review records added up over a period, in total and per
//! repository, stack, severity, tool, model and instructions), and the
//! server's health over the last hour and day. No database, no network.
//!
//! Every rate is sent as its two counts, never as a fraction alone, so a
//! front end always shows the denominator.

use crate::pipeline::record::ReviewRecord;
use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use uuid::Uuid;

/// The periods the dashboard offers, in days; any whole number from 1 to
/// `MAX_DAYS` is taken.
pub const DEFAULT_DAYS: i64 = 30;
pub const MAX_DAYS: i64 = 365;

/// A person's mark on a finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mark {
    Useful,
    Wrong,
}

impl Mark {
    pub fn name(self) -> &'static str {
        match self {
            Mark::Useful => "useful",
            Mark::Wrong => "wrong",
        }
    }

    pub fn parse(s: &str) -> Option<Mark> {
        match s {
            "useful" => Some(Mark::Useful),
            "wrong" => Some(Mark::Wrong),
            _ => None,
        }
    }
}

/// What `PUT .../feedback` takes.
#[derive(Debug, Deserialize)]
pub struct NewMark {
    pub mark: String,
}

/// One finding's mark as stored and answered.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Feedback {
    pub review_id: Uuid,
    pub finding_id: String,
    pub mark: Mark,
    pub marked_at: DateTime<Utc>,
}

/// A finding id as a review gives them: `f-` and a number.
pub fn finding_id_ok(id: &str) -> bool {
    id.strip_prefix("f-").is_some_and(|n| !n.is_empty() && n.len() <= 6 && n.bytes().all(|b| b.is_ascii_digit()))
}

/// The period asked for (`?days=`), in whole days.
pub fn days(given: Option<&str>) -> Result<i64, String> {
    let Some(text) = given.map(str::trim).filter(|s| !s.is_empty()) else { return Ok(DEFAULT_DAYS) };
    match text.parse::<i64>() {
        Ok(n) if (1..=MAX_DAYS).contains(&n) => Ok(n),
        _ => Err(format!("days must be a whole number from 1 to {MAX_DAYS} (\"{}\" is not).", text.chars().take(20).collect::<String>())),
    }
}

/// The start of a period of `days` calendar days (UTC) that ends today:
/// midnight of the first day.
pub fn period_start(now: DateTime<Utc>, days: i64) -> DateTime<Utc> {
    let first = now.date_naive() - Duration::days(days - 1);
    first.and_hms_opt(0, 0, 0).map(|t| t.and_utc()).unwrap_or(now)
}

/// Marks by (review, finding).
pub type Marks = HashMap<(Uuid, String), Mark>;

pub fn marks(feedback: &[Feedback]) -> Marks {
    feedback.iter().map(|f| ((f.review_id, f.finding_id.clone()), f.mark)).collect()
}

/// Counts of marks: `useful` and `wrong` of `marked` (the findings with a
/// mark), of `findings`.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct MarkCounts {
    pub useful: u32,
    pub wrong: u32,
    pub marked: u32,
}

/// The second look's verdicts over the findings.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Verdicts {
    pub confirmed: u32,
    pub unsure: u32,
    pub rejected: u32,
    pub not_checked: u32,
    /// Never sent to the second look.
    pub unchecked: u32,
}

/// The figures of one group of reviews (or of findings, for a severity or
/// a tool: `finding_level`, where cost and time are the review's and are
/// not shared out, so they are `null`).
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Group {
    /// The group's name (`null`: none, e.g. a pasted diff has no repository).
    pub key: Option<String>,
    pub finding_level: bool,
    /// Reviews finished in the period (in the group): done and failed.
    pub reviews: u32,
    pub done: u32,
    pub failed: u32,
    /// Done reviews that were incomplete (a rate of `done`).
    pub incomplete: u32,
    pub findings: u32,
    pub feedback: MarkCounts,
    pub verdicts: Verdicts,
    /// What the reviews were billed, summed over the `cost_known` reviews
    /// whose cost is known.
    pub cost_usd: Option<f64>,
    pub cost_known: u32,
    /// `cost_usd` over the findings marked useful; `null` with none.
    pub cost_per_useful_usd: Option<f64>,
    /// The median run time of the `timed` reviews with one.
    pub median_secs: Option<f64>,
    pub timed: u32,
    /// Chat requests with a reply, and those without (no answer), out of
    /// tokens, unusable and asked again; decision requests and those without.
    pub requests: u64,
    pub no_answer: u64,
    pub out_of_tokens: u64,
    pub unusable: u64,
    pub retries: u64,
    pub decision_requests: u64,
    pub decision_no_answer: u64,
    /// Proposals the reviewer made that pointed at no line, dropped.
    pub dropped: u32,
}

/// One day of the series.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Day {
    pub day: NaiveDate,
    pub reviews: u32,
    /// Summed over `cost_known` reviews; `null` with none known.
    pub cost_usd: Option<f64>,
    pub cost_known: u32,
}

/// What `GET /api/insights` answers.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Dashboard {
    pub days: i64,
    pub since: DateTime<Utc>,
    pub until: DateTime<Utc>,
    /// False when the code reviewer is off: there are no reviews to add up.
    pub reviews_available: bool,
    /// More reviews finished in the period than are read at once.
    pub truncated: bool,
    pub totals: Group,
    /// `repository`, `stack`, `severity`, `tool`, `model`, `instructions`.
    pub by: BTreeMap<&'static str, Vec<Group>>,
    pub daily: Vec<Day>,
}

pub fn median(mut v: Vec<f64>) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    v.sort_by(|a, b| a.total_cmp(b));
    let n = v.len();
    Some(if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 })
}

/// The model a review used, as one name: the models of each job (with
/// their efforts and base URLs) when the review recorded them; else, for a
/// review stored before, provider, chat model and, when it checked, the
/// decision model.
pub fn model_key(r: &ReviewRecord) -> Option<String> {
    if let Some(m) = &r.models {
        return Some(m.clone());
    }
    let provider = r.provider.as_deref()?;
    let mut key = format!("{provider} · {}", r.chat_model.as_deref().unwrap_or("its default model"));
    if let Some(d) = &r.decision_model {
        key.push_str(&format!(" · decision: {d}"));
    }
    Some(key)
}

/// One group: the reviews in it and, of them, the findings in it.
fn group(key: Option<String>, finding_level: bool, reviews: &BTreeSet<usize>, findings: &[(usize, usize)], records: &[ReviewRecord], marks: &Marks) -> Group {
    let mut g = Group { key, finding_level, ..Group::default() };
    let mut times = Vec::new();
    let mut cost = 0.0;
    for &i in reviews {
        let r = &records[i];
        g.reviews += 1;
        match r.status.as_str() {
            "done" => {
                g.done += 1;
                if r.outcome.as_deref() == Some("incomplete") {
                    g.incomplete += 1;
                }
            }
            _ => g.failed += 1,
        }
        if !finding_level {
            if let Some(c) = r.cost_usd {
                cost += c;
                g.cost_known += 1;
            }
            if r.status == "done" {
                if let Some(s) = r.duration_secs {
                    times.push(s);
                }
            }
            let q = &r.requests;
            g.requests += q.chat_calls;
            g.no_answer += q.no_answer;
            g.out_of_tokens += q.out_of_tokens;
            g.unusable += q.unusable;
            g.retries += q.retries;
            g.decision_requests += q.decision_calls;
            g.decision_no_answer += q.decision_no_answer;
            g.dropped += r.dropped;
        }
    }
    for &(i, k) in findings {
        let (r, f) = (&records[i], &records[i].findings[k]);
        g.findings += 1;
        match f.verdict.as_deref() {
            Some("confirmed") => g.verdicts.confirmed += 1,
            Some("unsure") => g.verdicts.unsure += 1,
            Some("rejected") => g.verdicts.rejected += 1,
            Some(_) => g.verdicts.not_checked += 1,
            None => g.verdicts.unchecked += 1,
        }
        if let Some(m) = marks.get(&(r.id, f.id.clone())) {
            g.feedback.marked += 1;
            match m {
                Mark::Useful => g.feedback.useful += 1,
                Mark::Wrong => g.feedback.wrong += 1,
            }
        }
    }
    if !finding_level {
        g.timed = times.len() as u32;
        g.median_secs = median(times);
        g.cost_usd = (g.cost_known > 0).then_some(cost);
        g.cost_per_useful_usd = g.cost_usd.filter(|_| g.feedback.useful > 0).map(|c| c / g.feedback.useful as f64);
    }
    g
}

/// Groups records by a review-level key (a review may have several keys,
/// as a review of two stacks; none: the `null` group).
fn by_review(records: &[ReviewRecord], marks: &Marks, keys: impl Fn(&ReviewRecord) -> Vec<Option<String>>) -> Vec<Group> {
    let mut sets: BTreeMap<Option<String>, BTreeSet<usize>> = BTreeMap::new();
    for (i, r) in records.iter().enumerate() {
        for k in keys(r) {
            sets.entry(k).or_default().insert(i);
        }
    }
    let mut out: Vec<Group> = sets
        .into_iter()
        .map(|(k, set)| {
            let findings: Vec<(usize, usize)> = set.iter().flat_map(|&i| (0..records[i].findings.len()).map(move |n| (i, n))).collect();
            group(k, false, &set, &findings, records, marks)
        })
        .collect();
    sort(&mut out);
    out
}

/// Groups findings by a finding-level key (severity, tool).
fn by_finding(records: &[ReviewRecord], marks: &Marks, key: impl Fn(&crate::pipeline::record::FindingRecord) -> String) -> Vec<Group> {
    // Per key: the reviews with such a finding, and the findings (review, finding).
    type Found = (BTreeSet<usize>, Vec<(usize, usize)>);
    let mut found: BTreeMap<String, Found> = BTreeMap::new();
    for (i, r) in records.iter().enumerate() {
        for (n, f) in r.findings.iter().enumerate() {
            let e = found.entry(key(f)).or_default();
            e.0.insert(i);
            e.1.push((i, n));
        }
    }
    let mut out: Vec<Group> = found.into_iter().map(|(k, (set, findings))| group(Some(k), true, &set, &findings, records, marks)).collect();
    sort(&mut out);
    out
}

fn sort(groups: &mut [Group]) {
    groups.sort_by(|a, b| b.reviews.cmp(&a.reviews).then(b.findings.cmp(&a.findings)).then(a.key.cmp(&b.key)));
}

/// The dashboard over the records that finished in the period.
pub fn dashboard(records: &[ReviewRecord], feedback: &[Feedback], days: i64, now: DateTime<Utc>, available: bool, truncated: bool) -> Dashboard {
    let since = period_start(now, days);
    let records: Vec<ReviewRecord> = records.iter().filter(|r| r.finished_at.is_some_and(|t| t >= since && t <= now)).cloned().collect();
    let marks = marks(feedback);
    let all: BTreeSet<usize> = (0..records.len()).collect();
    let all_findings: Vec<(usize, usize)> = records.iter().enumerate().flat_map(|(i, r)| (0..r.findings.len()).map(move |n| (i, n))).collect();
    let totals = group(None, false, &all, &all_findings, &records, &marks);
    let severity_order = |g: &Group| crate::shared::types::Severity::ALL.iter().position(|s| Some(s.name()) == g.key.as_deref()).unwrap_or(99);
    let mut severity = by_finding(&records, &marks, |f| f.severity.clone());
    severity.sort_by_key(severity_order);
    let mut by = BTreeMap::new();
    by.insert("repository", by_review(&records, &marks, |r| vec![r.repository.clone()]));
    by.insert("stack", by_review(&records, &marks, |r| if r.stacks.is_empty() { vec![None] } else { r.stacks.iter().cloned().map(Some).collect() }));
    by.insert("severity", severity);
    by.insert("tool", by_finding(&records, &marks, |f| f.tool.clone()));
    by.insert("model", by_review(&records, &marks, |r| vec![model_key(r)]));
    by.insert("instructions", by_review(&records, &marks, |r| vec![r.instructions.clone()]));
    let mut daily: Vec<Day> = (0..days).map(|n| Day { day: since.date_naive() + Duration::days(n), reviews: 0, cost_usd: None, cost_known: 0 }).collect();
    for r in &records {
        let Some(t) = r.finished_at else { continue };
        let n = (t.date_naive() - since.date_naive()).num_days();
        if let Some(d) = usize::try_from(n).ok().and_then(|n| daily.get_mut(n)) {
            d.reviews += 1;
            if let Some(c) = r.cost_usd {
                d.cost_usd = Some(d.cost_usd.unwrap_or(0.0) + c);
                d.cost_known += 1;
            }
        }
    }
    Dashboard { days, since, until: now, reviews_available: available, truncated, totals, by, daily }
}

/// The reviews that finished in a window, and what their requests met.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Window {
    pub done: u32,
    pub failed: u32,
    /// Done reviews that were incomplete.
    pub incomplete: u32,
    /// Chat requests with a reply (the denominator of the next four).
    pub requests: u64,
    /// Provider errors: chat requests that got no reply at all.
    pub no_answer: u64,
    pub out_of_tokens: u64,
    pub unusable: u64,
    pub retries: u64,
    pub decision_requests: u64,
    pub decision_no_answer: u64,
}

pub fn window(records: &[ReviewRecord], since: DateTime<Utc>) -> Window {
    let mut w = Window::default();
    for r in records.iter().filter(|r| r.finished_at.is_some_and(|t| t >= since)) {
        if r.status == "done" {
            w.done += 1;
            if r.outcome.as_deref() == Some("incomplete") {
                w.incomplete += 1;
            }
        } else {
            w.failed += 1;
        }
        let q = &r.requests;
        w.requests += q.chat_calls;
        w.no_answer += q.no_answer;
        w.out_of_tokens += q.out_of_tokens;
        w.unusable += q.unusable;
        w.retries += q.retries;
        w.decision_requests += q.decision_calls;
        w.decision_no_answer += q.decision_no_answer;
    }
    w
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::record::{FindingRecord, Requests, SecondLook};

    fn t(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    fn finding(id: &str, severity: &str, tool: &str, verdict: Option<&str>) -> FindingRecord {
        FindingRecord { id: id.into(), severity: severity.into(), tool: tool.into(), verdict: verdict.map(str::to_owned), probability: None, confidence: None, owasp: None }
    }

    #[test]
    fn the_model_group_is_the_combination_when_recorded_else_the_old_key() {
        let mut r = rec(1, "2026-12-20T10:00:00Z", "done", Some("complete"), None, None, None, vec![]);
        assert_eq!(model_key(&r).as_deref(), Some("api · m"));
        r.decision_model = Some("d".into());
        assert_eq!(model_key(&r).as_deref(), Some("api · m · decision: d"));
        r.models = Some("review: api m (effort high) · check: decision d at api.novita.ai".into());
        assert_eq!(model_key(&r).as_deref(), Some("review: api m (effort high) · check: decision d at api.novita.ai"));
    }

    #[allow(clippy::too_many_arguments)]
    fn rec(n: u128, finished: &str, status: &str, outcome: Option<&str>, repo: Option<&str>, cost: Option<f64>, secs: Option<f64>, findings: Vec<FindingRecord>) -> ReviewRecord {
        ReviewRecord {
            id: Uuid::from_u128(n),
            status: status.into(),
            outcome: outcome.map(str::to_owned),
            created_at: t(finished),
            started_at: None,
            finished_at: Some(t(finished)),
            wait_secs: None,
            duration_secs: secs,
            stages: BTreeMap::new(),
            source: "pull".into(),
            repository: repo.map(str::to_owned),
            pull_number: None,
            trigger: "auto".into(),
            provider: Some("api".into()),
            chat_model: Some("m".into()),
            decision_model: None,
            models: None,
            instructions: Some("abc".into()),
            guidelines: Some("default".into()),
            guideline_files: vec![],
            stacks: vec!["Rust".into(), "Python".into()],
            cost_usd: cost,
            charges: crate::pipeline::record::charges(None, false),
            requests: Requests { chat_calls: 4, no_answer: 1, retries: 1, ..Requests::default() },
            dropped: 1,
            not_reviewed: 0,
            second_look: SecondLook::default(),
            severities: BTreeMap::new(),
            findings,
        }
    }

    fn marked(n: u128, f: &str, m: Mark) -> Feedback {
        Feedback { review_id: Uuid::from_u128(n), finding_id: f.into(), mark: m, marked_at: t("2026-12-20T00:00:00Z") }
    }

    #[test]
    fn ids_marks_and_days_are_checked() {
        assert!(finding_id_ok("f-1") && finding_id_ok("f-123456"));
        for bad in ["f-", "f-x", "g-1", "f-1234567", "f-1;drop", ""] {
            assert!(!finding_id_ok(bad), "{bad}");
        }
        assert_eq!((Mark::parse("useful"), Mark::parse("wrong"), Mark::parse("meh")), (Some(Mark::Useful), Some(Mark::Wrong), None));
        assert_eq!(days(None), Ok(30));
        assert_eq!(days(Some("7")), Ok(7));
        assert!(days(Some("0")).is_err() && days(Some("366")).is_err() && days(Some("x")).is_err());
        assert_eq!(period_start(t("2026-12-21T15:00:00Z"), 7), t("2026-12-15T00:00:00Z"));
        assert_eq!(median(vec![3.0, 1.0, 2.0]), Some(2.0));
        assert_eq!(median(vec![4.0, 1.0]), Some(2.5));
        assert_eq!(median(vec![]), None);
    }

    #[test]
    fn the_dashboard_adds_reviews_up_with_every_rate_as_two_counts() {
        let now = t("2026-12-21T12:00:00Z");
        let records = vec![
            rec(1, "2026-12-21T10:00:00Z", "done", Some("complete"), Some("o/a"), Some(0.02), Some(30.0), vec![finding("f-1", "major", "review-changes", Some("confirmed")), finding("f-2", "minor", "review-changes", Some("rejected"))]),
            rec(2, "2026-12-20T10:00:00Z", "done", Some("incomplete"), Some("o/a"), Some(0.01), Some(50.0), vec![finding("f-1", "critical", "scan-secrets", None)]),
            rec(3, "2026-12-20T11:00:00Z", "failed", None, None, None, None, vec![]),
            // Before the period: left out.
            rec(4, "2026-12-01T10:00:00Z", "done", Some("complete"), Some("o/a"), Some(9.0), Some(5.0), vec![finding("f-1", "major", "review-changes", None)]),
        ];
        let feedback = vec![marked(1, "f-1", Mark::Useful), marked(1, "f-2", Mark::Wrong), marked(2, "f-1", Mark::Useful), marked(4, "f-1", Mark::Wrong)];
        let d = dashboard(&records, &feedback, 7, now, true, false);
        let g = &d.totals;
        assert_eq!((g.reviews, g.done, g.failed, g.incomplete, g.findings), (3, 2, 1, 1, 3));
        assert_eq!(g.feedback, MarkCounts { useful: 2, wrong: 1, marked: 3 });
        assert_eq!((g.verdicts.confirmed, g.verdicts.rejected, g.verdicts.unchecked), (1, 1, 1));
        assert_eq!((g.cost_known, g.timed, g.median_secs), (2, 2, Some(40.0)));
        assert!((g.cost_usd.unwrap() - 0.03).abs() < 1e-12);
        assert!((g.cost_per_useful_usd.unwrap() - 0.015).abs() < 1e-12);
        assert_eq!((g.requests, g.no_answer, g.retries, g.dropped), (12, 3, 3, 3));
        // Per repository: the pasted diff's review has no repository.
        let repos = &d.by["repository"];
        assert_eq!(repos.iter().map(|g| (g.key.clone(), g.reviews)).collect::<Vec<_>>(), [(Some("o/a".into()), 2), (None, 1)]);
        // A review of two stacks counts in both.
        assert!(d.by["stack"].iter().all(|g| g.reviews == 3));
        // Per severity, most serious first; cost and time are not shared out.
        let sev = &d.by["severity"];
        assert_eq!(sev.iter().map(|g| g.key.clone().unwrap()).collect::<Vec<_>>(), ["critical", "major", "minor"]);
        assert!(sev.iter().all(|g| g.finding_level && g.cost_usd.is_none() && g.median_secs.is_none()));
        assert_eq!(d.by["tool"].iter().map(|g| (g.key.clone().unwrap(), g.findings)).collect::<Vec<_>>(), [("review-changes".to_string(), 2), ("scan-secrets".to_string(), 1)]);
        assert_eq!(d.by["model"][0].key.as_deref(), Some("api · m"));
        // Seven days, today last; the two reviews of the 20th on that day.
        assert_eq!(d.daily.len(), 7);
        assert_eq!(d.daily[6].day.to_string(), "2026-12-21");
        assert_eq!((d.daily[5].reviews, d.daily[5].cost_known, d.daily[6].reviews), (2, 1, 1));
        // A day with no known cost says null, not 0.
        assert_eq!((d.daily[0].cost_usd, d.daily[0].cost_known), (None, 0));
        assert_eq!(d.daily[5].cost_usd, Some(0.01));
        // An empty period.
        let empty = dashboard(&[], &[], 30, now, false, false);
        assert_eq!((empty.totals.reviews, empty.totals.cost_usd, empty.totals.median_secs, empty.reviews_available), (0, None, None, false));
        assert!(empty.by["repository"].is_empty() && empty.daily.len() == 30);
    }

    #[test]
    fn a_window_counts_what_finished_in_it() {
        let records = vec![
            rec(1, "2026-12-21T11:30:00Z", "done", Some("incomplete"), None, None, None, vec![]),
            rec(2, "2026-12-21T09:00:00Z", "failed", None, None, None, None, vec![]),
        ];
        let hour = window(&records, t("2026-12-21T11:00:00Z"));
        assert_eq!((hour.done, hour.failed, hour.incomplete, hour.requests, hour.no_answer), (1, 0, 1, 4, 1));
        let day = window(&records, t("2026-12-20T12:00:00Z"));
        assert_eq!((day.done, day.failed, day.retries), (1, 1, 2));
    }
}
