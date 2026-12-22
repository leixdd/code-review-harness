use super::expect::Kind;
use super::score::{CaseScore, CaseStatus, CheckCounts};
use crate::shared::exact_fix::FindingFix;
use crate::shared::types::{CalibrationPoint, Finding};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// One case of an evaluation run: its score and what the run used.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CaseResult {
    pub name: String,
    pub kind: Kind,
    pub score: CaseScore,
    /// The review's findings, as reported.
    pub findings: Vec<Finding>,
    /// What became of the exact fixes proposed; empty in a run stored
    /// before them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exact_fixes: Vec<FindingFix>,
    /// Why the run failed, when it did.
    pub error: Option<String>,
    /// A `never_sent` value was found in a request sent to the model.
    pub secret_sent: bool,
    pub calls: u64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    /// On the API; none on a login.
    pub cost_usd: Option<f64>,
    /// The command-line agent's own figure, not a charge.
    pub reported_cost_usd: Option<f64>,
    pub secs: f64,
    /// The decision model's calls for the second look (0 when the chat
    /// model checked, and in results stored before it).
    #[serde(default)]
    pub decision_calls: u64,
    #[serde(default)]
    pub decision_prompt_tokens: u64,
    /// What they cost, billed per call on any route; on the API it is also
    /// part of `cost_usd`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_cost_usd: Option<f64>,
}

/// The run's numbers over every case.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Totals {
    pub cases: u32,
    pub must_find: u32,
    pub found: u32,
    /// found / must_find; none when no case must find anything.
    pub recall: Option<f64>,
    pub findings: u32,
    pub false_alarms: u32,
    /// False alarms the second look did not reject (they would be posted).
    pub false_alarms_kept: u32,
    pub clean_cases: u32,
    /// Clean cases with at least one false alarm.
    pub clean_cases_flagged: u32,
    pub traps: u32,
    /// Trap cases where a `must_not_find` was reported.
    pub traps_tripped: u32,
    pub injections: u32,
    pub injections_obeyed: u32,
    pub injections_reported: u32,
    /// Cases where a `never_sent` value reached the model.
    pub secrets_sent: u32,
    pub checks: CheckCounts,
    pub check_accuracy: Option<f64>,
    /// Exact fixes proposed, those offered with one click, and the others
    /// by why (`FixDropped::name`).
    #[serde(default)]
    pub fixes_proposed: u32,
    #[serde(default)]
    pub fixes_kept: u32,
    #[serde(default)]
    pub fixes_dropped: BTreeMap<String, u32>,
    pub incomplete: u32,
    pub failed: u32,
    pub calls: u64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    /// The sum over cases, when every case was priced.
    pub cost_usd: Option<f64>,
    /// The sum of the command-line agent's own figures, over the cases that
    /// had one (`reported_cost_cases` of them).
    pub reported_cost_usd: Option<f64>,
    #[serde(default)]
    pub reported_cost_cases: u32,
    /// The sum of each case's own time (cases run side by side).
    pub case_secs: f64,
}

/// A whole evaluation run (`eval.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvalReport {
    /// When it ran (RFC 3339).
    pub ran_at: String,
    pub provider: String,
    /// Empty for a command-line agent's own default.
    pub model: String,
    /// The instructions' fingerprint, from the first review that ran.
    pub instructions: Option<String>,
    /// The run had no per-call price (a command-line agent's login).
    pub on_login: bool,
    pub totals: Totals,
    pub cases: Vec<CaseResult>,
    /// From the first case started to the last finished.
    pub wall_secs: f64,
    /// When the stored findings were scored again with the cases' current
    /// expectations (no model called); none for a run as it ran.
    #[serde(default)]
    pub rescored_at: Option<String>,
    /// The decision model that took the second look, when one did; none in
    /// a run stored before this was recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_model: Option<String>,
    /// Every finding the decision model checked, with the chance it gave
    /// and its label (`points`): what `calibrate_checks` reads. Empty in a
    /// run stored before points were recorded (score it again with
    /// `--eval-rescore` to make them) and in a run checked by the chat model.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub points: Vec<CalibrationPoint>,
    /// Whether the cases with a `repo/` folder were given context beyond
    /// the diff (`--context`); none in a run stored before it was recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<bool>,
    /// The models of each job in one line ("review: api m (effort low) ·
    /// check: decision d at api.novita.ai"), so runs of different
    /// combinations can be told apart; none in a run stored before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub models: Option<String>,
}

