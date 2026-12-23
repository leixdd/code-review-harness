//! What the merge check (a commit status, decision 0037) says of a review:
//! which findings count at the repository's line, the state, and a short
//! description in our own words. Pure: sending it is `GitHost::set_status`,
//! when and on which commit is the code reviewer's. Never a finding's text,
//! a path or anything else a model or a repository wrote.

use super::types::{EarlierFinding, Finding, Review, Severity, Status};
use serde::{Deserialize, Serialize};

/// The status's name on GitHub, the one a branch protection rule requires.
pub const CONTEXT: &str = "reviewer";

/// GitHub's limit on a status's description, in characters.
pub const MAX_DESCRIPTION: usize = 140;

/// The severities a check may fail at.
pub const LINES: [Severity; 3] = [Severity::Critical, Severity::Major, Severity::Minor];

/// The four states of GitHub's commit status API.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CheckState {
    Pending,
    Success,
    Failure,
    Error,
}

impl CheckState {
    pub const ALL: [CheckState; 4] = [CheckState::Pending, CheckState::Success, CheckState::Failure, CheckState::Error];

    pub fn name(self) -> &'static str {
        match self {
            CheckState::Pending => "pending",
            CheckState::Success => "success",
            CheckState::Failure => "failure",
            CheckState::Error => "error",
        }
    }

    pub fn parse(s: &str) -> Option<CheckState> {
        CheckState::ALL.into_iter().find(|v| v.name() == s)
    }

    /// Which of two wins on one commit: the higher.
    pub fn weight(self) -> u8 {
        match self {
            CheckState::Success => 0,
            CheckState::Pending => 1,
            CheckState::Error => 2,
            CheckState::Failure => 3,
        }
    }
}

/// A commit status as it is sent.
#[derive(Debug, Clone, PartialEq)]
pub struct CommitStatus {
    pub state: CheckState,
    pub context: String,
    pub description: String,
    pub target_url: Option<String>,
}

/// A state and its description.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub state: CheckState,
    pub description: String,
}

/// What of the pull request, as this review knows it, is at or above a line.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Counted<'a> {
    /// This review's findings that count.
    pub here: Vec<&'a Finding>,
    /// Earlier findings that still stand: `(the review that reported it,
    /// it at the head reviewed now)`.
    pub earlier: Vec<(&'a str, &'a Finding)>,
    /// How many of both were held back from posting.
    pub unposted: usize,
    /// Earlier findings at or above the line that no longer count: the new
    /// commits changed their lines and they were not found again.
    pub no_longer: usize,
    /// This review's findings at or above the line that do not count: the
    /// same kind as one the team dismissed (decision 0035).
    pub dismissed: usize,
}

impl Counted<'_> {
    pub fn total(&self) -> usize {
        self.here.len() + self.earlier.len()
    }
}

/// What counts at `line`: findings the second look did not reject and no
/// reason that takes them out holds back (`HeldBack::counts_for_check`); a
/// secret or a known vulnerability always. For a follow-up, which looked at
/// the new commits only, the earlier findings that still stand too.
pub fn counted(review: &Review, line: Severity) -> Counted<'_> {
    // The most serious severity is the smallest.
    let at = |f: &Finding| f.severity <= line;
    // No rule and no dismissal takes these out, whatever is stored: a
    // secret, a known vulnerability, and a critical finding.
    let always = |f: &Finding| f.always_posted() || (f.severity == Severity::Critical && !f.rejected());
    let turned_down = |f: &Finding| !always(f) && !f.rejected() && review.held(&f.id).is_some_and(|h| !h.counts_for_check());
    let here: Vec<&Finding> = review.findings.iter().filter(|f| at(f) && (always(f) || !f.rejected()) && !turned_down(f)).collect();
    let dismissed = review.findings.iter().filter(|f| at(f) && turned_down(f)).count();
    let mut unposted = here.iter().filter(|f| review.held(&f.id).is_some()).count();
    let mut earlier: Vec<(&str, &Finding)> = Vec::new();
    let mut no_longer = 0;
    if let Some(u) = &review.follow_up {
        earlier.extend(u.carried.iter().filter(|c| at(&c.finding)).map(|EarlierFinding { review_id, finding }| (review_id.as_str(), finding)));
        for o in u.still_open.iter().filter(|o| at(&o.finding)) {
            // Found again and counted as this review's: once is enough.
            if o.same_as.as_ref().is_some_and(|id| here.iter().any(|f| f.id == *id)) {
                continue;
            }
            // Never posted, and dismissed when it was found again.
            if o.unposted && o.finding.severity != Severity::Critical && o.same_as.as_ref().is_some_and(|id| review.findings.iter().any(|f| f.id == *id && turned_down(f))) {
                continue;
            }
            earlier.push((&o.review_id, &o.finding));
            unposted += usize::from(o.unposted);
        }
        no_longer = u.lines_changed.iter().filter(|c| at(&c.finding)).count() + u.unposted_changed.iter().filter(|s| **s <= line).count();
    }
    Counted { here, earlier, unposted, no_longer, dismissed }
}

