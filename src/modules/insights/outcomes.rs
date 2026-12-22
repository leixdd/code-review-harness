//! What happened to each finding of a pull request review afterwards,
//! worked out on demand from the reviews' records (what each follow-up said
//! about the earlier findings, decision 0029) and the pull request's state
//! as last read from the git host. No model call, no network, no database:
//! a later follow-up or a state read changes the answer the next time it is
//! asked, and nothing stored has to be corrected (decision 0033).
//!
//! The outcomes, and how each is known:
//! - `addressed`: a later follow-up listed it among the earlier findings
//!   whose lines the new commits changed, and did not find it again. Its
//!   lines were changed afterwards; whether the problem is gone is not known.
//! - `still_there`: later follow-ups found it again or left its lines as
//!   they were, and the pull request was open when last read.
//! - `left_as_is`: the pull request was merged or closed, and the last
//!   review here covered the head it was closed at and still had it (found
//!   again, its lines left as they were, or reported by that review itself).
//! - `dismissed`: a person turned the finding down ("Don't flag this
//!   here", decision 0035), whatever became of its lines (`dismiss`). Who,
//!   when and the learning made of it are said. Taking it back (removing
//!   the learning) leaves the outcome it had before (decision 0044).
//! - `unknown`: anything else, a finding held back from posting included
//!   (decisions 0034 and 0035). Never a guess.

use crate::pipeline::record::{EarlierRef, ReviewRecord};
use crate::shared::types::PullStatus;
use chrono::{DateTime, Utc};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Addressed,
    StillThere,
    LeftAsIs,
    Dismissed,
    Unknown,
}

impl Outcome {
    pub fn name(self) -> &'static str {
        match self {
            Outcome::Addressed => "addressed",
            Outcome::StillThere => "still_there",
            Outcome::LeftAsIs => "left_as_is",
            Outcome::Dismissed => "dismissed",
            Outcome::Unknown => "unknown",
        }
    }
}

/// A pull request's state as last read from the git host.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PullState {
    pub repository: String,
    pub number: u64,
    /// `open`, `closed` or `merged` (`unknown`: a value this build does not know).
    pub state: PullStatus,
    /// Its head when read (for a closed one: the head it was closed at).
    pub head_sha: Option<String>,
    pub closed_at: Option<DateTime<Utc>>,
    /// When it was last read.
    pub checked_at: DateTime<Utc>,
}

/// A pull request by repository (case ignored, as GitHub does) and number.
pub type PullKey = (String, u64);

pub fn pull_key(repository: &str, number: u64) -> PullKey {
    (repository.to_lowercase(), number)
}

/// One finding's outcome and how it is known.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FindingOutcome {
    pub finding_id: String,
    pub outcome: Outcome,
    /// How it is known: a sentence of ours, never a model's words.
    pub why: String,
    /// The later review that last said something about it, if any.
    pub told_by: Option<Uuid>,
    /// When an earlier review reported it first (this review found it
    /// again): that finding, whose outcome this is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first: Option<EarlierRef>,
    /// Who turned it down, when, and the learning made of it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dismissed: Option<Dismissed>,
    /// Held back from posting as first reported: no outcome, a dismissal's either.
    #[serde(skip)]
    pub held_back: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Dismissed {
    pub learning: Uuid,
    /// `null`: not recorded.
    pub by: Option<String>,
    pub at: DateTime<Utc>,
}

/// A finding a person turned down, as the shell hands them over.
#[derive(Debug, Clone, PartialEq)]
pub struct Dismissal {
    pub review_id: Uuid,
    pub finding_id: String,
    pub what: Dismissed,
}

/// Gives the findings people turned down that outcome. One found again is
/// the same finding: turned down in either review, it is in both. Of two
/// dismissals of one finding the first counts. One held back from posting
/// keeps `unknown`, so the figures of what is held back do not change.
pub fn dismiss(out: &mut Outcomes, dismissals: &[Dismissal]) {
    let root = |review: Uuid, o: &FindingOutcome| match &o.first {
        Some(f) => (f.review_id.clone(), f.finding_id.clone()),
        None => (review.to_string(), o.finding_id.clone()),
    };
    let mut roots: HashMap<(String, String), &Dismissed> = HashMap::new();
    for d in dismissals {
        let Some(o) = out.get(&(d.review_id, d.finding_id.clone())) else { continue };
        let known = roots.entry(root(d.review_id, o)).or_insert(&d.what);
        if d.what.at < known.at {
            *known = &d.what;
        }
    }
    if roots.is_empty() {
        return;
    }
    for ((review, _), o) in out.iter_mut().filter(|(_, o)| !o.held_back) {
        if let Some(d) = roots.get(&root(*review, o)) {
            o.outcome = Outcome::Dismissed;
            o.why = format!("{} turned it down on {} (\"Don't flag this here\").", d.by.as_deref().unwrap_or("A person"), day(Some(d.at)));
            o.told_by = None;
            o.dismissed = Some((*d).clone());
        }
    }
}

