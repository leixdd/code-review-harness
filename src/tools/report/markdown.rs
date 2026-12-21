use crate::shared::types::{Finding, GuidelinesSource, Review, Severity, Status, Verdict};

fn rejected(f: &Finding) -> bool {
    f.check.as_ref().is_some_and(|c| c.verdict == Verdict::Rejected)
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// The review in one sentence: how it ended and what it found. Only a
/// complete review with no findings says the code came back clean.
pub fn headline(review: &Review) -> String {
    let kept = review.findings.iter().filter(|f| !rejected(f)).count();
    let doubtful = review.findings.len() - kept;
    let files = plural(review.files_reviewed.len(), "file", "files");
    let found = if review.findings.is_empty() {
        "no findings".to_string()
    } else if doubtful == 0 {
        plural(kept, "finding", "findings")
    } else {
        format!("{} and {} the check thinks {} wrong", plural(kept, "finding", "findings"), doubtful, if doubtful == 1 { "is" } else { "are" })
    };
    match review.status {
        Status::Complete if review.findings.is_empty() => format!("Review complete: {files} reviewed, no problems found."),
        Status::Complete => format!("Review complete: {files} reviewed, {found}."),
        Status::Incomplete => format!(
            "Review incomplete: {files} reviewed, {found}; {} could not be reviewed. This is not a clean result.",
            plural(review.skipped.iter().filter(|s| !s.by_design).count(), "part", "parts")
        ),
        Status::NothingToReview if review.findings.is_empty() => "Nothing was reviewed: the diff holds no reviewable changes. This is not a clean result.".to_string(),
        Status::NothingToReview => format!("Nothing was sent for review (no reviewable changes), but the local checks made {found}. This is not a clean result."),
    }
}

/// A model's or a repository's words as report text: `<` and `&` written
/// so that no viewer of the Markdown takes them for HTML.
fn plain(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;")
}

fn one(f: &Finding) -> String {
    let mut out = format!("### {} `{}:{}` {}\n\n{}\n", f.severity.name().to_uppercase(), f.file.replace('`', "'"), f.line, plain(&f.title), plain(&f.comment));
    if let Some(s) = &f.suggestion {
        if s.contains('\n') {
            out.push_str(&format!("\nSuggested fix:\n\n```\n{s}\n```\n"));
        } else {
            out.push_str(&format!("\nSuggested fix: `{}`\n", s.replace('`', "'")));
        }
    }
    if let Some(c) = &f.check {
        let sure = c.confidence.map(|x| format!(" ({:.0}% sure)", x * 100.0)).unwrap_or_default();
        out.push_str(&format!("\nCheck: {}{sure}. {}\n", c.verdict.name().replace('_', " "), plain(&c.reason)));
    }
    out.push_str(&format!("\n<sub>{} · {}</sub>\n", f.id, f.source));
    out
}

pub fn markdown(review: &Review) -> String {
    let mut out = format!("# Code review\n\n**{}**\n\nCompared: {}.\n", headline(review), review.scope);
    let g = &review.guidelines;
    let source = match g.source {
        GuidelinesSource::Request => "given with the request".to_string(),
        GuidelinesSource::Repository => "the repository's own".to_string(),
        GuidelinesSource::Default => format!("the built-in defaults ({})", g.defaults.join(", ")),
    };
    out.push_str(&format!("\nGuidelines: {source}."));
    if !g.stacks.is_empty() {
        out.push_str(&format!(" Stack detected: {}.", g.stacks.join(", ")));
    }
    out.push('\n');
    if let Some(notice) = &g.notice {
        out.push_str(&format!("\n> {notice}\n"));
    }

    let mut kept: Vec<&Finding> = review.findings.iter().filter(|f| !rejected(f)).collect();
    kept.sort_by_key(|f| f.severity);
    if !kept.is_empty() {
        let counts: Vec<String> = Severity::ALL
            .into_iter()
            .filter_map(|s| {
                let n = kept.iter().filter(|f| f.severity == s).count();
                (n > 0).then(|| format!("{n} {}", s.name()))
            })
            .collect();
        out.push_str(&format!("\n## Findings ({})\n\n", counts.join(", ")));
        out.push_str(&kept.iter().map(|f| one(f)).collect::<Vec<_>>().join("\n"));
    }
    let doubtful: Vec<&Finding> = review.findings.iter().filter(|f| rejected(f)).collect();
    if !doubtful.is_empty() {
        out.push_str("\n## Likely false positives\n\nThe check disagreed with these. They are kept so you can judge.\n\n");
        out.push_str(&doubtful.iter().map(|f| one(f)).collect::<Vec<_>>().join("\n"));
    }
    if !review.skipped.is_empty() {
        out.push_str("\n## Not reviewed\n\n");
        for s in &review.skipped {
            out.push_str(&format!("- `{}`: {}\n", s.file.replace('`', "'"), plain(&s.reason)));
        }
    }
    if review.dropped > 0 {
        out.push_str(&format!("\n{} the reviewer proposed pointed at no line of the diff and {} dropped.\n", plural(review.dropped as usize, "finding", "findings"), if review.dropped == 1 { "was" } else { "were" }));
    }
    if !review.checked && review.findings.iter().any(|f| f.source != "scan-secrets") {
        out.push_str("\nThe findings were not checked a second time.\n");
    }
    if !review.files_reviewed.is_empty() {
        out.push_str(&format!("\n## Reviewed\n\n{}\n", review.files_reviewed.iter().map(|f| format!("- `{f}`")).collect::<Vec<_>>().join("\n")));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::types::{Check, GuidelinesUsed, Skipped};

    fn review(status: Status, findings: Vec<Finding>, skipped: usize) -> Review {
        Review {
            status,
            scope: "main...feature in shop".into(),
            files_reviewed: vec!["a.ts".into()],
            findings,
            skipped: (0..skipped).map(|i| Skipped { file: format!("s{i}.ts"), reason: "the review request failed".into(), by_design: false }).collect(),
            dropped: 0,
            checked: true,
            guidelines: GuidelinesUsed { source: GuidelinesSource::Default, stacks: vec!["React".into()], defaults: vec!["general".into(), "react".into()], notice: Some("No guidelines of its own.".into()) },
        }
    }

    fn finding(id: &str, severity: Severity, verdict: Verdict) -> Finding {
        Finding { id: id.into(), file: "a.ts".into(), line: 3, severity, title: format!("title {id}"), comment: "why".into(), suggestion: Some("fix".into()), source: "review-changes".into(), check: Some(Check { verdict, confidence: Some(0.8), reason: "because".into() }) }
    }

    #[test]
    fn only_a_complete_review_with_no_findings_reads_as_clean() {
        assert_eq!(headline(&review(Status::Complete, vec![], 0)), "Review complete: 1 file reviewed, no problems found.");
        for r in [review(Status::Incomplete, vec![], 2), review(Status::NothingToReview, vec![], 0)] {
            let h = headline(&r);
            assert!(h.contains("not a clean result") && !h.contains("no problems"), "{h}");
        }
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
        assert!(md.contains("> No guidelines of its own."));
        assert!(md.contains("Suggested fix: `fix`"));
        let mut risky = finding("f-9", Severity::Major, Verdict::Confirmed);
        risky.title = "<script>alert(1)</script> & more".into();
        let md = markdown(&review(Status::Complete, vec![risky], 0));
        assert!(md.contains("&lt;script>alert(1)&lt;/script> &amp; more") && !md.contains("<script>"));
        assert!(md.contains("the built-in defaults (general, react)"));
    }
}