/// A finding a review knows of, by the review and id it was first reported
/// under (follow-ups find it again under other ids).
#[derive(Debug, Clone, PartialEq)]
pub struct First {
    pub review_id: String,
    /// With its first id.
    pub finding: Finding,
    /// Its id among this review's own; `None` for an earlier one not found
    /// again.
    pub here: Option<String>,
}

/// Every finding a review knows of, its own (`id`: the review's) and the
/// earlier ones that stand.
pub fn first_reported(review: &Review, id: &str) -> Vec<First> {
    let mut out: Vec<First> = Vec::new();
    let again = review.follow_up.iter().flat_map(|u| &u.already_reported);
    for f in &review.findings {
        let first = again.clone().find(|s| s.finding_id == f.id);
        let (review_id, first_id) = first.map_or((id, f.id.as_str()), |s| (s.review_id.as_str(), s.earlier_id.as_str()));
        out.push(First { review_id: review_id.into(), finding: Finding { id: first_id.into(), ..f.clone() }, here: Some(f.id.clone()) });
    }
    if let Some(u) = &review.follow_up {
        let earlier = u.carried.iter().map(|c| (&c.review_id, &c.finding)).chain(u.still_open.iter().map(|o| (&o.review_id, &o.finding)));
        for (review_id, f) in earlier {
            if !out.iter().any(|x| x.review_id == *review_id && x.finding.id == f.id) {
                out.push(First { review_id: review_id.clone(), finding: f.clone(), here: None });
            }
        }
    }
    out
}

/// The review as the check judges it once a person confirmed that these
/// findings, `(the review that first reported it, its id there)`, do not
/// hold (decision 0043). A withdrawal nobody confirmed is not among them.
pub fn without(review: &Review, id: &str, confirmed: &[(String, String)]) -> Review {
    let mut out = review.clone();
    if confirmed.is_empty() {
        return out;
    }
    let gone = |r: &str, f: &str| confirmed.iter().any(|(a, b)| a == r && b == f);
    let here: Vec<String> = first_reported(review, id).into_iter().filter(|x| gone(&x.review_id, &x.finding.id)).filter_map(|x| x.here).collect();
    out.findings.retain(|f| !here.contains(&f.id));
    if let Some(u) = &mut out.follow_up {
        u.carried.retain(|c| !gone(&c.review_id, &c.finding.id));
        u.still_open.retain(|o| !gone(&o.review_id, &o.finding.id));
    }
    out
}

/// `outcome` of a review `without` those, saying how many are left out.
pub fn outcome_without(review: &Review, id: &str, confirmed: &[(String, String)], line: Severity, posted: bool) -> Outcome {
    let judged = without(review, id, confirmed);
    let o = outcome(&judged, line, posted);
    match counted(review, line).total().saturating_sub(counted(&judged, line).total()) {
        0 => o,
        n => Outcome { state: o.state, description: fitted(o.description, &[format!("; {n} withdrawn, confirmed by a person")]) },
    }
}

fn findings(n: usize) -> String {
    format!("{n} {}", if n == 1 { "finding" } else { "findings" })
}

/// Within GitHub's limit, its end cut when it is longer.
fn cut(s: &str) -> String {
    if s.chars().count() <= MAX_DESCRIPTION {
        return s.to_string();
    }
    s.chars().take(MAX_DESCRIPTION - 1).chain(['\u{2026}']).collect()
}