/// Outcomes by (review, finding).
pub type Outcomes = HashMap<(Uuid, String), FindingOutcome>;

/// How a finding was last seen while following the later reviews.
enum Seen {
    /// Reported by its own review; no later review.
    Reported,
    /// A later review found it again.
    FoundAgain(usize),
    /// A later follow-up left its lines as they were.
    Untouched(usize),
}

/// A pull request's done reviews, oldest first.
fn pulls(records: &[ReviewRecord]) -> BTreeMap<PullKey, Vec<&ReviewRecord>> {
    let mut by: BTreeMap<PullKey, Vec<&ReviewRecord>> = BTreeMap::new();
    for r in records.iter().filter(|r| r.status == "done" && r.source == "pull") {
        if let (Some(repo), Some(n)) = (&r.repository, r.pull_number) {
            by.entry(pull_key(repo, n)).or_default().push(r);
        }
    }
    for list in by.values_mut() {
        list.sort_by_key(|r| (r.finished_at, r.created_at, r.id));
        // A review may come twice when the caller merged two reads.
        list.dedup_by_key(|r| r.id);
    }
    by
}

fn day(t: Option<DateTime<Utc>>) -> String {
    t.map(|t| t.format("%Y-%m-%d %H:%M UTC").to_string()).unwrap_or_else(|| "an unknown time".into())
}

fn unknown(why: &str, told_by: Option<Uuid>) -> (Outcome, String, Option<Uuid>) {
    (Outcome::Unknown, why.to_string(), told_by)
}

/// Follows one finding, first reported as `first` by `list[start]`, through
/// the later reviews of its pull request.
fn follow(list: &[&ReviewRecord], start: usize, first: &EarlierRef, tracked: bool, state: Option<&PullState>) -> (Outcome, String, Option<Uuid>) {
    let mut seen = Seen::Reported;
    for (j, r) in list.iter().enumerate().skip(start + 1) {
        let Some(u) = &r.follow_up else {
            return unknown("A later review covered the whole pull request afresh (not as a follow-up), so its lines were not followed after that.", Some(r.id));
        };
        // Found again first: a follow-up that both changed its lines and
        // found it again has not seen it addressed.
        if u.already_reported.iter().any(|s| &s.first == first) {
            seen = Seen::FoundAgain(j);
        } else if u.lines_changed.contains(first) {
            return (Outcome::Addressed, "A later follow-up found that the new commits changed its lines, and did not find it again. Whether the problem is gone was not checked.".into(), Some(r.id));
        } else if u.carried.contains(first) {
            seen = Seen::Untouched(j);
        } else if !tracked {
            return unknown("The second look rejected it, so later reviews did not follow its lines.", None);
        } else if u.whole {
            return unknown("A later review covered the whole pull request again (its history was rewritten or the base branch was merged in) and did not find it again, so whether its lines changed is not known.", Some(r.id));
        } else {
            return unknown("A later review did not say what became of it.", Some(r.id));
        }
    }
    let told_by = match seen {
        Seen::Reported => None,
        Seen::FoundAgain(j) | Seen::Untouched(j) => Some(list[j].id),
    };
    let how = match seen {
        Seen::Reported => String::new(),
        Seen::FoundAgain(j) => format!("The follow-up of {} found it again", day(list[j].finished_at)),
        Seen::Untouched(j) => format!("The follow-up of {} found its lines as they were", day(list[j].finished_at)),
    };
    let Some(state) = state else {
        return unknown("Whether the pull request is still open has not been read from GitHub (not yet, or it could not be).", told_by);
    };
    match state.state {
        PullStatus::Open => match seen {
            Seen::Reported => unknown("No later review of this pull request yet.", None),
            _ => (Outcome::StillThere, format!("{how}, and the pull request was open when last read ({}).", day(Some(state.checked_at))), told_by),
        },
        s @ (PullStatus::Merged | PullStatus::Closed) => {
            let verb = s.name();
            let covered = state.head_sha.is_some() && state.head_sha == list.last().and_then(|r| r.head_sha.clone());
            if !covered {
                // `told_by` stays a later review only: never the finding's own.
                return unknown(&format!("The pull request was {verb} after commits no review here covered, so whether its lines changed is not known."), told_by);
            }
            let what = match seen {
                Seen::Reported => format!("The pull request was {verb} at the head this review covered, so no later commit changed its lines."),
                _ => format!("{how}, and the pull request was {verb} at that head."),
            };
            (Outcome::LeftAsIs, what, told_by)
        }
        PullStatus::Unknown => unknown("The pull request's state could not be read.", told_by),
    }
}

