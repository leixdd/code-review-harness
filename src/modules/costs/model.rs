//! What things cost and how the month stands against the budget: calendar
//! months in UTC, the sums over the reviews' records, the budget's level,
//! the straight-line projection, when a crossing is published and when
//! automatic review is paused. Pure, so it is tested directly; the records
//! are the code reviewer's, handed over by the shell.
//!
//! The rules: a billed sum adds only what was billed (the chat model and
//! the decision model); a login's own reported figure is kept apart and is
//! never added to it; a review whose bill is not known is counted and said,
//! never added as 0.

use crate::pipeline::record::ReviewRecord;
use chrono::{DateTime, Datelike, NaiveDate, TimeZone, Utc};
use serde::Serialize;
use std::collections::BTreeMap;
use uuid::Uuid;

/// The largest monthly budget accepted, in US dollars.
pub const MAX_BUDGET_USD: f64 = 1_000_000.0;
/// The warning threshold when none is set, in percent of the budget.
pub const DEFAULT_WARN_AT: i32 = 80;
/// Months in `GET /api/costs/months`, the current one included.
pub const MONTHS: u32 = 12;
/// Reviews in a month's "most expensive" list.
pub const TOP: usize = 10;
/// No projection before this many whole days of the month have passed.
pub const NO_PROJECTION_DAYS: i64 = 3;
pub const PROJECTION_NOTE: &str = "A straight-line estimate: the spend so far divided by the share of the month gone, so a busy week early on raises it a lot. Not shown in the first 3 days.";
pub const REPORTED_NOTE: &str = "Reported by the tool, not a charge: the dollar figure Claude Code or OpenCode reported for runs on a subscription's login. Never in a billed sum.";

/// A calendar month in UTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Month {
    pub year: i32,
    /// 1-12.
    pub month: u32,
}

impl Month {
    pub fn of(t: DateTime<Utc>) -> Month {
        Month { year: t.year(), month: t.month() }
    }

    /// `2026-12`; years 2000-2100.
    pub fn parse(s: &str) -> Option<Month> {
        let (y, m) = s.trim().split_once('-')?;
        if y.len() != 4 || m.len() != 2 || !y.bytes().chain(m.bytes()).all(|b| b.is_ascii_digit()) {
            return None;
        }
        let (year, month) = (y.parse().ok()?, m.parse().ok()?);
        ((2000..=2100).contains(&year) && (1..=12).contains(&month)).then_some(Month { year, month })
    }

    pub fn name(self) -> String {
        format!("{:04}-{:02}", self.year, self.month)
    }

    /// `n` months earlier.
    pub fn back(self, n: u32) -> Month {
        let index = self.year * 12 + self.month as i32 - 1 - n as i32;
        Month { year: index.div_euclid(12), month: index.rem_euclid(12) as u32 + 1 }
    }

    pub fn next(self) -> Month {
        if self.month == 12 {
            Month { year: self.year + 1, month: 1 }
        } else {
            Month { year: self.year, month: self.month + 1 }
        }
    }

    /// Midnight UTC on the 1st.
    pub fn start(self) -> DateTime<Utc> {
        let day = NaiveDate::from_ymd_opt(self.year, self.month, 1).unwrap_or_default();
        Utc.from_utc_datetime(&day.and_hms_opt(0, 0, 0).unwrap_or_default())
    }

    /// Whether `t` falls in this month (UTC).
    pub fn holds(self, t: DateTime<Utc>) -> bool {
        Month::of(t) == self
    }
}

/// The month a `?month=` asks for: the current one when not given.
pub fn month_asked(given: Option<&str>, now: DateTime<Utc>) -> Result<Month, String> {
    match given.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(Month::of(now)),
        Some(text) => Month::parse(text).ok_or_else(|| format!("month must be YYYY-MM, 2000-01 to 2100-12 (\"{}\" is not).", text.chars().take(20).collect::<String>())),
    }
}