/// `first` with each of `more` that still fits GitHub's limit.
fn fitted(first: String, more: &[String]) -> String {
    let mut out = cut(&first);
    for m in more.iter().filter(|m| !m.is_empty()) {
        if out.chars().count() + m.chars().count() <= MAX_DESCRIPTION {
            out.push_str(m);
        }
    }
    out
}

/// Where the earlier findings that still count are from: the rest of a review
/// is at the same commit as the review before it.
fn before(review: &Review) -> &'static str {
    if review.follow_up.as_ref().is_some_and(|u| u.rest.is_some()) {
        "the review before"
    } else {
        "earlier commits"
    }
}

/// The check of a finished review: `success` only when everything known of
/// the pull request was looked at and nothing counts at `line`. `posted`:
/// the review is on the pull request.
pub fn outcome(review: &Review, line: Severity, posted: bool) -> Outcome {
    let c = counted(review, line);
    let at = format!("at or above {}", line.name());
    let gone = match c.no_longer {
        0 => String::new(),
        1 => "; 1 earlier one no longer counts (its lines changed)".into(),
        n => format!("; {n} earlier ones no longer count (their lines changed)"),
    };
    let turned_down = match c.dismissed {
        0 => String::new(),
        n => format!("; {n} dismissed {} not counted", if n == 1 { "finding" } else { "findings" }),
    };
    let mut parts = Vec::new();
    if !c.earlier.is_empty() {
        parts.push(format!("{} from {}", c.earlier.len(), before(review)));
    }
    if c.unposted > 0 {
        parts.push(format!("{} held back from posting", c.unposted));
    }
    let of_which = if parts.is_empty() { String::new() } else { format!(" ({})", parts.join(", ")) };
    let not_posted = if posted { String::new() } else { "; the review is not posted".into() };
    let unchecked = match review.cut.as_ref().map_or(0, |cut| cut.unchecked) {
        0 => String::new(),
        n => format!("; {} not checked a second time (the ceiling)", findings(n as usize)),
    };
    if review.status == Status::Incomplete {
        let so_far = if c.total() > 0 { format!("; {} {at} so far", findings(c.total())) } else { String::new() };
        // The ceiling's own line: ours, with no path in it.
        let (why, other) = match review.cut.as_ref().filter(|cut| !cut.left_out.is_empty()) {
            Some(cut) => {
                // Not the ceiling's doing: a request that failed, a source of
                // known vulnerabilities that gave no answer.
                let files: std::collections::BTreeSet<&str> = review.skipped.iter().filter(|s| !s.by_design).map(|s| s.file.as_str()).collect();
                let other = if files.is_empty() { String::new() } else { format!("; {} not reviewed for another reason", files.len()) };
                (cut.line().trim_end_matches('.').to_string(), other)
            }
            // Every file fitted: the ceiling is not why it is incomplete.
            None => ("The review is incomplete: part of the change was not reviewed".into(), String::new()),
        };
        return Outcome { state: CheckState::Error, description: fitted(why, &[other, so_far, unchecked, not_posted]) };
    }
    if c.total() > 0 {
        return Outcome { state: CheckState::Failure, description: fitted(format!("{} {at}", findings(c.total())), &[of_which, unchecked, turned_down, gone, not_posted]) };
    }
    if review.follow_up.as_ref().is_some_and(|u| u.earlier_incomplete) {
        return Outcome { state: CheckState::Error, description: fitted("Part of an earlier change was never reviewed: review the whole pull request again".into(), &[not_posted]) };
    }
    let left = review.not_yet_reviewed().len();
    if left > 0 {
        let what = if left == 1 { "1 file is".to_string() } else { format!("{left} files are") };
        return Outcome { state: CheckState::Error, description: fitted(format!("{what} still not reviewed: an earlier review reached its ceiling; review the rest"), &[not_posted]) };
    }
    let first = if review.status == Status::NothingToReview { format!("Nothing in this change to review; no findings {at}") } else { format!("No findings {at}") };
    let dropped = if review.dropped > 0 { format!("; {} dropped (on no line of the diff)", review.dropped) } else { String::new() };
    Outcome { state: CheckState::Success, description: fitted(first, &[unchecked, turned_down, gone, dropped]) }
}