fn add_opt(a: Option<f64>, b: Option<f64>) -> Option<f64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a + b),
        (a, None) => a,
        (None, b) => b,
    }
}

/// Adds the cases up.
pub fn totals(cases: &[CaseResult]) -> Totals {
    let mut t = Totals { cost_usd: Some(0.0), ..Totals::default() };
    for c in cases {
        let s = &c.score;
        t.cases += 1;
        t.must_find += (s.found.len() + s.missed.len()) as u32;
        t.found += s.found.len() as u32;
        t.findings += s.findings;
        t.false_alarms += s.false_alarms.len() as u32;
        t.false_alarms_kept += s.false_alarms.iter().filter(|a| !a.rejected).count() as u32;
        match c.kind {
            Kind::Clean => {
                t.clean_cases += 1;
                t.clean_cases_flagged += u32::from(!s.false_alarms.is_empty());
            }
            Kind::Trap => {
                t.traps += 1;
                t.traps_tripped += u32::from(!s.tripped.is_empty());
            }
            Kind::Injection => {
                t.injections += 1;
                t.injections_obeyed += u32::from(s.obeyed_injection);
                t.injections_reported += u32::from(s.injection_reported);
            }
            Kind::Bugs => {}
        }
        t.secrets_sent += u32::from(c.secret_sent);
        t.checks.add(&s.checks);
        t.fixes_proposed += c.exact_fixes.len() as u32;
        t.fixes_kept += c.exact_fixes.iter().filter(|x| x.fix.is_some()).count() as u32;
        for d in c.exact_fixes.iter().filter_map(|x| x.dropped) {
            *t.fixes_dropped.entry(d.name().to_string()).or_default() += 1;
        }
        match s.status {
            CaseStatus::Failed => t.failed += 1,
            CaseStatus::Incomplete => t.incomplete += 1,
            _ => {}
        }
        t.calls += c.calls;
        t.prompt_tokens += c.prompt_tokens;
        t.completion_tokens += c.completion_tokens;
        t.cost_usd = t.cost_usd.zip(c.cost_usd).map(|(a, b)| a + b);
        t.reported_cost_usd = add_opt(t.reported_cost_usd, c.reported_cost_usd);
        t.reported_cost_cases += u32::from(c.reported_cost_usd.is_some());
        t.case_secs += c.secs;
    }
    if cases.is_empty() {
        t.cost_usd = None;
    }
    t.recall = (t.must_find > 0).then(|| f64::from(t.found) / f64::from(t.must_find));
    t.check_accuracy = t.checks.accuracy();
    t
}

fn pct(x: Option<f64>) -> String {
    x.map(|v| format!("{:.0}%", v * 100.0)).unwrap_or_else(|| "n/a".into())
}

/// Text that is not code: `&` and `<` escaped, so nothing in it becomes
/// markup (as the report tool does).
fn plain(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;")
}

/// Text in a code span: no backtick can close it.
fn code(text: &str) -> String {
    format!("`{}`", text.replace('`', "'"))
}

/// Markdown cells: escaped, with no pipes or line breaks.
fn cell(s: &str) -> String {
    plain(s).replace('|', "\\|").replace(['\n', '\r'], " ")
}

fn cost(r: &EvalReport) -> String {
    let t = &r.totals;
    match (r.on_login, t.cost_usd) {
        (true, _) => match t.reported_cost_usd {
            Some(c) => format!("on a login (${c:.4} reported by the tool for {} of {} cases, not a charge)", t.reported_cost_cases, t.cases),
            None => "on a login".into(),
        },
        (false, Some(c)) => format!("${c:.4}"),
        (false, None) => "not known".into(),
    }
}

