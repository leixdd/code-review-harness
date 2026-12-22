//! The insights module's JSON and pure logic: a person's mark on a finding,
//! the dashboard (review records added up over a period, in total and per
//! repository, stack, severity, tool, model and instructions), and the
//! server's health over the last hour and day. No database, no network.
//!
//! Every rate is sent as its two counts, never as a fraction alone, so a
//! front end always shows the denominator.

use super::outcomes::{Outcome, OutcomeCounts, Outcomes};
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
    /// Who marked it; `null`: not recorded (no sign-in then).
    pub marked_by: Option<String>,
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

/// The reactions on a finding's posted line comment, as last read from the
/// git host: counts only (`+1` up, `-1` down), never who reacted. Kept
/// apart from the marks given in the page, and never merged into them.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Reaction {
    pub review_id: Uuid,
    pub finding_id: String,
    pub up: u32,
    pub down: u32,
    pub read_at: DateTime<Utc>,
}

/// Counts of reactions read from the git host, per finding: of `read` (the
/// findings whose posted comment's reactions were read), `useful` with
/// more `+1` than `-1`, `wrong` with more `-1`, `even` with as many of
/// each (at least one), `none` with neither; and the reactions themselves.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ReactionCounts {
    pub read: u32,
    pub useful: u32,
    pub wrong: u32,
    pub even: u32,
    pub none: u32,
    pub up: u32,
    pub down: u32,
}

/// Reactions by (review, finding): (up, down).
pub type Reactions = HashMap<(Uuid, String), (u32, u32)>;

/// One entry per finding: when a list holds two reads of one finding, the
/// newest (`read_at`) wins, whatever their order.
pub fn reactions(list: &[Reaction]) -> Reactions {
    let mut newest: HashMap<(Uuid, String), &Reaction> = HashMap::new();
    for r in list {
        let e = newest.entry((r.review_id, r.finding_id.clone())).or_insert(r);
        if r.read_at > e.read_at {
            *e = r;
        }
    }
    newest.into_iter().map(|(k, r)| (k, (r.up, r.down))).collect()
}

/// What the groups are counted from besides the records.
pub struct Known<'a> {
    pub marks: &'a Marks,
    pub reactions: &'a Reactions,
    pub outcomes: &'a Outcomes,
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

/// Findings held back for one reason, and how people marked those (`useful`:
/// a real one was hidden).
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct HeldFor {
    pub findings: u32,
    pub useful: u32,
    pub wrong: u32,
}