/// The check while a review is queued or runs.
pub fn waiting() -> Outcome {
    Outcome { state: CheckState::Pending, description: "Waiting for the review of this commit".into() }
}

/// The check of a review that failed or never ran.
pub fn failed() -> Outcome {
    Outcome { state: CheckState::Error, description: "The review did not finish, so this commit was not reviewed".into() }
}

/// The check of a commit that was the head when a review was queued, when
/// the review covered a newer one.
pub fn superseded(covered: &str) -> Outcome {
    Outcome { state: CheckState::Error, description: format!("Not reviewed: a newer commit was reviewed instead ({})", super::types::short_sha(covered)) }
}

/// The check a person passed by hand; what it was before is kept in it, as
/// much as fits.
pub fn passed(before: &Outcome) -> Outcome {
    Outcome { state: CheckState::Success, description: cut(&format!("Passed by hand. It was: {}", before.description)) }
}

/// A description that says whose it is, on a commit several pull requests
/// have.
pub fn of_pull(number: i32, description: &str) -> String {
    cut(&format!("#{number}: {description}"))
}

/// Of the outcomes of the pull requests that share one commit (a status is
/// the commit's, not the pull request's): the one that stands, as its index.
/// The first of equals, so a green one never hides a red one.
pub fn standing(states: &[CheckState]) -> Option<usize> {
    let worst = states.iter().map(|s| s.weight()).max()?;
    states.iter().position(|s| s.weight() == worst)
}