/// What a set of reviews cost.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Sums {
    /// Every finished review (done or failed).
    pub reviews: u32,
    /// Billed, chat and decision together, over the reviews whose bill is known.
    pub billed_usd: f64,
    pub chat_usd: f64,
    pub decision_usd: f64,
    /// Reviews whose bill is known (in the sums above).
    pub known: u32,
    /// Reviews whose bill is not known: not in the sums, never counted as 0.
    pub unknown: u32,
    /// Reviews on the API (billed per call).
    pub api: u32,
    /// Reviews whose chat calls ran on a login (Claude Code, OpenCode): no
    /// charge for them; their decision-model calls, if any, are billed.
    pub login: u32,
    /// What the tool reported for the login reviews: not a charge, never
    /// in `billed_usd`.
    pub reported_usd: f64,
    /// Login reviews with a reported figure.
    pub reported: u32,
}

impl Sums {
    pub fn add(&mut self, r: &ReviewRecord) {
        let c = &r.charges;
        self.reviews += 1;
        match c.billing.as_str() {
            "api" => self.api += 1,
            "login" => self.login += 1,
            _ => {}
        }
        if let Some(reported) = c.reported_usd {
            self.reported_usd += reported;
            self.reported += 1;
        }
        match (c.chat_usd, c.decision_usd) {
            (Some(chat), Some(decision)) => {
                self.known += 1;
                self.chat_usd += chat;
                self.decision_usd += decision;
                self.billed_usd += chat + decision;
            }
            _ => self.unknown += 1,
        }
    }
}

/// One repository's sums in a month.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RepositoryCosts {
    /// `owner/name`, a checkout's folder; `None` for pasted diffs.
    pub repository: Option<String>,
    #[serde(flatten)]
    pub sums: Sums,
}

/// One review's cost, for the most expensive list.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ReviewCost {
    pub id: Uuid,
    pub finished_at: Option<DateTime<Utc>>,
    pub status: String,
    pub repository: Option<String>,
    pub pull_number: Option<u64>,
    /// `manual` or `auto`.
    pub trigger: String,
    pub billing: String,
    pub billed_usd: f64,
    pub chat_usd: f64,
    pub decision_usd: f64,
    /// Not a charge.
    pub reported_usd: Option<f64>,
}

/// `GET /api/costs?month=`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MonthCosts {
    pub month: String,
    pub timezone: &'static str,
    /// False with the code reviewer off: there are no reviews.
    pub reviews_available: bool,
    /// More reviews than are read at once: only the newest are counted.
    pub truncated: bool,
    pub totals: Sums,
    /// Most billed first; ties by name.
    pub by_repository: Vec<RepositoryCosts>,
    /// The most billed reviews of the month (billed above 0), most first.
    pub top: Vec<ReviewCost>,
    pub reported_note: &'static str,
}

/// The month's costs from the records (others' months are left out).
pub fn month_costs(records: &[ReviewRecord], month: Month, reviews_available: bool, truncated: bool) -> MonthCosts {
    let mut totals = Sums::default();
    let mut by: BTreeMap<Option<String>, Sums> = BTreeMap::new();
    let mut top = Vec::new();
    for r in records.iter().filter(|r| r.finished_at.is_some_and(|t| month.holds(t))) {
        totals.add(r);
        by.entry(r.repository.clone()).or_default().add(r);
        if let (Some(billed), Some(chat), Some(decision)) = (r.charges.billed_usd(), r.charges.chat_usd, r.charges.decision_usd) {
            if billed > 0.0 {
                top.push(ReviewCost {
                    id: r.id,
                    finished_at: r.finished_at,
                    status: r.status.clone(),
                    repository: r.repository.clone(),
                    pull_number: r.pull_number,
                    trigger: r.trigger.clone(),
                    billing: r.charges.billing.clone(),
                    billed_usd: billed,
                    chat_usd: chat,
                    decision_usd: decision,
                    reported_usd: r.charges.reported_usd,
                });
            }
        }
    }
    top.sort_by(|a, b| b.billed_usd.total_cmp(&a.billed_usd).then(a.id.cmp(&b.id)));
    top.truncate(TOP);
    let mut by_repository: Vec<RepositoryCosts> = by.into_iter().map(|(repository, sums)| RepositoryCosts { repository, sums }).collect();
    by_repository.sort_by(|a, b| b.sums.billed_usd.total_cmp(&a.sums.billed_usd).then_with(|| a.repository.cmp(&b.repository)));
    MonthCosts { month: month.name(), timezone: "UTC", reviews_available, truncated, totals, by_repository, top, reported_note: REPORTED_NOTE }
}