/// The findings held back from posting, each under one reason.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct HeldBackCounts {
    pub findings: u32,
    /// The same kind as one the team dismissed (decision 0035).
    pub dismissed: HeldFor,
    /// Below the repository's minimum severity (decision 0034).
    pub below_severity: HeldFor,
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
    /// Marks given in the page (source `page`).
    pub feedback: MarkCounts,
    /// Reactions on the posted comments (source `github`), apart.
    pub reactions: ReactionCounts,
    /// What happened to the findings of pull request reviews afterwards,
    /// counted once per finding as first reported (a finding a follow-up
    /// found again is not counted twice).
    pub outcomes: OutcomeCounts,
    /// The same, per second-look verdict (`confirmed`, `unsure`, `rejected`).
    pub outcomes_by_verdict: BTreeMap<&'static str, OutcomeCounts>,
    pub verdicts: Verdicts,
    /// Findings held back from posting, and the marks on them, apart
    /// (decisions 0034 and 0035): they are in `findings`
    /// and `verdicts`, never in `feedback`, `reactions` or `outcomes`.
    pub held_back: HeldBackCounts,
    /// Findings the model withdrew after a reply (decision 0043), apart
    /// from people's marks: never in `feedback`.
    pub withdrawn: u32,
    /// Of `withdrawn`, those a person also dismissed: in both counts, so
    /// whoever adds the two takes these off once.
    pub withdrawn_dismissed: u32,
    /// What the reviews were billed, summed over the `cost_known` reviews
    /// whose cost is known.
    pub cost_usd: Option<f64>,
    pub cost_known: u32,
    /// `cost_usd` over the findings marked useful; `null` with none.
    pub cost_per_useful_usd: Option<f64>,
    /// `cost_usd` over the findings addressed (their lines changed
    /// afterwards); `null` with none.
    pub cost_per_addressed_usd: Option<f64>,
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
fn group(key: Option<String>, finding_level: bool, reviews: &BTreeSet<usize>, findings: &[(usize, usize)], records: &[ReviewRecord], known: &Known) -> Group {
    let mut g = Group { key, finding_level, ..Group::default() };
    for v in VERDICTS {
        g.outcomes_by_verdict.insert(v, OutcomeCounts::default());
    }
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
        g.withdrawn += u32::from(f.withdrawn);
        match f.verdict.as_deref() {
            Some("confirmed") => g.verdicts.confirmed += 1,
            Some("unsure") => g.verdicts.unsure += 1,
            Some("rejected") => g.verdicts.rejected += 1,
            Some(_) => g.verdicts.not_checked += 1,
            None => g.verdicts.unchecked += 1,
        }
        let key = (r.id, f.id.clone());
        // Held back and not posted by hand since: never posted, so it is no false alarm anyone saw, and
        // its marks judge what held it back. Counted apart.
        if f.held_back {
            g.held_back.findings += 1;
            // A match goes before the minimum severity (`post_review::hold_back`).
            let why = if f.learning.is_some() { &mut g.held_back.dismissed } else { &mut g.held_back.below_severity };
            why.findings += 1;
            match known.marks.get(&key) {
                Some(Mark::Useful) => why.useful += 1,
                Some(Mark::Wrong) => why.wrong += 1,
                None => {}
            }
            continue;
        }
        if let Some(&(up, down)) = known.reactions.get(&key) {
            let c = &mut g.reactions;
            c.read += 1;
            c.up += up;
            c.down += down;
            match up.cmp(&down) {
                std::cmp::Ordering::Greater => c.useful += 1,
                std::cmp::Ordering::Less => c.wrong += 1,
                std::cmp::Ordering::Equal if up > 0 => c.even += 1,
                std::cmp::Ordering::Equal => c.none += 1,
            }
        }
        // Once per finding as first reported: one found again by a
        // follow-up is the earlier finding, counted there.
        if let Some(o) = known.outcomes.get(&key).filter(|o| o.first.is_none()) {
            g.outcomes.add(o.outcome);
            let marked_wrong = u32::from(o.outcome == Outcome::Dismissed && known.marks.get(&key) == Some(&Mark::Wrong));
            g.outcomes.dismissed_marked_wrong += marked_wrong;
            g.withdrawn_dismissed += u32::from(o.outcome == Outcome::Dismissed && f.withdrawn);
            if let Some(c) = f.verdict.as_deref().and_then(|v| VERDICTS.iter().find(|x| **x == v)).and_then(|v| g.outcomes_by_verdict.get_mut(v)) {
                c.add(o.outcome);
                c.dismissed_marked_wrong += marked_wrong;
            }
        }
        if let Some(m) = known.marks.get(&key) {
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
        g.cost_per_addressed_usd = g.cost_usd.filter(|_| g.outcomes.addressed > 0).map(|c| c / g.outcomes.addressed as f64);
    }
    g
}

/// The verdicts outcomes are split by.
pub const VERDICTS: [&str; 3] = ["confirmed", "unsure", "rejected"];

/// Groups records by a review-level key (a review may have several keys,
/// as a review of two stacks; none: the `null` group).
fn by_review(records: &[ReviewRecord], known: &Known, keys: impl Fn(&ReviewRecord) -> Vec<Option<String>>) -> Vec<Group> {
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
            group(k, false, &set, &findings, records, known)
        })
        .collect();
    sort(&mut out);
    out
}

/// Groups findings by a finding-level key (severity, tool).
fn by_finding(records: &[ReviewRecord], known: &Known, key: impl Fn(&crate::pipeline::record::FindingRecord) -> String) -> Vec<Group> {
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
    let mut out: Vec<Group> = found.into_iter().map(|(k, (set, findings))| group(Some(k), true, &set, &findings, records, known)).collect();
    sort(&mut out);
    out
}