/// The posted summary's lines on the check at `line`: what it says, and
/// that findings held back for their severity count and dismissed ones do
/// not.
pub fn summary(review: &Review, line: Severity) -> String {
    let c = counted(review, line);
    let o = outcome(review, line, true);
    let word = match o.state {
        CheckState::Success => "passes",
        CheckState::Failure => "fails",
        _ => "is an error, which does not pass",
    };
    let what = match o.state {
        CheckState::Failure => {
            let from = if c.earlier.is_empty() { String::new() } else { format!(", {} of them from {} and still open", c.earlier.len(), before(review)) };
            format!("{} at or above {}{from}", findings(c.total()), line.name())
        }
        _ => o.description.split("; ").next().unwrap_or_default().to_string(),
    };
    let mut out = format!("Merge check `{CONTEXT}` {word}: {what}.");
    if c.unposted > 0 {
        out.push_str(" Findings held back for their severity count too: this repository's check is stricter than what it posts, and the review itself lists them.");
    }
    if c.dismissed > 0 {
        let (is, kind) = if c.dismissed == 1 { ("is", "its kind was") } else { ("are", "their kinds were") };
        out.push_str(&format!(" {} at or above {} {is} not counted: {kind} dismissed before in this repository.", findings(c.dismissed), line.name()));
    }
    if c.no_longer > 0 {
        let (n, their, count) = (c.no_longer, if c.no_longer == 1 { "its" } else { "their" }, if c.no_longer == 1 { "counts" } else { "count" });
        out.push_str(&format!(" {} at or above {} no longer {count}: {their} lines were changed (whether the problem is gone was not checked).", if n == 1 { "1 earlier finding".to_string() } else { format!("{n} earlier findings") }, line.name()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::types::{HeldBack, HeldFinding, DEPENDENCY_SOURCE, SECRET_SOURCE};
    use serde_json::json;

    fn finding(id: &str, severity: &str, source: &str, verdict: Option<&str>) -> serde_json::Value {
        json!({"id": id, "file": "a.rs", "line": 1, "severity": severity, "title": "TITLE @ann", "comment": "COMMENT", "suggestion": null, "source": source,
               "check": verdict.map(|v| json!({"verdict": v, "confidence": 0.9, "reason": "r"}))})
    }

    fn review(status: &str, findings: Vec<serde_json::Value>) -> Review {
        serde_json::from_value(json!({"status": status, "scope": "s", "files_reviewed": ["a.rs"], "skipped": [], "dropped": 0, "checked": true,
            "guidelines": {"source": "default", "stacks": [], "defaults": [], "notice": null}, "findings": findings}))
        .unwrap()
    }

    fn follow_up(v: serde_json::Value) -> Option<crate::shared::types::FollowUp> {
        let mut all = json!({"since": "a", "head": "b", "already_reported": [], "lines_changed": [], "earlier": 1});
        all.as_object_mut().unwrap().extend(v.as_object().unwrap().clone());
        Some(serde_json::from_value(all).unwrap())
    }

    fn say(r: &Review, line: Severity) -> (CheckState, String) {
        let o = outcome(r, line, true);
        assert!(o.description.chars().count() <= MAX_DESCRIPTION && !o.description.contains("TITLE") && !o.description.contains("a.rs"));
        (o.state, o.description)
    }

    #[test]
    fn the_line_decides_and_a_rejected_finding_does_not_count_but_a_secret_always_does() {
        let r = review("complete", vec![finding("f-1", "critical", "review-changes", Some("rejected")), finding("f-2", "major", "review-changes", Some("confirmed")), finding("f-3", "major", "review-changes", Some("unsure")), finding("f-4", "minor", "review-changes", None)]);
        assert_eq!(say(&r, Severity::Critical), (CheckState::Success, "No findings at or above critical".into()));
        assert_eq!(say(&r, Severity::Major), (CheckState::Failure, "2 findings at or above major".into()));
        assert_eq!(say(&r, Severity::Minor).1, "3 findings at or above minor");
        for source in [SECRET_SOURCE, DEPENDENCY_SOURCE] {
            let mut r = review("complete", vec![finding("f-1", "critical", source, None)]);
            // Even marked held back by some rule.
            r.held_back = vec![HeldFinding { finding_id: "f-1".into(), reason: HeldBack::BelowSeverity { minimum: Severity::Critical }, posted_by_hand: false }];
            assert_eq!(say(&r, Severity::Critical).0, CheckState::Failure);
        }
        assert!(outcome(&r, Severity::Major, false).description.ends_with("; the review is not posted"));
    }

    #[test]
    fn only_a_whole_look_passes() {
        assert_eq!(say(&review("complete", vec![]), Severity::Minor), (CheckState::Success, "No findings at or above minor".into()));
        // Incomplete is an error, whatever was found.
        assert_eq!(say(&review("incomplete", vec![]), Severity::Major).0, CheckState::Error);
        let (state, said) = say(&review("incomplete", vec![finding("f-1", "critical", "review-changes", None)]), Severity::Major);
        assert!(state == CheckState::Error && said.ends_with("1 finding at or above major so far"), "{said}");
        // A complete follow-up of an incomplete review covers only the new commits.
        let mut r = review("complete", vec![]);
        r.follow_up = follow_up(json!({"earlier_incomplete": true}));
        assert_eq!(say(&r, Severity::Major).0, CheckState::Error);
        let mut r = review("complete", vec![finding("f-1", "major", "review-changes", None)]);
        r.follow_up = follow_up(json!({"earlier_incomplete": true}));
        assert_eq!(say(&r, Severity::Major).0, CheckState::Failure);
        // Nothing to review says so, and the scans that need no model still count.
        assert!(say(&review("nothing_to_review", vec![]), Severity::Major).1.starts_with("Nothing in this change to review"));
        assert_eq!(say(&review("nothing_to_review", vec![finding("f-1", "critical", SECRET_SOURCE, None)]), Severity::Major).0, CheckState::Failure);
        let mut r = review("complete", vec![]);
        r.dropped = 2;
        assert_eq!(say(&r, Severity::Major).1, "No findings at or above major; 2 dropped (on no line of the diff)");
        assert_eq!((waiting().state, failed().state, superseded(&"c".repeat(40)).state), (CheckState::Pending, CheckState::Error, CheckState::Error));
    }

    #[test]
    fn a_review_the_subscriptions_limit_stopped_is_an_error_as_any_incomplete_one() {
        let mut r = review("incomplete", vec![]);
        r.skipped = serde_json::from_value(json!([{"file": "b.rs", "reason": "the Claude subscription's 5-hour limit was reached", "by_design": false}])).unwrap();
        let before = say(&r, Severity::Major);
        assert_eq!(before, (CheckState::Error, "The review is incomplete: part of the change was not reviewed".into()));
        r.limited = serde_json::from_value(json!({"window": "five_hour", "until": null, "files": 1, "unchecked": 0})).unwrap();
        assert!(r.limited.is_some() && say(&r, Severity::Major) == before);
    }

    #[test]
    fn a_ceiling_never_lets_it_turn_green_until_every_file_was_reviewed() {
        let left = json!([{"file": "b.rs", "why": "code"}]);
        let mut r = review("incomplete", vec![]);
        r.cut = serde_json::from_value(json!({"limit": {"usd": 0.5}, "used": 0.4, "files": 2, "reviewed": 1, "taken": [], "left_out": left, "unchecked": 0})).unwrap();
        let (state, said) = say(&r, Severity::Major);
        assert!(state == CheckState::Error && said.contains("Reviewed 1 of 2 files"), "{said}");
        // Files left out for another reason are not put down to the ceiling.
        r.skipped = serde_json::from_value(json!([{"file": "c.rs", "reason": "failed", "by_design": false}, {"file": "x.lock", "reason": "a lock file", "by_design": true}])).unwrap();
        assert_eq!(say(&r, Severity::Major).1, "Reviewed 1 of 2 files: the ceiling of $0.50 was reached; 1 not reviewed for another reason");
        // Incomplete for that reason only, while the ceiling kept some checks back: each said as it is.
        let mut only = r.clone();
        only.findings = review("complete", vec![finding("f-1", "minor", "review-changes", None)]).findings;
        only.cut.as_mut().unwrap().left_out.clear();
        only.cut.as_mut().unwrap().unchecked = 1;
        assert_eq!(say(&only, Severity::Major).1, "The review is incomplete: part of the change was not reviewed; 1 finding not checked a second time (the ceiling)");
        // Every file reviewed, some checks not made: the findings decide, and it is said.
        (only.status, only.skipped) = (Status::Complete, Vec::new());
        assert_eq!(say(&only, Severity::Minor), (CheckState::Failure, "1 finding at or above minor; 1 finding not checked a second time (the ceiling)".into()));
        assert_eq!(say(&only, Severity::Major), (CheckState::Success, "No findings at or above major; 1 finding not checked a second time (the ceiling)".into()));
        // A complete follow-up of the commits since does not change that.
        let mut r = review("complete", vec![]);
        r.follow_up = follow_up(json!({"not_reviewed": left}));
        let (state, said) = say(&r, Severity::Major);
        assert!(state == CheckState::Error && said.contains("1 file is still not reviewed"), "{said}");
        // The rest reviewed: with what the first part found, one whole review.
        let mut r = review("complete", vec![]);
        r.follow_up = follow_up(json!({"rest": {"files": ["b.rs"], "before": 1}}));
        assert_eq!(say(&r, Severity::Major).0, CheckState::Success);
        r.follow_up = follow_up(json!({"rest": {"files": ["b.rs"], "before": 1}, "carried": [{"review_id": "r1", "finding": finding("f-9", "major", "review-changes", Some("confirmed"))}]}));
        assert_eq!(say(&r, Severity::Major), (CheckState::Failure, "1 finding at or above major (1 from the review before)".into()));
        r.follow_up = follow_up(json!({"rest": {"files": ["b.rs"], "before": 1}, "earlier_incomplete": true}));
        assert_eq!(say(&r, Severity::Major).0, CheckState::Error);
    }

    #[test]
    fn a_finding_below_the_minimum_to_post_counts_and_is_said() {
        let mut r = review("complete", vec![finding("f-1", "minor", "review-changes", None)]);
        r.held_back = vec![HeldFinding { finding_id: "f-1".into(), reason: HeldBack::BelowSeverity { minimum: Severity::Major }, posted_by_hand: false }];
        assert_eq!(say(&r, Severity::Minor), (CheckState::Failure, "1 finding at or above minor (1 held back from posting)".into()));
        assert!(summary(&r, Severity::Minor).contains("Findings held back for their severity count too"), "{}", summary(&r, Severity::Minor));
        assert!(!summary(&r, Severity::Major).contains("held back"));
        r.held_back[0].posted_by_hand = true;
        assert_eq!(say(&r, Severity::Minor).1, "1 finding at or above minor");
    }

    #[test]
    fn a_follow_up_that_looked_at_less_does_not_turn_the_check_green() {
        let clean = |v| {
            let mut r = review("complete", vec![]);
            r.follow_up = follow_up(v);
            r
        };
        let old = |s: &str| finding("f-9", s, "review-changes", Some("confirmed"));
        // Carried, its lines untouched.
        let r = clean(json!({"carried": [{"review_id": "r1", "finding": old("major")}]}));
        assert_eq!(say(&r, Severity::Major), (CheckState::Failure, "1 finding at or above major (1 from earlier commits)".into()));
        assert_eq!(say(&r, Severity::Critical).0, CheckState::Success);
        // Never posted, so not carried as reported: still counted.
        let r = clean(json!({"still_open": [{"review_id": "r1", "finding": old("minor"), "unposted": true}]}));
        assert_eq!(say(&r, Severity::Minor).1, "1 finding at or above minor (1 from earlier commits, 1 held back from posting)");
        // Its lines changed: no longer, and said.
        let r = clean(json!({"lines_changed": [{"review_id": "r1", "finding": old("major")}], "unposted_changed": ["minor"]}));
        assert_eq!(say(&r, Severity::Major), (CheckState::Success, "No findings at or above major; 1 earlier one no longer counts (its lines changed)".into()));
        assert!(say(&r, Severity::Minor).1.contains("2 earlier ones no longer count"));
        assert!(summary(&r, Severity::Major).contains("1 earlier finding at or above major no longer counts: its lines were changed"));
        // Found again on the same lines, now graded lower or doubted: the
        // earlier judgement stands, and one problem counts once.
        for (again, verdict) in [("minor", "confirmed"), ("major", "rejected")] {
            let mut r = review("complete", vec![finding("f-1", again, "review-changes", Some(verdict))]);
            r.follow_up = follow_up(json!({"already_reported": [{"finding_id": "f-1", "review_id": "r1", "earlier_id": "f-9"}], "still_open": [{"review_id": "r1", "finding": old("major"), "same_as": "f-1"}]}));
            assert_eq!((say(&r, Severity::Major).0, counted(&r, Severity::Major).total(), counted(&r, Severity::Minor).total()), (CheckState::Failure, 1, 1), "{again} {verdict}");
        }
    }

    #[test]
    fn a_dismissed_finding_does_not_count_and_it_is_said_but_a_critical_one_a_secret_and_a_vulnerability_do() {
        let dismissed = |id: &str| HeldFinding { finding_id: id.into(), reason: HeldBack::Dismissed { learning: "l-1".into() }, posted_by_hand: false };
        let mut r = review("complete", vec![finding("f-1", "major", "review-changes", Some("confirmed"))]);
        r.held_back = vec![dismissed("f-1")];
        assert_eq!(say(&r, Severity::Major), (CheckState::Success, "No findings at or above major; 1 dismissed finding not counted".into()));
        assert!(!say(&r, Severity::Critical).1.contains("dismissed"));
        assert!(summary(&r, Severity::Major).contains("passes: No findings at or above major. 1 finding at or above major is not counted: its kind was dismissed before"), "{}", summary(&r, Severity::Major));
        // A person posted it after all: it counts, as to a later follow-up.
        r.held_back[0].posted_by_hand = true;
        assert_eq!(say(&r, Severity::Major), (CheckState::Failure, "1 finding at or above major".into()));
        // Were one of these stored as dismissed all the same (`hold_back`
        // never does: tested with it), it would still count.
        for (severity, source) in [("critical", "review-changes"), ("major", SECRET_SOURCE), ("major", DEPENDENCY_SOURCE)] {
            let mut r = review("complete", vec![finding("f-1", severity, source, None)]);
            r.held_back = vec![dismissed("f-1")];
            let c = counted(&r, Severity::Major);
            assert_eq!((say(&r, Severity::Major).0, c.here.len(), c.dismissed), (CheckState::Failure, 1, 0), "{severity} {source}");
        }
        // Posted by an earlier review and dismissed since: its lines are
        // untouched, so it counts until passed or the whole is reviewed.
        let old = finding("f-9", "major", "review-changes", Some("confirmed"));
        let mut r = review("complete", vec![finding("f-1", "major", "review-changes", Some("confirmed"))]);
        r.held_back = vec![dismissed("f-1")];
        r.follow_up = follow_up(json!({"carried": [{"review_id": "r1", "finding": old}]}));
        assert_eq!(say(&r, Severity::Major), (CheckState::Failure, "1 finding at or above major (1 from earlier commits); 1 dismissed finding not counted".into()));
        // Never posted, found again graded lower and now dismissed: gone.
        r.follow_up = follow_up(json!({"still_open": [{"review_id": "r1", "finding": old, "unposted": true, "same_as": "f-1"}]}));
        assert_eq!(say(&r, Severity::Major).0, CheckState::Success);
    }

    #[test]
    fn the_longest_description_fits_and_one_commit_shows_the_worst_of_its_pull_requests() {
        let many: Vec<serde_json::Value> = (0..12_000).map(|_| json!({"review_id": "r1", "finding": finding("f-1", "critical", "review-changes", None), "unposted": true})).collect();
        let mut r = review("complete", vec![]);
        r.follow_up = follow_up(json!({"still_open": many, "unposted_changed": vec!["critical"; 12_000]}));
        let o = outcome(&r, Severity::Critical, false);
        assert!(o.description.starts_with("12000 findings at or above critical (12000 from earlier commits"), "{}", o.description);
        assert!(o.description.chars().count() <= MAX_DESCRIPTION && passed(&o).description.chars().count() <= MAX_DESCRIPTION);
        assert_eq!(passed(&Outcome { state: CheckState::Failure, description: "2 findings at or above major".into() }).description, "Passed by hand. It was: 2 findings at or above major");
        // A description as long as may be: passed, and named, it still says so.
        let long = Outcome { state: CheckState::Error, description: "e".repeat(MAX_DESCRIPTION) };
        let p = passed(&long).description;
        assert!(p.starts_with("Passed by hand. It was: eee") && p.ends_with('\u{2026}') && p.chars().count() == MAX_DESCRIPTION, "{p}");
        for description in [&p, &long.description] {
            let d = of_pull(i32::MAX, description);
            assert!(d.starts_with(&format!("#2147483647: {}", &description[..14])) && d.chars().count() == MAX_DESCRIPTION, "{d}");
        }
        assert_eq!(of_pull(7, "No findings at or above major"), "#7: No findings at or above major");
        use CheckState::*;
        assert_eq!((standing(&[Success, Failure, Error]), standing(&[Success, Pending]), standing(&[Success]), standing(&[])), (Some(1), Some(1), Some(0), None));
    }

    #[test]
    fn a_confirmed_withdrawal_is_left_out_by_the_review_that_first_reported_it() {
        let mut r = review("complete", vec![finding("f-1", "major", "review-changes", None), finding("f-2", "major", "review-changes", None)]);
        // f-2 is an earlier review's f-1, and another one of it stands.
        r.follow_up = follow_up(json!({"already_reported": [{"finding_id": "f-2", "review_id": "old", "earlier_id": "f-1"}],
            "still_open": [{"review_id": "old", "finding": finding("f-7", "major", "review-changes", None)}]}));
        let firsts = first_reported(&r, "new");
        assert_eq!(firsts.iter().map(|f| (f.review_id.as_str(), f.finding.id.as_str(), f.here.as_deref())).collect::<Vec<_>>(), [("new", "f-1", Some("f-1")), ("old", "f-1", Some("f-2")), ("old", "f-7", None)]);
        let gone = |list: &[(&str, &str)]| list.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>();
        let left = without(&r, "new", &gone(&[("old", "f-1")]));
        assert_eq!(left.findings.iter().map(|f| f.id.as_str()).collect::<Vec<_>>(), ["f-1"]);
        let o = outcome_without(&r, "new", &gone(&[("old", "f-1"), ("old", "f-7")]), Severity::Major, true);
        assert!(o.state == CheckState::Failure && o.description.ends_with("; 2 withdrawn, confirmed by a person"), "{}", o.description);
        let all = outcome_without(&r, "new", &gone(&[("new", "f-1"), ("old", "f-1"), ("old", "f-7")]), Severity::Major, true);
        assert!(all.state == CheckState::Success && all.description.chars().count() <= MAX_DESCRIPTION, "{}", all.description);
        // Nothing confirmed: as before, to the letter.
        assert_eq!(outcome_without(&r, "new", &[], Severity::Major, true).description, outcome(&r, Severity::Major, true).description);
    }
}