/// The outcome of every finding of the done pull request reviews in
/// `records`, which should hold every later review of each pull request.
/// A finding a review found again (reported first by an earlier one) has
/// the first one's outcome and says so (`first`).
pub fn outcomes(records: &[ReviewRecord], states: &HashMap<PullKey, PullState>) -> Outcomes {
    let mut out = Outcomes::new();
    for (key, list) in pulls(records) {
        let state = states.get(&key);
        for (i, r) in list.iter().enumerate() {
            for f in &r.findings {
                let again = r.follow_up.as_ref().and_then(|u| u.already_reported.iter().find(|s| s.finding_id == f.id)).map(|s| s.first.clone());
                // Held back or not is read, like its lines, from the finding
                // followed: found again, the first report's flag decides
                // (was the author shown it then?), not this review's.
                let (start, first, tracked, held_back) = match &again {
                    // Followed from the review that first reported it, when it is here.
                    Some(first) => match list.iter().position(|x| x.id.to_string() == first.review_id) {
                        Some(s) => {
                            let reported = list[s].findings.iter().find(|g| g.id == first.finding_id);
                            let tracked = reported.is_none_or(|g| g.verdict.as_deref() != Some("rejected"));
                            (s, first.clone(), tracked, reported.map_or(f.held_back, |g| g.held_back))
                        }
                        // The first report is gone: what this review says of it.
                        None => (i, first.clone(), true, f.held_back),
                    },
                    None => (i, EarlierRef { review_id: r.id.to_string(), finding_id: f.id.clone() }, f.verdict.as_deref() != Some("rejected"), f.held_back),
                };
                // Held back from posting: its author was never shown it, so what
                // became of its lines is no answer to it (decisions 0034 and 0035).
                let (outcome, why, told_by) = if held_back {
                    unknown("It was held back from posting, so its author was not shown it and later reviews did not follow it.", None)
                } else {
                    follow(&list, start, &first, tracked, state)
                };
                out.insert((r.id, f.id.clone()), FindingOutcome { finding_id: f.id.clone(), outcome, why, told_by, first: again, dismissed: None, held_back });
            }
        }
    }
    out
}

/// Outcomes counted: each of the five, and `known` (all but `unknown`).
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct OutcomeCounts {
    pub addressed: u32,
    pub still_there: u32,
    pub left_as_is: u32,
    pub dismissed: u32,
    /// Of `dismissed`, those also marked wrong: in both counts, so whoever
    /// adds the two takes this off once.
    pub dismissed_marked_wrong: u32,
    pub unknown: u32,
    /// Addressed, still there, left as is and dismissed: the denominator of the
    /// acted-on rate (`addressed` of `known`).
    pub known: u32,
}

