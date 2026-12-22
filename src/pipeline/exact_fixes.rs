//! The exact fixes of a run (decision 0042): whether they are asked for,
//! which of those proposed may be offered (`check_fix`, with the secret
//! scan handed in), and the same checks on one a person edited.

use crate::shared::exact_fix::{lines_of, text_of, FindingFix, FixDropped, ProposedFix};
use crate::shared::types::{DiffFile, Finding, ReviewRules, Verdict};
use crate::tools::check_finding::Fixes;
use crate::tools::post_review::{DraftComment, DraftFix};
use crate::tools::{check_fix, scan_secrets};
use std::collections::BTreeSet;

/// A proposed fix by its finding's place in the run's list; `None`: it
/// could not be read.
pub(super) type Proposed = Vec<(usize, Option<ProposedFix>)>;

/// Whether this run asks for them: the repository's switch, on where there
/// are no rules (the command line, a pasted diff, the evaluation).
pub(super) fn wanted(rules: Option<&ReviewRules>) -> bool {
    rules.is_none_or(|r| r.one_click_fixes)
}

fn has_secret(lines: &[String]) -> bool {
    scan_secrets::redact_lines(&mut lines.to_vec()) > 0
}

/// What becomes of each proposed fix, before the second look. `sent`: the
/// parts of the diff the model was shown, redacted. `not_plain`: files
/// whose lines a block could not replace as they are (`split_diff`).
pub(super) fn judge(proposed: Proposed, findings: &[Finding], sent: &[DiffFile], not_plain: &BTreeSet<String>) -> Vec<FindingFix> {
    let one = |(n, fix): (usize, Option<ProposedFix>)| {
        let f = findings.get(n)?;
        let judged = match fix {
            None => Err(FixDropped::Unreadable),
            Some(p) => check_fix::check(&p, &f.file, f.line, sent, !not_plain.contains(&f.file), &has_secret),
        };
        Some(FindingFix { finding_id: f.id.clone(), outcome: judged })
    };
    proposed.into_iter().filter_map(one).collect()
}

/// The kept ones as the second look is shown them.
pub(super) fn for_the_check(fixes: &[FindingFix]) -> Fixes {
    fixes.iter().filter_map(|x| Some((x.finding_id.clone(), x.fix()?.clone()))).collect()
}

/// Only a confirmed finding's fix is offered: the others keep it in words.
pub(super) fn only_confirmed(fixes: &mut [FindingFix], findings: &[Finding]) {
    for x in fixes.iter_mut().filter(|x| x.fix().is_some()) {
        let verdict = findings.iter().find(|f| f.id == x.finding_id).and_then(|f| f.check.as_ref()).map(|c| c.verdict);
        if verdict != Some(Verdict::Confirmed) {
            x.outcome = Err(FixDropped::NotConfirmed);
        }
    }
}

/// Why a comment without a drafted block gets none by hand: the lines of
/// one come from the review, and a repository may have them switched off.
pub fn no_fix(comment: &DraftComment) -> String {
    format!("{} has no one-click fix to edit.", comment.finding_id)
}

/// A person's own text for a drafted block, through the checks a model's
/// goes through; its lines cannot be changed. The error is a sentence.
pub fn edit_fix(comment: &DraftComment, text: &str) -> Result<DraftFix, String> {
    let fix = comment.fix.as_ref().ok_or_else(|| no_fix(comment))?;
    // A browser's text field may send Windows line breaks.
    let after = lines_of(&text.replace("\r\n", "\n"));
    check_fix::check_text(&comment.path, &fix.before, &after, &has_secret)
        .map_err(|why| format!("The one-click fix for {}:{} cannot be posted: {}. Change it, or post it in words.", comment.path, comment.line, why.why()))?;
    Ok(DraftFix { text: text_of(&after), ..fix.clone() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_edited_fix_passes_the_same_checks_and_keeps_its_lines() {
        let fix = DraftFix { first: 3, last: 4, before: vec!["a".into(), "b".into()], text: "c".into(), prose: String::new() };
        let c = DraftComment { finding_id: "f-1".into(), path: "a.ts".into(), line: 3, body: "x".into(), fix: Some(fix.clone()) };
        assert_eq!(edit_fix(&c, "d\r\ne\r\n").unwrap(), DraftFix { text: "d\ne".into(), ..fix.clone() });
        assert_eq!(edit_fix(&c, "").unwrap().text, "");
        let key = format!("key = \"AKIA{}\"", "Q7RZT2MWXJ4LPN8V");
        for (text, says) in [("a\nb", "say already"), (key.as_str(), "secret"), ("x\u{202E}", "cannot be seen"), ("[REDACTED]", "taken out")] {
            let e = edit_fix(&c, text).unwrap_err();
            assert!(e.contains(says) && e.starts_with("The one-click fix for a.ts:3 cannot be posted: ") && !e.contains("AKIA"), "{e}");
        }
        assert!(edit_fix(&DraftComment { path: ".github/workflows/a.yml".into(), ..c.clone() }, "d").is_err());
        assert!(edit_fix(&DraftComment { fix: None, ..c }, "d").is_err());
    }
}