fn sort(groups: &mut [Group]) {
    groups.sort_by(|a, b| b.reviews.cmp(&a.reviews).then(b.findings.cmp(&a.findings)).then(a.key.cmp(&b.key)));
}

/// What is known about the findings besides the records: the page's
/// marks, the reactions read, and the outcomes (which may come from more
/// records than the period's: they are looked up by review and finding).
pub struct Facts<'a> {
    pub feedback: &'a [Feedback],
    pub reactions: &'a [Reaction],
    pub outcomes: &'a Outcomes,
}

/// The dashboard over the records that finished in the period.
pub fn dashboard(records: &[ReviewRecord], facts: Facts, days: i64, now: DateTime<Utc>, available: bool, truncated: bool) -> Dashboard {
    let since = period_start(now, days);
    let records: Vec<ReviewRecord> = records.iter().filter(|r| r.finished_at.is_some_and(|t| t >= since && t <= now)).cloned().collect();
    let marks = marks(facts.feedback);
    let reactions = reactions(facts.reactions);
    let known = Known { marks: &marks, reactions: &reactions, outcomes: facts.outcomes };
    let all: BTreeSet<usize> = (0..records.len()).collect();
    let all_findings: Vec<(usize, usize)> = records.iter().enumerate().flat_map(|(i, r)| (0..r.findings.len()).map(move |n| (i, n))).collect();
    let totals = group(None, false, &all, &all_findings, &records, &known);
    let severity_order = |g: &Group| crate::shared::types::Severity::ALL.iter().position(|s| Some(s.name()) == g.key.as_deref()).unwrap_or(99);
    let mut severity = by_finding(&records, &known, |f| f.severity.clone());
    severity.sort_by_key(severity_order);
    let mut by = BTreeMap::new();
    by.insert("repository", by_review(&records, &known, |r| vec![r.repository.clone()]));
    by.insert("stack", by_review(&records, &known, |r| if r.stacks.is_empty() { vec![None] } else { r.stacks.iter().cloned().map(Some).collect() }));
    by.insert("severity", severity);
    by.insert("tool", by_finding(&records, &known, |f| f.tool.clone()));
    by.insert("model", by_review(&records, &known, |r| vec![model_key(r)]));
    by.insert("instructions", by_review(&records, &known, |r| vec![r.instructions.clone()]));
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
        FindingRecord { id: id.into(), severity: severity.into(), tool: tool.into(), verdict: verdict.map(str::to_owned), probability: None, confidence: None, owasp: None, held_back: false, posted_by_hand: false, learning: None, withdrawn: false }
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
            head_sha: None,
            follow_up: None,
            posted_at: None,
            posted: None,
        }
    }

    fn marked(n: u128, f: &str, m: Mark) -> Feedback {
        Feedback { review_id: Uuid::from_u128(n), finding_id: f.into(), mark: m, marked_at: t("2026-12-20T00:00:00Z"), marked_by: None }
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
        let d = dashboard(&records, Facts { feedback: &feedback, reactions: &[], outcomes: &Outcomes::new() }, 7, now, true, false);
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
        let empty = dashboard(&[], Facts { feedback: &[], reactions: &[], outcomes: &Outcomes::new() }, 30, now, false, false);
        assert_eq!((empty.totals.reviews, empty.totals.cost_usd, empty.totals.median_secs, empty.reviews_available), (0, None, None, false));
        assert!(empty.by["repository"].is_empty() && empty.daily.len() == 30);
    }

    #[test]
    fn outcomes_and_reactions_are_counted_apart_from_marks_and_once_per_finding() {
        use super::super::outcomes::{FindingOutcome, Outcome};
        use crate::pipeline::record::EarlierRef;
        let now = t("2026-12-21T12:00:00Z");
        let records = vec![
            rec(1, "2026-12-21T10:00:00Z", "done", Some("complete"), Some("o/a"), Some(0.04), Some(30.0), vec![finding("f-1", "major", "review-changes", Some("confirmed")), finding("f-2", "minor", "review-changes", Some("rejected"))]),
            rec(2, "2026-12-21T11:00:00Z", "done", Some("complete"), Some("o/a"), Some(0.02), Some(30.0), vec![finding("f-1", "major", "review-changes", Some("confirmed"))]),
        ];
        let o = |n: u128, id: &str, outcome: Outcome, first: Option<EarlierRef>| ((Uuid::from_u128(n), id.to_string()), FindingOutcome { finding_id: id.into(), outcome, why: String::new(), told_by: None, dismissed: None, held_back: false, first });
        let outcomes: Outcomes = [
            o(1, "f-1", Outcome::Addressed, None),
            o(1, "f-2", Outcome::LeftAsIs, None),
            // Found again by review 2: the first one's, not counted twice.
            o(2, "f-1", Outcome::Addressed, Some(EarlierRef { review_id: Uuid::from_u128(1).to_string(), finding_id: "f-1".into() })),
        ]
        .into_iter()
        .collect();
        let at = t("2026-12-21T11:30:00Z");
        let reacted = vec![
            Reaction { review_id: Uuid::from_u128(1), finding_id: "f-1".into(), up: 2, down: 1, read_at: at },
            Reaction { review_id: Uuid::from_u128(1), finding_id: "f-2".into(), up: 0, down: 0, read_at: at },
        ];
        // Two reads of one finding: the newest wins, whatever the order.
        let older = Reaction { review_id: Uuid::from_u128(1), finding_id: "f-1".into(), up: 9, down: 9, read_at: t("2026-12-21T09:00:00Z") };
        let newer = Reaction { up: 2, down: 1, read_at: at, ..older.clone() };
        assert_eq!(reactions(&[newer.clone(), older.clone()])[&(Uuid::from_u128(1), "f-1".to_string())], (2, 1));
        assert_eq!(reactions(&[older, newer])[&(Uuid::from_u128(1), "f-1".to_string())], (2, 1));
        // A page mark that disagrees with the reactions: both kept, apart.
        let feedback = vec![marked(1, "f-1", Mark::Wrong)];
        let d = dashboard(&records, Facts { feedback: &feedback, reactions: &reacted, outcomes: &outcomes }, 7, now, true, false);
        let g = &d.totals;
        assert_eq!(g.outcomes, OutcomeCounts { addressed: 1, still_there: 0, left_as_is: 1, known: 2, ..OutcomeCounts::default() });
        assert_eq!((g.outcomes_by_verdict["confirmed"].addressed, g.outcomes_by_verdict["rejected"].left_as_is, g.outcomes_by_verdict["unsure"].known), (1, 1, 0));
        assert_eq!(g.reactions, ReactionCounts { read: 2, useful: 1, wrong: 0, even: 0, none: 1, up: 2, down: 1 });
        assert_eq!(g.feedback, MarkCounts { useful: 0, wrong: 1, marked: 1 });
        assert!((g.cost_per_addressed_usd.unwrap() - 0.06).abs() < 1e-12);
        // Every breakdown carries them; per severity, cost is not shared out.
        let sev = &d.by["severity"];
        assert_eq!(sev.iter().map(|g| (g.key.clone().unwrap(), g.outcomes.known)).collect::<Vec<_>>(), [("major".to_string(), 1), ("minor".to_string(), 1)]);
        assert!(sev.iter().all(|g| g.cost_per_addressed_usd.is_none()));
        assert_eq!(d.by["repository"][0].outcomes.addressed, 1);
    }

    /// A finding turned down and marked wrong is one finding, counted once
    /// in each of the two figures the page shows apart.
    #[test]
    fn a_dismissed_finding_marked_wrong_is_counted_as_both_and_once() {
        use super::super::outcomes::{FindingOutcome, Outcome};
        use crate::pipeline::record::EarlierRef;
        let all = || ["f-1", "f-2", "f-3", "f-4"].map(|id| finding(id, "major", "review-changes", Some("confirmed"))).to_vec();
        let records = vec![rec(1, "2026-12-21T10:00:00Z", "done", Some("complete"), Some("o/a"), None, None, all()), rec(2, "2026-12-21T11:00:00Z", "done", Some("complete"), Some("o/a"), None, None, all())];
        let o = |n: u128, id: &str, outcome, first| ((Uuid::from_u128(n), id.to_string()), FindingOutcome { finding_id: id.into(), outcome, why: String::new(), told_by: None, dismissed: None, held_back: false, first });
        let again = Some(EarlierRef { review_id: Uuid::from_u128(1).to_string(), finding_id: "f-1".into() });
        // Turned down and marked wrong; turned down, marked useful; turned
        // down, no mark; marked wrong only; and the first found again.
        let outcomes: Outcomes = [o(1, "f-1", Outcome::Dismissed, None), o(1, "f-2", Outcome::Dismissed, None), o(1, "f-3", Outcome::Dismissed, None), o(1, "f-4", Outcome::StillThere, None), o(2, "f-1", Outcome::Dismissed, again)].into_iter().collect();
        let feedback = [marked(1, "f-1", Mark::Wrong), marked(1, "f-2", Mark::Useful), marked(1, "f-4", Mark::Wrong), marked(2, "f-1", Mark::Wrong)];
        let d = dashboard(&records, Facts { feedback: &feedback, reactions: &[], outcomes: &outcomes }, 7, t("2026-12-21T12:00:00Z"), true, false);
        let got = &d.totals.outcomes;
        assert_eq!((got.dismissed, got.dismissed_marked_wrong, got.still_there, got.known), (3, 1, 1, 4));
        let confirmed = &d.totals.outcomes_by_verdict["confirmed"];
        assert_eq!((confirmed.dismissed, confirmed.dismissed_marked_wrong), (3, 1));
        assert_eq!(d.totals.feedback.wrong, 3);
    }

    /// One the model withdrew stays the one finding it is: in `withdrawn`
    /// beside the outcome it has, and the overlap with the dismissed is said.
    #[test]
    fn a_withdrawn_finding_stands_beside_the_dismissed_and_is_counted_once() {
        use super::super::outcomes::{FindingOutcome, Outcome};
        let mut all = ["f-1", "f-2", "f-3"].map(|id| finding(id, "major", "review-changes", Some("confirmed"))).to_vec();
        (all[0].withdrawn, all[1].withdrawn) = (true, true);
        let records = vec![rec(1, "2026-12-21T10:00:00Z", "done", Some("complete"), Some("o/a"), None, None, all)];
        let o = |id: &str, outcome| ((Uuid::from_u128(1), id.to_string()), FindingOutcome { finding_id: id.into(), outcome, why: String::new(), told_by: None, dismissed: None, held_back: false, first: None });
        // Withdrawn and dismissed; withdrawn only; dismissed only.
        let with: Outcomes = [o("f-1", Outcome::Dismissed), o("f-2", Outcome::StillThere), o("f-3", Outcome::Dismissed)].into_iter().collect();
        let d = dashboard(&records, Facts { feedback: &[], reactions: &[], outcomes: &with }, 7, t("2026-12-21T12:00:00Z"), true, false);
        let g = &d.totals;
        assert_eq!((g.findings, g.withdrawn, g.outcomes.dismissed, g.withdrawn_dismissed), (3, 2, 2, 1));
        assert_eq!((g.outcomes.still_there, g.outcomes.known, g.outcomes.unknown, g.feedback.wrong), (1, 3, 0, 0));
        assert_eq!((d.by["severity"][0].withdrawn, d.by["severity"][0].withdrawn_dismissed), (2, 1));
    }

    #[test]
    fn what_was_held_back_is_counted_apart_from_the_marks() {
        let mut held = finding("f-1", "minor", "review-changes", Some("confirmed"));
        held.held_back = true;
        let below = FindingRecord { id: "f-3".into(), ..held.clone() };
        held.learning = Some("l".into());
        let records = vec![rec(1, "2026-12-21T10:00:00Z", "done", Some("complete"), Some("o/a"), Some(0.02), Some(30.0), vec![held, below, finding("f-2", "major", "review-changes", Some("confirmed"))])];
        let feedback = vec![marked(1, "f-1", Mark::Wrong), marked(1, "f-3", Mark::Useful), marked(1, "f-2", Mark::Useful)];
        let d = dashboard(&records, Facts { feedback: &feedback, reactions: &[], outcomes: &Outcomes::new() }, 7, t("2026-12-21T12:00:00Z"), true, false);
        let g = &d.totals;
        assert_eq!((g.findings, g.verdicts.confirmed), (3, 3));
        assert_eq!(g.held_back, HeldBackCounts { findings: 2, dismissed: HeldFor { findings: 1, useful: 0, wrong: 1 }, below_severity: HeldFor { findings: 1, useful: 1, wrong: 0 } });
        assert_eq!(g.feedback, MarkCounts { useful: 1, wrong: 0, marked: 1 });
    }

    #[test]
    fn one_held_back_and_posted_by_hand_counts_as_posted() {
        use super::super::outcomes::{outcomes, pull_key, PullState};
        // As stored: both held back, a person posted f-1.
        let f = |id: &str| serde_json::json!({"id": id, "file": "a.ts", "line": 1, "severity": "minor", "title": "t", "comment": "c", "suggestion": null, "source": "review-changes", "check": null, "owasp": null, "cwe": null});
        let held = |id: &str, by_hand: bool| serde_json::json!({"finding_id": id, "reason": {"kind": "dismissed", "learning": "l"}, "posted_by_hand": by_hand});
        let review: crate::shared::types::Review = serde_json::from_value(serde_json::json!({
            "status": "complete", "scope": "x", "files_reviewed": ["a.ts"], "findings": [f("f-1"), f("f-2")], "skipped": [], "dropped": 0, "checked": true,
            "guidelines": {"source": "default", "stacks": [], "defaults": ["general"], "notice": null},
            "learnings": {"known": 1, "matches": [{"finding_id": "f-1", "learning": "l"}, {"finding_id": "f-2", "learning": "l"}]},
            "held_back": [held("f-1", true), held("f-2", false)],
        }))
        .unwrap();
        let at = t("2026-12-21T10:00:00Z");
        let row = crate::pipeline::record::Row { id: Uuid::from_u128(1), status: "done".into(), created_at: at, started_at: Some(at), finished_at: Some(at), source: "pull".into(), repository: Some("o/a".into()), pull_number: Some(3), trigger: "manual".into(), cost_usd: None, follows: None, head_sha: Some("h1".into()), posted_at: Some(at), posted_url: None };
        let records = vec![crate::pipeline::record::record(row, Some(&review), None, None)];
        let states = [(pull_key("o/a", 3), PullState { repository: "o/a".into(), number: 3, state: crate::shared::types::PullStatus::Merged, head_sha: Some("h1".into()), closed_at: Some(at), checked_at: at })].into_iter().collect();
        let feedback = ["f-1", "f-2"].map(|id| marked(1, id, Mark::Useful));
        let reacted = ["f-1", "f-2"].map(|id| Reaction { review_id: Uuid::from_u128(1), finding_id: id.into(), up: 1, down: 0, read_at: at });
        let d = dashboard(&records, Facts { feedback: &feedback, reactions: &reacted, outcomes: &outcomes(&records, &states) }, 7, t("2026-12-21T12:00:00Z"), true, false);
        let g = &d.totals;
        assert_eq!((g.feedback.clone(), g.reactions.useful, g.outcomes.left_as_is), (MarkCounts { useful: 1, wrong: 0, marked: 1 }, 1, 1));
        assert_eq!(g.held_back, HeldBackCounts { findings: 1, dismissed: HeldFor { findings: 1, useful: 1, wrong: 0 }, below_severity: HeldFor { findings: 0, useful: 0, wrong: 0 } });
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