/// One month in `GET /api/costs/months`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MonthRow {
    pub month: String,
    #[serde(flatten)]
    pub sums: Sums,
}

/// The last `MONTHS` months, oldest first, the current one last.
pub fn months(records: &[ReviewRecord], now: DateTime<Utc>) -> Vec<MonthRow> {
    let current = Month::of(now);
    let list: Vec<Month> = (0..MONTHS).rev().map(|n| current.back(n)).collect();
    let mut sums: BTreeMap<Month, Sums> = list.iter().map(|m| (*m, Sums::default())).collect();
    for r in records {
        if let Some(s) = r.finished_at.and_then(|t| sums.get_mut(&Month::of(t))) {
            s.add(r);
        }
    }
    list.into_iter().map(|m| MonthRow { month: m.name(), sums: sums.remove(&m).unwrap_or_default() }).collect()
}

/// What happens over the budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OnExceed {
    /// Warn; reviews go on (the default).
    Warn,
    /// Automatic reviews and follow-ups are not queued while over; manual
    /// reviews still run.
    PauseAuto,
}

impl OnExceed {
    pub fn parse(s: &str) -> Option<OnExceed> {
        match s {
            "warn" => Some(OnExceed::Warn),
            "pause_auto" => Some(OnExceed::PauseAuto),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            OnExceed::Warn => "warn",
            OnExceed::PauseAuto => "pause_auto",
        }
    }
}

/// The budget's settings, as stored.
#[derive(Debug, Clone, PartialEq)]
pub struct Budget {
    /// US dollars a month; `None`: no budget.
    pub monthly_usd: Option<f64>,
    pub warn_at_percent: i32,
    pub on_exceed: OnExceed,
}

impl Default for Budget {
    fn default() -> Budget {
        Budget { monthly_usd: None, warn_at_percent: DEFAULT_WARN_AT, on_exceed: OnExceed::Warn }
    }
}

/// How the month stands against the budget, lowest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    /// No budget set.
    None,
    Ok,
    /// At or above the warning threshold.
    Warning,
    /// At or above the budget.
    Over,
}

impl Level {
    pub fn name(self) -> &'static str {
        match self {
            Level::None => "none",
            Level::Ok => "ok",
            Level::Warning => "warning",
            Level::Over => "over",
        }
    }

    pub fn parse(s: &str) -> Option<Level> {
        match s {
            "none" => Some(Level::None),
            "ok" => Some(Level::Ok),
            "warning" => Some(Level::Warning),
            "over" => Some(Level::Over),
            _ => None,
        }
    }
}

/// The level of `spent` against the budget and the share used.
pub fn level(budget: &Budget, spent: f64) -> (Level, Option<f64>) {
    let Some(b) = budget.monthly_usd.filter(|b| *b > 0.0) else { return (Level::None, None) };
    // Compared without division so 80% of a round budget is 80%.
    let at = |percent: f64| spent * 100.0 >= b * percent - 1e-9;
    let level = if at(100.0) {
        Level::Over
    } else if at(budget.warn_at_percent as f64) {
        Level::Warning
    } else {
        Level::Ok
    };
    (level, Some(spent / b * 100.0))
}

