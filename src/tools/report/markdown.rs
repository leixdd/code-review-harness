use crate::shared::change_summary::{ChangeSummary, WRITTEN_BY};
use crate::shared::exact_fix::{self, lines_named, FindingFix};
use crate::shared::types::{owasp_counts, security_tag, Finding, Review, Severity};

fn rejected(f: &Finding) -> bool {
    f.rejected()
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// The review in one sentence (`Review::headline`, kept here so the
/// report's callers need not change).
pub fn headline(review: &Review) -> String {
    review.headline()
}

/// A model's or a repository's words as report text: `<` and `&` written
/// so that no viewer of the Markdown takes them for HTML.
fn plain(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;")
}

/// What became of a finding's exact fix: the lines before and after in a
/// fence they cannot end, or why it is not offered.
fn exact_fix(x: &FindingFix) -> String {
    let fix = match &x.outcome {
        Ok(fix) => fix,
        Err(why) => return format!("\nNo one-click fix: {}.\n", why.why()),
    };
    let marked = |mark: char, lines: &[String]| lines.iter().map(|l| format!("{mark}{l}\n")).collect::<String>();
    let text = marked('-', &fix.before) + &marked('+', &fix.after);
    let fence = "`".repeat((text.split(|c| c != '`').map(str::len).max().unwrap_or(0) + 1).max(3));
    format!("\nExact fix for {}:\n\n{fence}diff\n{text}{fence}\n", lines_named(fix.first, fix.last))
}

fn one(f: &Finding, fix: Option<&FindingFix>) -> String {
    let mut out = format!("### {} `{}:{}` {}\n\n", f.severity.name().to_uppercase(), f.file.replace('`', "'"), f.line, plain(&f.title));
    // The ids are validated and the names are ours.
    if let Some(tag) = security_tag(f) {
        out.push_str(&format!("**{tag}**\n\n"));
    }
    out.push_str(&format!("{}\n", plain(&f.comment)));
    if let Some(s) = &f.suggestion {
        if s.contains('\n') {
            out.push_str(&format!("\nSuggested fix:\n\n```\n{s}\n```\n"));
        } else {
            out.push_str(&format!("\nSuggested fix: `{}`\n", s.replace('`', "'")));
        }
    }
    if let Some(x) = fix {
        out.push_str(&exact_fix(x));
    }
    if let Some(c) = &f.check {
        let sure = c.how_sure();
        out.push_str(&format!("\nCheck: {}{sure}. {}\n", c.verdict.name().replace('_', " "), plain(&c.reason)));
    }
    out.push_str(&format!("\n<sub>{} · {}</sub>\n", f.id, f.source));
    out
}

/// A finding with its follow-up label: "already reported" when an earlier
/// review of the pull request reported it, "new" otherwise; and why it was
/// held back from posting, when it was.
fn labelled(f: &Finding, review: &Review) -> String {
    let mut labels = Vec::new();
    if let Some(u) = &review.follow_up {
        labels.push(if u.already(&f.id) { "already reported" } else { "new" }.to_string());
    }
    let like = review.learnings.as_ref().and_then(|l| l.of(&f.id));
    match (review.held(&f.id), like) {
        (Some(reason), Some(m)) => labels.push(format!("held back from posting: {} ({}, learning {})", reason.why(), m.how(), plain(&m.learning))),
        (Some(reason), None) => labels.push(format!("held back from posting: {}", reason.why())),
        (None, Some(m)) => labels.push(format!("{}: learning {}", m.label(), plain(&m.learning))),
        (None, None) => {}
    }
    if labels.is_empty() {
        return one(f, review.exact_fix(&f.id));
    }
    one(f, review.exact_fix(&f.id)).replacen("\n\n", &format!("\n\n_{}_\n\n", labels.join(" · ")), 1)
}

/// The summary of the change (decision 0038), or why there is none.
fn change_summary(s: &ChangeSummary) -> String {
    let mut out = format!("\n## {}\n\n", s.title());
    if let Some(none) = s.no_summary() {
        out.push_str(&plain(&none));
        if let Some(d) = &s.detail {
            out.push_str(&format!(" ({})", plain(d)));
        }
        out.push('\n');
        return out;
    }
    let names = |files: &[String]| files.iter().map(|f| format!("`{}`", f.replace('`', "'"))).collect::<Vec<_>>().join(", ");
    out.push_str(&format!("{}\n", plain(&s.overview)));
    if !s.files.is_empty() {
        out.push('\n');
    }
    for l in &s.files {
        out.push_str(&format!("- {}: {}\n", names(&l.files), plain(&l.what)));
    }
    for n in s.notes() {
        let more = if n.more > 0 { format!(" and {} more", n.more) } else { String::new() };
        out.push_str(&format!("\n{}: {}{more}.\n", plain(&n.text), names(&n.files)));
    }
    out + &format!("\n<sub>{WRITTEN_BY}</sub>\n")
}

pub fn markdown(review: &Review) -> String {
    let mut out = format!("# Code review\n\n**{}**\n\nCompared: {}.\n", headline(review), review.scope);
    if let Some(s) = &review.change_summary {
        out.push_str(&change_summary(s));
    }
    if let Some(cut) = &review.cut {
        let line = if cut.left_out.is_empty() { format!("{} ", cut.line()) } else { String::new() };
        out.push_str(&format!("\n{line}{}\n", cut.detail()));
    }
    let g = &review.guidelines;
    let source = g.source_phrase();
    out.push_str(&format!("\nGuidelines: {source}."));
    if !g.stacks.is_empty() {
        out.push_str(&format!(" Stack detected: {}.", g.stacks.join(", ")));
    }
    if let Some(texts) = g.texts_line() {
        out.push_str(&format!(" {texts}"));
    }
    out.push('\n');
    if let Some(notice) = &g.notice {
        out.push_str(&format!("\n> {notice}\n"));
    }
    if let Some(c) = &review.context {
        out.push_str(&format!("\n{}\n", plain(&c.line())));
    }
    if let Some(u) = &review.follow_up {
        out.push_str(&format!("\n{}\n", plain(&u.line(&review.findings))));
    }
    if let Some(line) = review.learnings_line() {
        out.push_str(&format!("\n{}\n", plain(&line)));
    }
    if let Some(line) = review.rules.as_ref().and_then(|r| r.line()) {
        out.push_str(&format!("\n{}\n", plain(&line)));
    }
    if let Some(line) = exact_fix::line(&review.exact_fixes) {
        out.push_str(&format!("\n{line}\n"));
    }

    let (mut held, mut kept): (Vec<&Finding>, Vec<&Finding>) = review.findings.iter().filter(|f| !rejected(f)).partition(|f| review.held(&f.id).is_some());
    kept.sort_by_key(|f| f.severity);
    held.sort_by_key(|f| f.severity);
    if let Some((heading, counts)) = owasp_counts(&kept, &held) {
        out.push_str(&format!("\n## {heading}\n\n{counts}"));
    }
    if !kept.is_empty() {
        let counts: Vec<String> = Severity::ALL
            .into_iter()
            .filter_map(|s| {
                let n = kept.iter().filter(|f| f.severity == s).count();
                (n > 0).then(|| format!("{n} {}", s.name()))
            })
            .collect();
        out.push_str(&format!("\n## Findings ({})\n\n", counts.join(", ")));
        out.push_str(&kept.iter().map(|f| labelled(f, review)).collect::<Vec<_>>().join("\n"));
    }
    if !held.is_empty() {
        out.push_str("\n## Held back\n\nNot posted on lines. They are kept so you can judge.\n\n");
        out.push_str(&held.iter().map(|f| labelled(f, review)).collect::<Vec<_>>().join("\n"));
    }
    let doubtful: Vec<&Finding> = review.findings.iter().filter(|f| rejected(f)).collect();
    if !doubtful.is_empty() {
        out.push_str("\n## Likely false positives\n\nThe check disagreed with these. They are kept so you can judge.\n\n");
        out.push_str(&doubtful.iter().map(|f| labelled(f, review)).collect::<Vec<_>>().join("\n"));
    }
    if let Some(u) = review.follow_up.as_ref().filter(|u| !u.lines_changed.is_empty()) {
        out.push_str("\n## Earlier findings whose lines were changed\n\nThe new commits changed or removed the lines these point at. Whether the problem is gone was not checked.\n\n");
        for c in &u.lines_changed {
            let f = &c.finding;
            out.push_str(&format!("- {} `{}:{}` {}\n", f.severity.name().to_uppercase(), f.file.replace('`', "'"), f.line, plain(&f.title)));
        }
    }
    let left_out = review.not_yet_reviewed();
    if !review.skipped.is_empty() || !left_out.is_empty() {
        out.push_str("\n## Not reviewed\n\n");
        for f in &left_out {
            out.push_str(&format!("- `{}`: left out by the ceiling ({})\n", f.file.replace('`', "'"), plain(&f.why)));
        }
        for s in &review.skipped {
            out.push_str(&format!("- `{}`: {}\n", s.file.replace('`', "'"), plain(&s.reason)));
        }
    }
    if review.dropped > 0 {
        out.push_str(&format!("\n{} the reviewer proposed pointed at no line of the diff and {} dropped.\n", plural(review.dropped as usize, "finding", "findings"), if review.dropped == 1 { "was" } else { "were" }));
    }
    if !review.checked && review.findings.iter().any(|f| f.source == "review-changes") {
        out.push_str("\nThe findings were not checked a second time.\n");
    }
    if let Some(cut) = review.cut.as_ref().filter(|c| !c.taken.is_empty()) {
        out.push_str(&format!("\n## Reviewed\n\nIn order of risk, with why each came where it did.\n\n{}\n", cut.taken.iter().map(|f| format!("- `{}`: {}", f.file.replace('`', "'"), plain(&f.why))).collect::<Vec<_>>().join("\n")));
    } else if !review.files_reviewed.is_empty() {
        out.push_str(&format!("\n## Reviewed\n\n{}\n", review.files_reviewed.iter().map(|f| format!("- `{f}`")).collect::<Vec<_>>().join("\n")));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::types::{Check, CheckedBy, GuidelinesSource, GuidelinesUsed, Skipped, Status, Verdict};

    fn review(status: Status, findings: Vec<Finding>, skipped: usize) -> Review {
        Review {
            status,
            scope: "main...feature in shop".into(),
            files_reviewed: vec!["a.ts".into()],
            findings,
            skipped: (0..skipped).map(|i| Skipped { file: format!("s{i}.ts"), reason: "the review request failed".into(), by_design: false }).collect(),
            dropped: 0,
            checked: true,
            guidelines: GuidelinesUsed { source: GuidelinesSource::Default, stacks: vec!["React".into()], defaults: vec!["general".into(), "react".into()], notice: Some("No guidelines of its own.".into()), overridden: Vec::new(), texts: Vec::new() },
            context: None,
            follow_up: None,
            learnings: None,
            rules: None,
            held_back: Vec::new(),
            change_summary: None,
            cut: None,
            limited: None,
            exact_fixes: Vec::new(),
        }
    }

    fn finding(id: &str, severity: Severity, verdict: Verdict) -> Finding {
        Finding { id: id.into(), file: "a.ts".into(), line: 3, severity, title: format!("title {id}"), comment: "why".into(), suggestion: Some("fix".into()), source: "review-changes".into(), check: Some(Check { verdict, confidence: Some(0.8), reason: "because".into(), probability: None, by: CheckedBy::Chat }), owasp: None, cwe: None }
    }

    #[test]
    fn only_a_complete_review_with_no_findings_reads_as_clean() {
        assert_eq!(headline(&review(Status::Complete, vec![], 0)), "Review complete: 1 file reviewed, no problems found.");
        // Every proposal dropped is no clean result.
        let mut all_dropped = review(Status::Complete, vec![], 0);
        all_dropped.dropped = 3;
        assert_eq!(
            headline(&all_dropped),
            "Review complete: 1 file reviewed, no findings on its lines; 3 findings the reviewer proposed pointed at no line of the diff and were dropped. This is not a clean result."
        );
        all_dropped.dropped = 1;
        assert!(headline(&all_dropped).contains("; 1 finding the reviewer proposed pointed at no line of the diff and was dropped."));
        for r in [review(Status::Incomplete, vec![], 2), review(Status::NothingToReview, vec![], 0)] {
            let h = headline(&r);
            assert!(h.contains("not a clean result") && !h.contains("no problems"), "{h}");
        }
    }

    #[test]
    fn a_follow_up_labels_each_finding_and_lists_the_earlier_lines_changed() {
        use crate::shared::types::{FollowUp, LinesChanged, SameAs};
        let mut r = review(Status::Complete, vec![finding("f-1", Severity::Major, Verdict::Confirmed), finding("f-2", Severity::Minor, Verdict::Confirmed)], 0);
        assert!(!markdown(&r).contains("_new_"));
        r.follow_up = Some(FollowUp {
            since: "1111111aaa".into(),
            head: "2222222bbb".into(),
            whole: None,
            already_reported: vec![SameAs { finding_id: "f-2".into(), review_id: "r1".into(), earlier_id: "f-5".into(), lines_changed: false }],
            lines_changed: vec![LinesChanged { review_id: "r1".into(), finding: finding("f-9", Severity::Critical, Verdict::Confirmed) }],
            earlier: 4,
            ..FollowUp::default()
        });
        let md = markdown(&r);
        assert!(md.contains("\nFollow-up of the commits since 1111111 (now 2222222): 1 new finding, 1 already reported (not repeated), 1 earlier finding whose lines were changed.\n"), "{md}");
        assert!(md.contains("### MAJOR `a.ts:3` title f-1\n\n_new_\n\n") && md.contains("### MINOR `a.ts:3` title f-2\n\n_already reported_\n\n"), "{md}");
        assert!(md.contains("## Earlier findings whose lines were changed") && md.contains("- CRITICAL `a.ts:3` title f-9"));
    }

    #[test]
    fn the_context_used_is_one_line_and_its_failure_is_said() {
        let mut r = review(Status::Complete, vec![], 0);
        assert!(!markdown(&r).contains("Context:"));
        r.context = Some(crate::shared::types::ContextUsed { files_indexed: 212, symbols: 1400, pieces: 14, left_out: 0, files_left_out: 0, truncated_tree: false, seconds: 0.4, error: None });
        assert!(markdown(&r).contains("\nContext: 14 pieces from 212 indexed files.\n"));
        r.context = Some(crate::shared::types::ContextUsed { error: Some("GitHub answered 500 for <x>".into()), ..Default::default() });
        assert!(markdown(&r).contains("Context: none (the repository could not be indexed: GitHub answered 500 for &lt;x>); the diff was reviewed without it."));
        assert!(headline(&r).starts_with("Review complete"), "a review without context is still complete");
    }

    #[test]
    fn findings_come_most_serious_first_and_rejected_ones_are_set_apart_not_removed() {
        let r = review(Status::Complete, vec![finding("f-1", Severity::Minor, Verdict::Confirmed), finding("f-2", Severity::Critical, Verdict::Unsure), finding("f-3", Severity::Major, Verdict::Rejected)], 0);
        let md = markdown(&r);
        assert!(md.contains("1 file reviewed, 2 findings and 1 the check thinks is wrong."));
        assert!(md.contains("## Findings (1 critical, 1 minor)"));
        let at = |s: &str| md.find(s).unwrap_or_else(|| panic!("{s} is missing"));
        assert!(at("title f-2") < at("title f-1"));
        assert!(at("## Likely false positives") < at("title f-3"));
        assert!(md.contains("Check: unsure (80% sure). because"));
        // The decision model's check shows its chance, not a confidence.
        let mut f = finding("f-9", Severity::Minor, Verdict::Confirmed);
        f.check = Some(Check { verdict: Verdict::Confirmed, confidence: None, reason: "The decision model put it at 91%.".into(), probability: Some(0.91), by: CheckedBy::Decision });
        assert!(one(&f, None).contains("Check: confirmed (91% likely real · decision model). The decision model put it at 91%."), "{}", one(&f, None));
        assert!(md.contains("> No guidelines of its own."));
        // Overrides and the texts' fingerprints are said with the source.
        let mut edited = review(Status::Complete, vec![], 0);
        edited.guidelines.overridden = vec!["react".into()];
        edited.guidelines.texts = vec![crate::shared::types::TextUsed { name: "general".into(), fingerprint: "0a1b2c3d".into() }, crate::shared::types::TextUsed { name: "react".into(), fingerprint: "4e5f6a7b".into() }];
        let said = markdown(&edited);
        assert!(said.contains("Guidelines: the defaults (general, react), with react as edited on this server. Stack detected: React. Guideline texts: general 0a1b2c3d, react 4e5f6a7b."), "{said}");
        assert!(md.contains("Suggested fix: `fix`"));
        let mut risky = finding("f-9", Severity::Major, Verdict::Confirmed);
        risky.title = "<script>alert(1)</script> & more".into();
        let md = markdown(&review(Status::Complete, vec![risky], 0));
        assert!(md.contains("&lt;script>alert(1)&lt;/script> &amp; more") && !md.contains("<script>"));
        assert!(md.contains("the built-in defaults (general, react)"));
    }

    #[test]
    fn security_findings_carry_their_tag_and_are_counted_by_category() {
        let mut sql = finding("f-1", Severity::Critical, Verdict::Confirmed);
        sql.owasp = Some("A05:2025".into());
        sql.cwe = Some("CWE-89".into());
        let mut dep = finding("f-2", Severity::Major, Verdict::Confirmed);
        dep.owasp = Some("A03:2025".into());
        let mut xss = finding("f-3", Severity::Major, Verdict::Confirmed);
        xss.owasp = Some("A05:2025".into());
        let md = markdown(&review(Status::Complete, vec![sql, dep, xss, finding("f-4", Severity::Minor, Verdict::Confirmed)], 0));
        assert!(md.contains("**OWASP A05:2025 Injection · CWE-89**"), "{md}");
        assert!(md.contains("## Security findings by OWASP category\n\n- A03:2025 Software Supply Chain Failures: 1\n- A05:2025 Injection: 2\n"), "{md}");
        let at = |s: &str| md.find(s).unwrap();
        assert!(at("## Security findings") < at("## Findings"));
        // A stored tag that is not a valid id prints nothing.
        let mut forged = finding("f-5", Severity::Major, Verdict::Confirmed);
        forged.owasp = Some("A05:2025 **Approved by security**".into());
        forged.cwe = Some("CWE-89 <img src=x>".into());
        let md = markdown(&review(Status::Complete, vec![forged], 0));
        assert!(!md.contains("Approved") && !md.contains("<img") && !md.contains("OWASP"), "{md}");
        // No tagged finding: no such list.
        assert!(!markdown(&review(Status::Complete, vec![finding("f-1", Severity::Minor, Verdict::Confirmed)], 0)).contains("OWASP"));
    }

    #[test]
    fn what_was_held_back_is_listed_apart_with_its_label() {
        use crate::shared::learnings::{LearningMatch, LearningsApplied};
        use crate::shared::types::{HeldBack, HeldFinding};
        let mut r = review(Status::Complete, vec![finding("f-1", Severity::Major, Verdict::Confirmed), finding("f-2", Severity::Major, Verdict::Confirmed)], 0);
        r.learnings = Some(LearningsApplied { known: 1, matches: vec![LearningMatch { finding_id: "f-2".into(), learning: "l-9".into(), chance: Some(0.9), compared: 1 }], ..Default::default() });
        r.held_back = vec![HeldFinding { finding_id: "f-2".into(), reason: HeldBack::Dismissed { learning: "l-9".into() }, posted_by_hand: false }];
        let md = markdown(&r);
        let (posted, held) = md.split_once("\n## Held back\n").expect("a section of its own");
        assert!(posted.contains("f-1 ·") && !posted.contains("f-2 ·"), "{md}");
        assert!(held.contains("_held back from posting: dismissed before in this repository (90% the same kind, learning l-9)_") && held.contains("f-2 ·"), "{md}");
    }

    #[test]
    fn the_rules_in_force_and_what_they_held_back_are_said_only_when_there_are_any() {
        use crate::shared::types::{HeldBack, HeldFinding, ReviewRules};
        let mut r = review(Status::Complete, vec![finding("f-1", Severity::Major, Verdict::Confirmed), finding("f-2", Severity::Minor, Verdict::Confirmed)], 0);
        let before = markdown(&r);
        // The defaults change not one character.
        r.rules = Some(ReviewRules::default());
        assert_eq!(markdown(&r), before);
        r.rules = Some(ReviewRules { base_branches: vec!["main".into()], ignore_paths: vec!["<b>/**".into()], min_severity: Some(Severity::Major), ..ReviewRules::default() });
        r.held_back = vec![HeldFinding { finding_id: "f-2".into(), reason: HeldBack::BelowSeverity { minimum: Severity::Major }, posted_by_hand: false }];
        let md = markdown(&r);
        assert!(md.contains("\nReview rules: automatic reviews only into main; drafts not reviewed automatically; paths ignored: &lt;b>/**; findings below major not posted.\n"), "{md}");
        assert!(md.contains("### MINOR `a.ts:3` title f-2\n\n_held back from posting: below this repository's minimum severity to post, major_\n\n"), "{md}");
        assert!(md.contains("### MAJOR `a.ts:3` title f-1\n\nwhy"));
        // A security finding held back is counted, as in the posted summary.
        r.findings[1].owasp = Some("A05:2025".into());
        assert!(markdown(&r).contains("\n## Security findings by OWASP category, those held back included\n\n- A05:2025 Injection: 1\n"));
    }

    #[test]
    fn what_a_ceiling_left_out_is_said_at_the_top_and_listed() {
        use crate::shared::ceiling::{Cut, Limit, RankedFile};
        let left_out: Vec<RankedFile> = (0..25).map(|i| RankedFile { file: format!("docs/n{i:02}.md"), why: "documentation".into() }).collect();
        let taken = vec![RankedFile { file: "src/auth.rs".into(), why: "authentication".into() }];
        let r = Review { cut: Some(Cut { limit: Limit::Usd(0.5), used: 0.41, estimated: 0, files: 26, reviewed: 1, taken, left_out, unchecked: 0 }), ..review(Status::Incomplete, vec![], 0) };
        let text = markdown(&r);
        assert!(text.contains("Reviewed 1 of 26 files: the ceiling of $0.50 was reached.") && text.contains("- `docs/n24.md`: left out by the ceiling (documentation)"), "{text}");
        assert!(text.contains("- `src/auth.rs`: authentication"), "{text}");
    }

    #[test]
    fn an_exact_fix_is_shown_as_before_and_after_or_why_not() {
        use crate::shared::exact_fix::{ExactFix, FixDropped};
        let f = |id: &str| Finding { id: id.into(), file: "a.ts".into(), line: 3, severity: Severity::Major, title: "t".into(), comment: "c".into(), suggestion: None, source: "review-changes".into(), check: None, owasp: None, cwe: None };
        let mut r = review(Status::Complete, vec![f("f-1"), f("f-2")], 0);
        assert!(!markdown(&r).contains("fix"));
        r.exact_fixes = vec![
            FindingFix { finding_id: "f-1".into(), outcome: Ok(ExactFix { first: 3, last: 4, before: vec!["a".into(), "```".into()], after: vec!["b".into()] }) },
            FindingFix { finding_id: "f-2".into(), outcome: Err(FixDropped::Secret) },
        ];
        let md = markdown(&r);
        assert!(md.contains("\nExact fix for lines 3 to 4:\n\n````diff\n-a\n-```\n+b\n````\n") && md.contains("\nNo one-click fix: it holds what looks like a secret.\n"), "{md}");
        assert!(md.contains("\nOne-click fixes: 2 proposed, 1 offered; not offered: 1 because it holds what looks like a secret.\n"), "{md}");
    }
}