impl OutcomeCounts {
    pub fn add(&mut self, o: Outcome) {
        match o {
            Outcome::Addressed => self.addressed += 1,
            Outcome::StillThere => self.still_there += 1,
            Outcome::LeftAsIs => self.left_as_is += 1,
            Outcome::Dismissed => self.dismissed += 1,
            Outcome::Unknown => self.unknown += 1,
        }
        if o != Outcome::Unknown {
            self.known += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::record::{FindingRecord, FollowUpRecord, SameAsRecord};

    fn t(m: i64) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-20T10:00:00Z").unwrap().with_timezone(&Utc) + chrono::Duration::minutes(m)
    }

    fn f(id: &str, verdict: Option<&str>) -> FindingRecord {
        FindingRecord { id: id.into(), severity: "major".into(), tool: "review-changes".into(), verdict: verdict.map(str::to_owned), probability: Some(0.9), confidence: None, owasp: None, held_back: false, posted_by_hand: false, learning: None, withdrawn: false }
    }

    fn r(n: u128, m: i64, head: &str, findings: Vec<FindingRecord>, follow_up: Option<FollowUpRecord>) -> ReviewRecord {
        let row = crate::pipeline::record::Row {
            id: Uuid::from_u128(n),
            status: "done".into(),
            created_at: t(m),
            started_at: Some(t(m)),
            finished_at: Some(t(m)),
            source: "pull".into(),
            repository: Some("Ann/Shop".into()),
            pull_number: Some(12),
            trigger: "auto".into(),
            cost_usd: None,
            follows: None,
            head_sha: Some(head.into()),
            posted_at: None,
            posted_url: None,
        };
        let mut rec = crate::pipeline::record::record(row, None, None, None);
        rec.findings = findings;
        rec.follow_up = follow_up;
        rec
    }

    fn e(review: u128, id: &str) -> EarlierRef {
        EarlierRef { review_id: Uuid::from_u128(review).to_string(), finding_id: id.into() }
    }

    fn up(follows: u128, whole: bool, again: Vec<(&str, EarlierRef)>, changed: Vec<EarlierRef>, carried: Vec<EarlierRef>) -> Option<FollowUpRecord> {
        Some(FollowUpRecord { follows: Some(Uuid::from_u128(follows)), whole, already_reported: again.into_iter().map(|(id, first)| SameAsRecord { finding_id: id.into(), first }).collect(), lines_changed: changed, carried })
    }

    fn state(s: &str, head: &str) -> HashMap<PullKey, PullState> {
        HashMap::from([(pull_key("ann/shop", 12), PullState { repository: "ann/shop".into(), number: 12, state: PullStatus::parse(s), head_sha: Some(head.into()), closed_at: None, checked_at: t(100) })])
    }

    fn of(o: &Outcomes, n: u128, id: &str) -> Outcome {
        o[&(Uuid::from_u128(n), id.to_string())].outcome
    }

    #[test]
    fn a_finding_whose_lines_a_follow_up_changed_is_addressed_whatever_the_state() {
        let records = vec![
            r(1, 0, "h1", vec![f("f-1", Some("confirmed")), f("f-2", Some("confirmed"))], None),
            r(2, 10, "h2", vec![f("f-1", Some("confirmed"))], up(1, false, vec![("f-1", e(1, "f-2"))], vec![e(1, "f-1")], vec![])),
        ];
        for s in [HashMap::new(), state("open", "h2"), state("merged", "h9")] {
            let o = outcomes(&records, &s);
            assert_eq!(of(&o, 1, "f-1"), Outcome::Addressed);
            assert!(o[&(Uuid::from_u128(1), "f-1".to_string())].why.contains("changed its lines") && !o[&(Uuid::from_u128(1), "f-1".to_string())].why.contains("fixed"));
        }
        // Found again by the follow-up, pull request open: still there; the
        // follow-up's own finding has the first one's outcome and says so.
        let o = outcomes(&records, &state("open", "h2"));
        assert_eq!((of(&o, 1, "f-2"), of(&o, 2, "f-1")), (Outcome::StillThere, Outcome::StillThere));
        assert_eq!(o[&(Uuid::from_u128(2), "f-1".to_string())].first, Some(e(1, "f-2")));
        assert_eq!(o[&(Uuid::from_u128(1), "f-2".to_string())].told_by, Some(Uuid::from_u128(2)));
        // Merged at the head the follow-up covered: left as is.
        let o = outcomes(&records, &state("merged", "h2"));
        assert_eq!(of(&o, 1, "f-2"), Outcome::LeftAsIs);
        // Merged after commits no review covered: unknown, not a guess.
        assert_eq!(of(&outcomes(&records, &state("merged", "h3")), 1, "f-2"), Outcome::Unknown);
        // The state never read: unknown.
        assert_eq!(of(&outcomes(&records, &HashMap::new()), 1, "f-2"), Outcome::Unknown);
    }

    #[test]
    fn a_later_follow_up_changes_an_earlier_answer() {
        let first = r(1, 0, "h1", vec![f("f-1", Some("unsure"))], None);
        let carried = r(2, 10, "h2", vec![], up(1, false, vec![], vec![], vec![e(1, "f-1")]));
        let s = state("open", "h3");
        assert_eq!(of(&outcomes(&[first.clone(), carried.clone()], &s), 1, "f-1"), Outcome::StillThere);
        let changed = r(3, 20, "h3", vec![], up(2, false, vec![], vec![e(1, "f-1")], vec![]));
        // Read in any order, the newest follow-up has the last word.
        assert_eq!(of(&outcomes(&[changed, first, carried], &s), 1, "f-1"), Outcome::Addressed);
    }

    #[test]
    fn no_later_review_a_rewrite_a_fresh_review_and_a_rejected_finding_are_unknown() {
        let first = r(1, 0, "h1", vec![f("f-1", None), f("f-2", Some("rejected"))], None);
        // Open with no later review: unknown.
        assert_eq!(of(&outcomes(std::slice::from_ref(&first), &state("open", "h1")), 1, "f-1"), Outcome::Unknown);
        // Closed at the head reviewed: left as is, the rejected one too.
        let o = outcomes(std::slice::from_ref(&first), &state("closed", "h1"));
        assert_eq!((of(&o, 1, "f-1"), of(&o, 1, "f-2")), (Outcome::LeftAsIs, Outcome::LeftAsIs));
        // A whole review after a force-push that did not find it: unknown.
        let whole = r(2, 10, "h9", vec![], up(1, true, vec![], vec![], vec![]));
        let o = outcomes(&[first.clone(), whole], &state("merged", "h9"));
        assert_eq!(of(&o, 1, "f-1"), Outcome::Unknown);
        assert!(o[&(Uuid::from_u128(1), "f-1".to_string())].why.contains("whole pull request again"));
        // The rejected one was not followed by the follow-up: unknown.
        let later = r(2, 10, "h2", vec![], up(1, false, vec![], vec![], vec![e(1, "f-1")]));
        let o = outcomes(&[first.clone(), later], &state("merged", "h2"));
        assert_eq!((of(&o, 1, "f-1"), of(&o, 1, "f-2")), (Outcome::LeftAsIs, Outcome::Unknown));
        // A fresh whole review (not a follow-up) after it: unknown.
        let fresh = r(2, 10, "h2", vec![], None);
        assert_eq!(of(&outcomes(&[first, fresh], &state("merged", "h2")), 1, "f-1"), Outcome::Unknown);
        // Not a pull request review: no outcome at all.
        let mut pasted = r(5, 0, "h", vec![f("f-1", None)], None);
        pasted.source = "pasted".into();
        assert!(outcomes(&[pasted], &HashMap::new()).is_empty());
    }

    #[test]
    fn a_finding_found_again_is_never_addressed_and_told_by_is_never_its_own_review() {
        // A follow-up that lists it both as found again and as lines changed
        // (the record does not rule it out): found again, not addressed.
        let first = r(1, 0, "h1", vec![f("f-1", Some("confirmed"))], None);
        let both = r(2, 10, "h2", vec![f("f-1", Some("confirmed"))], up(1, false, vec![("f-1", e(1, "f-1"))], vec![e(1, "f-1")], vec![]));
        let o = outcomes(&[first.clone(), both], &state("open", "h2"));
        assert_eq!(of(&o, 1, "f-1"), Outcome::StillThere);
        // Closed after commits no review covered, with no later review: the
        // later review that told is none, not the finding's own.
        let o = outcomes(std::slice::from_ref(&first), &state("closed", "h9"));
        let x = &o[&(Uuid::from_u128(1), "f-1".to_string())];
        assert_eq!((x.outcome, x.told_by), (Outcome::Unknown, None));
        // Every answer's told_by is a later review, never the reporting one.
        for s in [state("open", "h1"), state("merged", "h1"), state("closed", "h9"), HashMap::new()] {
            assert!(outcomes(std::slice::from_ref(&first), &s).values().all(|x| x.told_by != Some(Uuid::from_u128(1))));
        }
        // A state this build does not know: unknown.
        assert_eq!(of(&outcomes(std::slice::from_ref(&first), &state("draft", "h1")), 1, "f-1"), Outcome::Unknown);
    }

    #[test]
    fn a_finding_held_back_from_posting_has_no_outcome_whatever_happened_to_its_lines() {
        let held = FindingRecord { held_back: true, ..f("f-1", Some("confirmed")) };
        let first = r(1, 0, "h1", vec![held, f("f-2", Some("confirmed"))], None);
        let o = outcomes(std::slice::from_ref(&first), &state("merged", "h1"));
        assert_eq!((of(&o, 1, "f-1"), of(&o, 1, "f-2")), (Outcome::Unknown, Outcome::LeftAsIs));
        assert!(o[&(Uuid::from_u128(1), "f-1".to_string())].why.contains("held back from posting"));
    }

    #[test]
    fn found_again_the_first_reports_own_flag_decides_whether_it_was_held_back() {
        let held = |yes: bool| FindingRecord { held_back: yes, ..f("f-1", Some("confirmed")) };
        let pair = |first: bool, again: bool| {
            let list = vec![r(1, 0, "h1", vec![held(first)], None), r(2, 10, "h2", vec![held(again)], up(1, false, vec![("f-1", e(1, "f-1"))], vec![], vec![]))];
            let o = outcomes(&list, &state("open", "h2"));
            (of(&o, 1, "f-1"), of(&o, 2, "f-1"))
        };
        // The author was shown the first report: a later mark does not undo that, and both say the same.
        assert_eq!(pair(false, false), (Outcome::StillThere, Outcome::StillThere));
        assert_eq!(pair(false, true), (Outcome::StillThere, Outcome::StillThere));
        // Never shown the first: no outcome to follow from it.
        assert_eq!(pair(true, false), (Outcome::Unknown, Outcome::Unknown));
        // The first review is not here: this one's own flag.
        let alone = |again: bool| of(&outcomes(&[r(2, 10, "h2", vec![held(again)], up(1, false, vec![("f-1", e(1, "f-1"))], vec![], vec![]))], &state("merged", "h2")), 2, "f-1");
        assert_eq!((alone(true), alone(false)), (Outcome::Unknown, Outcome::LeftAsIs));
        // Held back, then posted by hand: shown, so followed as any other.
        let by_hand = FindingRecord { posted_by_hand: true, ..held(false) };
        assert_eq!(of(&outcomes(&[r(1, 0, "h1", vec![by_hand], None)], &state("merged", "h1")), 1, "f-1"), Outcome::LeftAsIs);
    }

    #[test]
    fn a_dismissed_finding_is_that_in_every_review_of_it_until_it_is_taken_back() {
        let held = FindingRecord { held_back: true, ..f("f-3", None) };
        let records = vec![
            r(1, 0, "h1", vec![f("f-1", Some("confirmed")), f("f-2", Some("confirmed")), held], None),
            r(2, 10, "h2", vec![f("f-1", Some("confirmed"))], up(1, false, vec![("f-1", e(1, "f-1"))], vec![e(1, "f-2")], vec![])),
        ];
        let by = |review: u128, id: &str, who: Option<&str>, at: i64| Dismissal { review_id: Uuid::from_u128(review), finding_id: id.into(), what: Dismissed { learning: Uuid::from_u128(at as u128), by: who.map(str::to_owned), at: t(at) } };
        let before = outcomes(&records, &state("open", "h2"));
        // Turned down on the follow-up's card, and again later on the first's: the first act counts.
        let mut o = before.clone();
        dismiss(&mut o, &[by(1, "f-1", Some("bob"), 30), by(2, "f-1", Some("ada"), 20), by(1, "f-3", None, 5), by(9, "f-1", None, 5)]);
        assert_eq!((of(&o, 1, "f-1"), of(&o, 2, "f-1"), of(&o, 1, "f-2")), (Outcome::Dismissed, Outcome::Dismissed, Outcome::Addressed));
        let x = &o[&(Uuid::from_u128(1), "f-1".to_string())];
        assert_eq!((x.dismissed.as_ref().unwrap().by.as_deref(), x.dismissed.as_ref().unwrap().learning), (Some("ada"), Uuid::from_u128(20)));
        assert!(x.why.starts_with("ada turned it down on "), "{}", x.why);
        // Held back from posting: unknown, as without it.
        assert_eq!(o[&(Uuid::from_u128(1), "f-3".to_string())], before[&(Uuid::from_u128(1), "f-3".to_string())]);
        // Even addressed, a dismissal is what is told; none leaves everything as it was.
        dismiss(&mut o, &[by(1, "f-2", None, 40)]);
        assert_eq!(of(&o, 1, "f-2"), Outcome::Dismissed);
        let mut same = before.clone();
        dismiss(&mut same, &[]);
        assert!(same == before);
    }

    #[test]
    fn counts_say_how_many_are_known() {
        let mut c = OutcomeCounts::default();
        for o in [Outcome::Addressed, Outcome::Unknown, Outcome::LeftAsIs, Outcome::StillThere, Outcome::Addressed, Outcome::Dismissed] {
            c.add(o);
        }
        assert_eq!(c, OutcomeCounts { addressed: 2, still_there: 1, left_as_is: 1, dismissed: 1, unknown: 1, known: 5, ..OutcomeCounts::default() });
    }
}