/// The month's spend projected to its end on a straight line: the spend
/// so far divided by the share of the month gone. `None` in the first
/// `NO_PROJECTION_DAYS` days, and for a month that is not the current one.
pub fn projection(spent: f64, month: Month, now: DateTime<Utc>) -> Option<f64> {
    if !month.holds(now) {
        return None;
    }
    let (start, end) = (month.start(), month.next().start());
    let gone = (now - start).num_seconds() as f64;
    if gone < (NO_PROJECTION_DAYS * 86_400) as f64 {
        return None;
    }
    let whole = (end - start).num_seconds() as f64;
    Some(spent * whole / gone)
}

/// What to do about the level now, given the highest level already
/// published this month: the level to publish (a crossing upward into
/// warning or over, once), and the level to store. A new month starts
/// from nothing published; a level that went down (the budget raised) is
/// stored, so crossing again later is published again.
pub fn crossing(stored: Option<(&str, Level)>, month: Month, now: Level) -> (Option<Level>, Level) {
    let before = match stored {
        Some((m, l)) if m == month.name() => l,
        _ => Level::Ok,
    };
    let publish = (now > before && now >= Level::Warning).then_some(now);
    (publish, now)
}

/// Why automatic review is paused, as a sentence; `None`: it is not.
pub fn pause_reason(budget: &Budget, month: Month, spent: f64) -> Option<String> {
    if budget.on_exceed != OnExceed::PauseAuto {
        return None;
    }
    let (level, _) = level(budget, spent);
    (level == Level::Over).then(|| {
        format!(
            "Automatic review is paused: {} spent in {} (UTC) is over the monthly budget of {}. Pull requests opened meanwhile are reviewed once the budget allows (raise it, or wait for next month). Manual reviews still run.",
            usd(spent),
            month.name(),
            usd(budget.monthly_usd.unwrap_or(0.0))
        )
    })
}

/// `$1.23`; small amounts with four places.
pub fn usd(v: f64) -> String {
    if v != 0.0 && v.abs() < 0.1 {
        format!("${v:.4}")
    } else {
        format!("${v:.2}")
    }
}

/// `GET /api/costs/budget`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BudgetJson {
    /// `null`: no budget.
    pub budget_usd: Option<f64>,
    pub warn_at_percent: i32,
    pub on_exceed: &'static str,
    /// The current month, UTC.
    pub month: String,
    pub timezone: &'static str,
    /// Billed this month, over the reviews whose bill is known.
    pub spent_usd: f64,
    /// Reviews this month whose bill is not known: not in `spent_usd`.
    pub unknown_reviews: u32,
    /// `null` without a budget.
    pub percent_used: Option<f64>,
    /// `null` without a budget; negative when over.
    pub remaining_usd: Option<f64>,
    /// `none` (no budget), `ok`, `warning`, `over`.
    pub state: Level,
    /// `null` in the first 3 days of the month.
    pub projection_usd: Option<f64>,
    pub projection_note: &'static str,
    /// Whether automatic review is paused now, and why.
    pub auto_paused: bool,
    pub paused_reason: Option<String>,
    pub reviews_available: bool,
    pub truncated: bool,
}

pub fn budget_json(budget: &Budget, now: DateTime<Utc>, spent: &Sums, reviews_available: bool, truncated: bool) -> BudgetJson {
    let month = Month::of(now);
    let (state, percent_used) = level(budget, spent.billed_usd);
    let paused_reason = pause_reason(budget, month, spent.billed_usd);
    BudgetJson {
        budget_usd: budget.monthly_usd,
        warn_at_percent: budget.warn_at_percent,
        on_exceed: budget.on_exceed.name(),
        month: month.name(),
        timezone: "UTC",
        spent_usd: spent.billed_usd,
        unknown_reviews: spent.unknown,
        percent_used,
        remaining_usd: budget.monthly_usd.map(|b| b - spent.billed_usd),
        state,
        projection_usd: projection(spent.billed_usd, month, now),
        projection_note: PROJECTION_NOTE,
        auto_paused: paused_reason.is_some(),
        paused_reason,
        reviews_available,
        truncated,
    }
}