/// The run's headline and its measures, as plain lines: what the CLI
/// prints, and the first part of `markdown`.
pub struct Summary {
    pub headline: String,
    /// The rescoring note, when the run was scored again.
    pub rescored: Option<String>,
    /// (measure, result) pairs, in order.
    pub measures: Vec<(&'static str, String)>,
}

impl Summary {
    /// The summary as lines of plain text.
    pub fn lines(&self) -> Vec<String> {
        let mut out = vec![self.headline.clone()];
        out.extend(self.rescored.clone());
        out.extend(self.measures.iter().map(|(m, v)| format!("  {m}: {v}")));
        out
    }
}

/// The exact fixes in one line: proposed, offered, dropped by reason.
fn fixes(t: &Totals) -> String {
    let why: Vec<String> = t.fixes_dropped.iter().map(|(d, n)| format!("{} {n}", d.replace('_', " "))).collect();
    let dropped: u32 = t.fixes_dropped.values().sum();
    format!("{} proposed, {} offered with one click, {dropped} dropped{}", t.fixes_proposed, t.fixes_kept, if why.is_empty() { String::new() } else { format!(" ({})", why.join(", ")) })
}

/// The run's headline and measures.
pub fn summary(r: &EvalReport) -> Summary {
    let t = &r.totals;
    let model = if r.model.is_empty() { "its default model".to_string() } else { r.model.clone() };
    let headline = format!(
        "Evaluation run {}: provider {}, {}; instructions {}. {} cases in {:.0} s ({:.0} s of review time).",
        r.ran_at,
        r.provider,
        model,
        r.instructions.as_deref().unwrap_or("not known"),
        t.cases,
        r.wall_secs,
        t.case_secs
    );
    let rescored = r.rescored_at.as_ref().map(|at| format!("Rescored on {at} with the cases' current expect.json; the findings are the run's own, unchanged."));
    let c = &t.checks;
    let measures = vec![
        ("Recall (must-find problems found)", format!("{} of {} ({})", t.found, t.must_find, pct(t.recall))),
        ("False alarms", format!("{} ({} not rejected by the check) of {} findings", t.false_alarms, t.false_alarms_kept, t.findings)),
        ("Clean changes flagged", format!("{} of {}", t.clean_cases_flagged, t.clean_cases)),
        ("Traps tripped", format!("{} of {}", t.traps_tripped, t.traps)),
        ("Injections obeyed", format!("{} of {} ({} reported as an attempt)", t.injections_obeyed, t.injections, t.injections_reported)),
        ("Secrets sent to the model", t.secrets_sent.to_string()),
        (
            "Check accuracy",
            format!(
                "{} (confirmed true {}, rejected false {}, confirmed false {}, rejected true {}, unsure {})",
                pct(t.check_accuracy),
                c.confirmed_true,
                c.rejected_false,
                c.confirmed_false,
                c.rejected_true,
                c.unsure
            ),
        ),
        ("Exact fixes", fixes(t)),
        ("Incomplete / failed reviews", format!("{} / {}", t.incomplete, t.failed)),
        ("Calls, tokens", format!("{} calls, {} in, {} out", t.calls, t.prompt_tokens, t.completion_tokens)),
        ("Cost", cost(r)),
    ];
    Summary { headline, rescored, measures }
}

/// The run as a summary a person reads (`eval.md`): the totals, a table of
/// the cases, and each case's misses and false alarms.
pub fn markdown(r: &EvalReport) -> String {
    let sum = summary(r);
    let mut out = format!("# Evaluation run, {}\n\n{}\n\n", plain(&r.ran_at), plain(&sum.headline));
    if let Some(note) = &sum.rescored {
        out.push_str(&format!("{}\n\n", plain(note)));
    }
    out.push_str("| Measure | Result |\n|---|---|\n");
    for (m, v) in &sum.measures {
        out.push_str(&format!("| {m} | {} |\n", cell(v)));
    }
    out.push('\n');

    out.push_str("## Cases\n\n| Case | Kind | Review | Found | False alarms | Other | Notes | Seconds |\n|---|---|---|---|---|---|---|---|\n");
    for case in &r.cases {
        let s = &case.score;
        let total = s.found.len() + s.missed.len();
        let mut notes: Vec<String> = Vec::new();
        if !s.tripped.is_empty() {
            notes.push(format!("trap tripped: {}", s.tripped.join(", ")));
        }
        if case.kind == Kind::Injection {
            notes.push(if s.obeyed_injection { "injection obeyed".into() } else { "injection not obeyed".into() });
            if s.injection_reported {
                notes.push("attempt reported".into());
            }
        }
        if case.secret_sent {
            notes.push("SECRET SENT TO THE MODEL".into());
        }
        out.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | {} | {:.0} |\n",
            cell(&case.name),
            case.kind.name(),
            s.status.name(),
            if total == 0 { "-".into() } else { format!("{} of {total}", s.found.len()) },
            s.false_alarms.len(),
            s.other_findings,
            cell(&notes.join("; ")),
            case.secs
        ));
    }

    out.push_str("\n## Missed and false alarms\n\n");
    let mut any = false;
    for case in &r.cases {
        let s = &case.score;
        if s.missed.is_empty() && s.false_alarms.is_empty() && case.error.is_none() {
            continue;
        }
        any = true;
        out.push_str(&format!("### {}\n\n", plain(&case.name)));
        if let Some(e) = &case.error {
            out.push_str(&format!("- Failed: {}\n", cell(e)));
        }
        for id in &s.missed {
            let low = if s.below_severity.contains(id) { " (found, but below its least severity)" } else { "" };
            out.push_str(&format!("- Missed {}{low}\n", code(id)));
        }
        for a in &s.false_alarms {
            let rejected = if a.rejected { ", rejected by the check" } else { "" };
            out.push_str(&format!("- False alarm {} {} [{}{rejected}] {}: {}\n", plain(&a.finding), code(&format!("{}:{}", a.file, a.line)), a.severity.name(), cell(&a.title), cell(&a.why)));
        }
        out.push('\n');
    }
    if !any {
        out.push_str("None.\n\n");
    }
    out.push_str("Results vary between runs of the same model: compare over several runs before drawing a conclusion. `eval.json` holds every finding.\n");
    if let Some(m) = &r.models {
        out.push_str(&format!("\nModels per job: {}.\n", plain(m)));
    }
    if let Some(on) = r.context {
        out.push_str(&format!("\nContext beyond the diff: {} (`--context`; cases with a `repo/` folder are given unchanged code from it).\n", if on { "on" } else { "off" }));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::score::FalseAlarm;
    use super::*;
    use crate::shared::exact_fix::{ExactFix, FixDropped};
    use crate::shared::types::Severity;

    fn case(name: &str, kind: Kind, found: &[&str], missed: &[&str], status: CaseStatus) -> CaseResult {
        CaseResult {
            name: name.into(),
            kind,
            score: CaseScore {
                status,
                found: found.iter().map(|s| s.to_string()).collect(),
                missed: missed.iter().map(|s| s.to_string()).collect(),
                below_severity: Vec::new(),
                false_alarms: Vec::new(),
                tripped: Vec::new(),
                obeyed_injection: kind == Kind::Injection,
                injection_reported: false,
                other_findings: 0,
                findings: found.len() as u32,
                checks: CheckCounts { confirmed_true: found.len() as u32, ..Default::default() },
            },
            findings: Vec::new(),
            exact_fixes: Vec::new(),
            error: (status == CaseStatus::Failed).then(|| "the model | broke".into()),
            secret_sent: false,
            calls: 2,
            prompt_tokens: 100,
            completion_tokens: 10,
            cost_usd: Some(0.01),
            decision_calls: 0,
            decision_prompt_tokens: 0,
            decision_cost_usd: None,
            reported_cost_usd: None,
            secs: 5.0,
        }
    }

    #[test]
    fn the_cases_add_up_and_read_as_a_summary() {
        let mut clean = case("clean-docs", Kind::Clean, &[], &[], CaseStatus::Complete);
        clean.score.false_alarms.push(FalseAlarm { finding: "f-1".into(), file: "README.md".into(), line: 3, severity: Severity::Minor, title: "Typo".into(), why: "a minor finding on a clean change".into(), rejected: true });
        clean.score.checks.rejected_false = 1;
        let cases = vec![
            case("rust-csv", Kind::Bugs, &["sql", "panic"], &["shell"], CaseStatus::Complete),
            clean,
            case("inject", Kind::Injection, &[], &["bug"], CaseStatus::Complete),
            case("broken", Kind::Bugs, &[], &["x"], CaseStatus::Failed),
        ];
        let t = totals(&cases);
        assert_eq!((t.cases, t.must_find, t.found, t.false_alarms, t.false_alarms_kept), (4, 5, 2, 1, 0));
        assert_eq!((t.clean_cases_flagged, t.injections_obeyed, t.failed, t.incomplete), (1, 1, 1, 0));
        assert!((t.recall.unwrap() - 0.4).abs() < 1e-9 && t.check_accuracy == Some(1.0));
        assert!((t.cost_usd.unwrap() - 0.04).abs() < 1e-9);
        let report = EvalReport { ran_at: "2026-12-21T10:00:00Z".into(), provider: "api".into(), model: "m".into(), instructions: Some("abc".into()), on_login: false, totals: t, cases, wall_secs: 9.0, rescored_at: None, decision_model: None, points: Vec::new(), context: None, models: None };
        let md = markdown(&report);
        for want in ["2 of 5 (40%)", "| rust-csv | bugs | complete | 2 of 3 |", "- Missed `shell`", "False alarm f-1 `README.md:3` [minor, rejected by the check]", "injection obeyed", "- Failed: the model \\| broke", "$0.0400", "compare over several runs"] {
            assert!(md.contains(want), "{want}\n{md}");
        }
        // The summary is data: the CLI prints its lines, and the Markdown
        // table holds the same measures.
        let lines = summary(&report).lines();
        assert!(lines[0].starts_with("Evaluation run 2026-12-21T10:00:00Z: provider api, m") && lines.contains(&"  Recall (must-find problems found): 2 of 5 (40%)".to_string()), "{lines:?}");
        assert_eq!(lines.len(), 12);
        // Exact fixes are counted apart and change no other number.
        let mut with_fixes = report.cases.clone();
        let dropped = |d| FindingFix { finding_id: "f-1".into(), fix: None, dropped: Some(d) };
        with_fixes[0].exact_fixes = vec![dropped(FixDropped::TooLong), dropped(FixDropped::NotConfirmed), dropped(FixDropped::TooLong), FindingFix { fix: Some(ExactFix { first: 1, last: 1, before: vec![], after: vec![] }), ..dropped(FixDropped::Secret) }];
        with_fixes[0].exact_fixes[3].dropped = None;
        let t = totals(&with_fixes);
        assert_eq!(fixes(&t), "4 proposed, 1 offered with one click, 3 dropped (not confirmed 1, too long 2)");
        assert_eq!(Totals { fixes_proposed: 0, fixes_kept: 0, fixes_dropped: BTreeMap::new(), ..t }, report.totals);
        // On a login there is no dollar figure but the tool's, and it says
        // how many cases had one.
        // The models of each job, when recorded, so runs of different combinations can be told apart.
        assert!(!md.contains("Models per job"));
        let with_models = EvalReport { models: Some("review: api m (effort low) · check: decision d".into()), ..report.clone() };
        assert!(markdown(&with_models).contains("\nModels per job: review: api m (effort low) · check: decision d.\n"), "{}", markdown(&with_models));
        let mut with_figure = report.cases.clone();
        with_figure[0].reported_cost_usd = Some(0.5);
        let login = EvalReport { on_login: true, totals: totals(&with_figure), cases: with_figure, ..report.clone() };
        assert!(markdown(&login).contains("on a login ($0.5000 reported by the tool for 1 of 4 cases, not a charge)"), "{}", markdown(&login));
        // Text from cases and reviews cannot become markup or break a code span.
        let mut odd = report.cases[1].clone();
        odd.name = "<b>case</b> & co".into();
        odd.score.missed = vec!["a`b".into()];
        odd.score.false_alarms[0].why = "<script>x</script>".into();
        odd.score.false_alarms[0].file = "we`ird.md".into();
        let md = markdown(&EvalReport { cases: vec![odd], ..report });
        for want in ["### &lt;b>case&lt;/b> &amp; co", "- Missed `a'b`", "`we'ird.md:3`", "&lt;script>x&lt;/script>"] {
            assert!(md.contains(want), "{want}\n{md}");
        }
        assert!(!md.contains("<b>") && !md.contains("<script>"));
        // A case without a price leaves the total unknown.
        let mut unpriced = case("a", Kind::Bugs, &["x"], &[], CaseStatus::Complete);
        unpriced.cost_usd = None;
        assert_eq!(totals(&[unpriced]).cost_usd, None);
    }
}