/// `PUT /api/costs/budget`: the keys given change, the others stay.
/// `budget_usd: null` removes the budget.
pub fn apply_update(current: &Budget, body: &serde_json::Value) -> Result<Budget, String> {
    let serde_json::Value::Object(map) = body else { return Err("Send a JSON object: {budget_usd?, warn_at_percent?, on_exceed?}.".into()) };
    if map.is_empty() {
        return Err("Say what to change: budget_usd (a number or null), warn_at_percent (1 to 99), on_exceed (\"warn\" or \"pause_auto\").".into());
    }
    let mut next = current.clone();
    for (key, value) in map {
        match key.as_str() {
            "budget_usd" => {
                next.monthly_usd = match value {
                    serde_json::Value::Null => None,
                    v => match v.as_f64() {
                        Some(n) if n.is_finite() && n > 0.0 && n <= MAX_BUDGET_USD => Some((n * 100.0).round() / 100.0),
                        _ => return Err(format!("budget_usd must be a number above 0 and at most {MAX_BUDGET_USD:.0} (US dollars a month), or null for no budget.")),
                    },
                };
                if next.monthly_usd == Some(0.0) {
                    return Err("budget_usd must be at least $0.01, or null for no budget.".into());
                }
            }
            "warn_at_percent" => match value.as_i64() {
                Some(n) if (1..=99).contains(&n) => next.warn_at_percent = n as i32,
                _ => return Err("warn_at_percent must be a whole number from 1 to 99.".into()),
            },
            "on_exceed" => match value.as_str().and_then(OnExceed::parse) {
                Some(o) => next.on_exceed = o,
                None => return Err("on_exceed must be \"warn\" or \"pause_auto\".".into()),
            },
            other => return Err(format!("Unknown key \"{}\": budget_usd, warn_at_percent and on_exceed can be set.", other.chars().take(40).collect::<String>())),
        }
    }
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::record::{record, Charges, Row};
    use serde_json::json;

    fn t(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    fn rec(n: u128, at: &str, repo: Option<&str>, charges: Charges) -> ReviewRecord {
        let row = Row { id: Uuid::from_u128(n), status: "done".into(), created_at: t(at), started_at: Some(t(at)), finished_at: Some(t(at)), source: "pull".into(), repository: repo.map(str::to_owned), pull_number: Some(1), trigger: "auto".into(), cost_usd: None };
        let mut r = record(row, None, None, None);
        r.charges = charges;
        r
    }

    fn api(chat: f64, decision: f64) -> Charges {
        Charges { billing: "api".into(), chat_usd: Some(chat), decision_usd: Some(decision), reported_usd: None }
    }

    fn login(decision: Option<f64>, reported: Option<f64>) -> Charges {
        Charges { billing: "login".into(), chat_usd: Some(0.0), decision_usd: decision, reported_usd: reported }
    }

    fn unknown() -> Charges {
        Charges { billing: "unknown".into(), chat_usd: None, decision_usd: None, reported_usd: None }
    }

    #[test]
    fn months_are_parsed_and_counted_in_utc() {
        assert_eq!(Month::parse("2026-12"), Some(Month { year: 2026, month: 12 }));
        for bad in ["2026-13", "2026-1", "26-12", "2026/12", "1999-12", "x"] {
            assert_eq!(Month::parse(bad), None, "{bad}");
        }
        let jan = Month { year: 2027, month: 1 };
        assert_eq!((jan.back(1).name(), jan.back(13).name(), Month { year: 2026, month: 12 }.next().name()), ("2026-12".into(), "2025-12".into(), "2027-01".into()));
        assert_eq!(jan.start(), t("2027-01-01T00:00:00Z"));
        // 23:30 on the 31st in UTC-1 is January in UTC.
        assert!(jan.holds(t("2026-12-31T23:30:00-01:00")));
        assert!(month_asked(Some("2026-02"), Utc::now()).is_ok() && month_asked(Some("nope"), Utc::now()).is_err());
        assert_eq!(month_asked(None, t("2026-12-21T10:00:00Z")).unwrap().name(), "2026-12");
    }

    #[test]
    fn billed_sums_leave_out_unknown_and_reported_figures() {
        let records = vec![
            rec(1, "2026-12-01T10:00:00Z", Some("o/a"), api(0.30, 0.02)),
            rec(2, "2026-12-02T10:00:00Z", Some("o/a"), login(Some(0.01), Some(0.80))),
            rec(3, "2026-12-03T10:00:00Z", Some("o/b"), unknown()),
            rec(4, "2026-12-04T10:00:00Z", None, api(0.05, 0.0)),
            rec(5, "2026-11-30T23:59:59Z", Some("o/a"), api(9.0, 0.0)),
            rec(6, "2026-12-05T10:00:00Z", Some("o/b"), login(None, Some(0.5))),
        ];
        let m = month_costs(&records, Month { year: 2026, month: 12 }, true, false);
        let s = &m.totals;
        assert_eq!((s.reviews, s.known, s.unknown, s.api, s.login, s.reported), (5, 3, 2, 2, 2, 2));
        assert!((s.billed_usd - 0.38).abs() < 1e-9 && (s.chat_usd - 0.35).abs() < 1e-9 && (s.decision_usd - 0.03).abs() < 1e-9, "{s:?}");
        // The tool's figure is apart, never in the bill.
        assert!((s.reported_usd - 1.30).abs() < 1e-9);
        assert_eq!(m.by_repository.iter().map(|r| r.repository.as_deref()).collect::<Vec<_>>(), [Some("o/a"), None, Some("o/b")]);
        let b = &m.by_repository[2].sums;
        assert_eq!((b.reviews, b.unknown, b.billed_usd), (2, 2, 0.0));
        // The most billed first; a review with no known bill or nothing billed is not listed.
        assert_eq!(m.top.iter().map(|r| r.id.as_u128()).collect::<Vec<_>>(), [1, 4, 2]);
        let text = serde_json::to_value(&m).unwrap();
        assert!((text["by_repository"][0]["billed_usd"].as_f64().unwrap() - 0.33).abs() < 1e-9);
    }

    #[test]
    fn twelve_months_end_with_the_current_one() {
        let records = vec![rec(1, "2026-01-15T00:00:00Z", None, api(1.0, 0.0)), rec(2, "2025-12-31T23:00:00Z", None, api(5.0, 0.0)), rec(3, "2026-12-01T00:00:00Z", None, unknown())];
        let rows = months(&records, t("2026-12-21T00:00:00Z"));
        assert_eq!((rows.len(), rows[0].month.as_str(), rows[11].month.as_str()), (12, "2026-01", "2026-12"));
        assert_eq!((rows[0].sums.billed_usd, rows[11].sums.unknown, rows[5].sums.reviews), (1.0, 1, 0));
    }

    #[test]
    fn the_level_follows_the_threshold_and_the_budget() {
        let mut b = Budget { monthly_usd: Some(10.0), ..Budget::default() };
        assert_eq!(level(&b, 7.99).0, Level::Ok);
        assert_eq!(level(&b, 8.0), (Level::Warning, Some(80.0)));
        assert_eq!(level(&b, 10.0).0, Level::Over);
        b.warn_at_percent = 50;
        assert_eq!(level(&b, 5.0).0, Level::Warning);
        assert_eq!(level(&Budget::default(), 100.0), (Level::None, None));
    }

    #[test]
    fn the_projection_is_a_straight_line_and_none_early_on() {
        let dec = Month { year: 2026, month: 12 };
        assert_eq!(projection(1.0, dec, t("2026-12-03T23:59:00Z")), None);
        // 31 days; 4 gone: 1.0 * 31 / 4.
        assert!((projection(1.0, dec, t("2026-12-05T00:00:00Z")).unwrap() - 7.75).abs() < 1e-9);
        assert_eq!(projection(1.0, dec, t("2027-01-10T00:00:00Z")), None);
    }

    #[test]
    fn each_crossing_is_published_once() {
        let dec = Month { year: 2026, month: 12 };
        // Nothing stored: warning is published, then not again.
        assert_eq!(crossing(None, dec, Level::Warning), (Some(Level::Warning), Level::Warning));
        assert_eq!(crossing(Some(("2026-12", Level::Warning)), dec, Level::Warning).0, None);
        // Warning to over: published; ok after a raised budget: stored, not published.
        assert_eq!(crossing(Some(("2026-12", Level::Warning)), dec, Level::Over).0, Some(Level::Over));
        assert_eq!(crossing(Some(("2026-12", Level::Over)), dec, Level::Ok), (None, Level::Ok));
        // Crossing again after that: published again.
        assert_eq!(crossing(Some(("2026-12", Level::Ok)), dec, Level::Warning).0, Some(Level::Warning));
        // Last month's over does not stop this month's warning.
        assert_eq!(crossing(Some(("2026-11", Level::Over)), dec, Level::Warning).0, Some(Level::Warning));
        assert_eq!(crossing(None, dec, Level::Ok).0, None);
        assert_eq!(crossing(None, dec, Level::None).0, None);
    }

    #[test]
    fn automatic_review_pauses_only_over_the_budget_with_pause_auto() {
        let dec = Month { year: 2026, month: 12 };
        let mut b = Budget { monthly_usd: Some(1.0), ..Budget::default() };
        assert_eq!(pause_reason(&b, dec, 5.0), None);
        b.on_exceed = OnExceed::PauseAuto;
        assert_eq!(pause_reason(&b, dec, 0.99), None);
        let why = pause_reason(&b, dec, 1.0).unwrap();
        assert!(why.contains("$1.00 spent in 2026-12") && why.contains("Manual reviews still run"), "{why}");
        assert_eq!(pause_reason(&Budget { monthly_usd: None, ..b }, dec, 5.0), None);
    }

    #[test]
    fn an_update_changes_only_what_is_given_and_checks_it() {
        let b = Budget::default();
        let next = apply_update(&b, &json!({"budget_usd": 25.456, "on_exceed": "pause_auto"})).unwrap();
        assert_eq!((next.monthly_usd, next.warn_at_percent, next.on_exceed), (Some(25.46), 80, OnExceed::PauseAuto));
        assert_eq!(apply_update(&next, &json!({"budget_usd": null})).unwrap().monthly_usd, None);
        assert_eq!(apply_update(&next, &json!({"warn_at_percent": 90})).unwrap().warn_at_percent, 90);
        for bad in [json!({}), json!([]), json!({"budget_usd": -1}), json!({"budget_usd": 0}), json!({"budget_usd": 0.001}), json!({"budget_usd": "5"}), json!({"budget_usd": 2e6}), json!({"warn_at_percent": 100}), json!({"warn_at_percent": 80.5}), json!({"on_exceed": "stop"}), json!({"limit": 1})] {
            assert!(apply_update(&b, &bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_budget_answer_says_paused_and_projection() {
        let b = Budget { monthly_usd: Some(1.0), warn_at_percent: 80, on_exceed: OnExceed::PauseAuto };
        let spent = Sums { billed_usd: 1.5, known: 2, unknown: 1, reviews: 3, ..Sums::default() };
        let j = budget_json(&b, t("2026-12-21T00:00:00Z"), &spent, true, false);
        assert_eq!((j.state, j.auto_paused, j.unknown_reviews, j.remaining_usd), (Level::Over, true, 1, Some(-0.5)));
        assert!(j.projection_usd.unwrap() > 1.5);
        let j = budget_json(&Budget::default(), t("2026-12-02T00:00:00Z"), &spent, true, false);
        assert_eq!((j.state, j.percent_used, j.projection_usd, j.auto_paused), (Level::None, None, None, false));
    }
}
