use crate::shared::types::{DiffFile, FileStatus, Finding, LineKind};

/// How far apart (in lines, after moving the earlier finding through the
/// diff) two findings may be and still be the same.
pub const NEAR_LINES: u32 = 3;
/// The same when the lines could not be moved (history rewritten: no diff
/// between the two heads).
pub const WIDE_LINES: u32 = 15;
/// The least title similarity (shared words over all words) for two
/// findings to be the same.
pub const SAME_TITLE: f64 = 0.5;
/// The least title similarity when both carry the same CWE or OWASP tag.
pub const SAME_TITLE_WITH_TAG: f64 = 0.25;

/// What is known of the changes between the earlier head and the new one.
#[derive(Debug, Clone, Copy)]
pub enum Changes<'a> {
    /// The diff from the earlier head to the new one, parsed.
    Diff(&'a [DiffFile]),
    /// None (the history was rewritten, or the comparison failed): lines
    /// are not moved, and a wider distance is allowed.
    Unknown,
}

/// Where an earlier finding is at the new head.
#[derive(Debug, Clone, PartialEq)]
pub struct Moved {
    /// Its file at the new head (after a rename); `None` when the file was
    /// deleted.
    pub path: Option<String>,
    /// Its line at the new head (for a changed line: the first line that
    /// replaced it, or the nearest one left).
    pub line: u32,
    /// The diff changed or removed its line, or deleted its file.
    pub changed: bool,
}

/// The answer: indexes into the new and the earlier findings.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Matched {
    /// `(new, earlier)`: the new finding is the same as the earlier one.
    /// Each finding is in at most one pair.
    pub same: Vec<(usize, usize)>,
    /// Earlier findings whose line the diff changed or removed (or whose
    /// file it deleted), not found again: "addressed?". A statement about
    /// the lines; never a claim that the problem is fixed.
    pub lines_changed: Vec<usize>,
    /// Each earlier finding at the new head, in the earlier order.
    pub moved: Vec<Moved>,
}

/// Words that say nothing about which problem a title names.
const STOP: &[&str] = &[
    "the", "and", "for", "with", "from", "into", "this", "that", "not", "are", "was", "can", "may", "could", "should", "when", "without", "its", "but", "use", "used", "uses", "using", "via", "has", "have",
    "missing", "possible", "potential", "issue", "problem",
];

/// A title's words: lower case, letters and digits, three or more long,
/// the plainest endings taken off (`queries` and `query`, `checked` and
/// `check` are one word), words that say nothing left out.
fn words(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in text.split(|c: char| !c.is_alphanumeric()).filter(|w| w.chars().count() >= 3) {
        let w = w.to_lowercase();
        if STOP.contains(&w.as_str()) {
            continue;
        }
        let stem = if let Some(s) = w.strip_suffix("ies").filter(|s| s.len() >= 3) {
            format!("{s}y")
        } else if let Some(s) = w.strip_suffix("ing").filter(|s| s.len() >= 4) {
            s.to_string()
        } else if let Some(s) = w.strip_suffix("ed").filter(|s| s.len() >= 4) {
            s.to_string()
        } else if let Some(s) = w.strip_suffix('s').filter(|s| s.len() >= 3 && !s.ends_with('s')) {
            s.to_string()
        } else {
            w
        };
        if !out.contains(&stem) {
            out.push(stem);
        }
    }
    out
}

/// How alike two titles are: the words they share over all their words
/// (0 to 1). Two titles with no words are not alike.
pub fn similarity(a: &str, b: &str) -> f64 {
    let (a, b) = (words(a), words(b));
    let shared = a.iter().filter(|w| b.contains(w)).count();
    let all = a.len() + b.len() - shared;
    if all == 0 {
        0.0
    } else {
        shared as f64 / all as f64
    }
}

/// Where `f` (a finding at the earlier head) is at the new head.
fn moved(f: &Finding, changes: Changes) -> Moved {
    let unchanged = Moved { path: Some(f.file.clone()), line: f.line, changed: false };
    let Changes::Diff(files) = changes else { return unchanged };
    let Some(file) = files.iter().find(|d| d.status != FileStatus::Added && d.old_path.as_deref().unwrap_or(&d.path) == f.file) else {
        return unchanged;
    };
    if file.status == FileStatus::Deleted {
        return Moved { path: None, line: f.line, changed: true };
    }
    let path = Some(file.path.clone());
    let mut offset: i64 = 0;
    for h in &file.hunks {
        let old_count = h.lines.iter().filter(|l| l.old.is_some()).count() as u32;
        let new_count = h.lines.iter().filter(|l| l.new.is_some()).count() as i64;
        let first_old = h.lines.iter().find_map(|l| l.old).unwrap_or(h.old_start);
        if old_count > 0 && f.line < first_old || old_count == 0 && f.line <= h.old_start {
            break;
        }
        if let Some(k) = h.lines.iter().position(|l| l.old == Some(f.line)) {
            let l = &h.lines[k];
            if l.kind == LineKind::Context {
                return Moved { path, line: l.new.unwrap_or(f.line), changed: false };
            }
            // Removed: the first line after it on the new side replaced it;
            // else the nearest new line before it.
            let after = h.lines[k..].iter().find_map(|l| l.new);
            let before = h.lines[..k].iter().rev().find_map(|l| l.new);
            let line = after.or(before).unwrap_or_else(|| (i64::from(f.line) + offset).max(1) as u32);
            return Moved { path, line, changed: true };
        }
        offset += new_count - i64::from(old_count);
    }
    Moved { path, line: (i64::from(f.line) + offset).max(1) as u32, changed: false }
}

/// The CWE or OWASP tag two findings share, if any.
fn same_tag(a: &Finding, b: &Finding) -> bool {
    (a.cwe.is_some() && a.cwe == b.cwe) || (a.owasp.is_some() && a.owasp == b.owasp)
}

/// Normalised title: its words in order, for "the same title".
fn plain(title: &str) -> String {
    title.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect::<Vec<_>>().join(" ")
}

/// Which new findings an earlier review already reported (see the
/// README for the rule), which earlier lines the changes touched, and
/// where each earlier finding is now. Pure.
pub fn match_findings(new: &[Finding], earlier: &[Finding], changes: Changes) -> Matched {
    let moved: Vec<Moved> = earlier.iter().map(|e| moved(e, changes)).collect();
    let near = match changes {
        Changes::Diff(_) => NEAR_LINES,
        Changes::Unknown => WIDE_LINES,
    };
    // Every pair that passes, with how far apart and how alike they are.
    let mut pairs: Vec<(u32, f64, usize, usize)> = Vec::new();
    for (i, n) in new.iter().enumerate() {
        for (j, (e, m)) in earlier.iter().zip(&moved).enumerate() {
            let Some(path) = &m.path else { continue };
            if *path != n.file || e.source != n.source {
                continue;
            }
            let distance = m.line.abs_diff(n.line);
            if distance > near {
                continue;
            }
            let s = similarity(&n.title, &e.title);
            let same_title = !plain(&n.title).is_empty() && plain(&n.title) == plain(&e.title);
            if same_title || s >= SAME_TITLE || (same_tag(n, e) && s >= SAME_TITLE_WITH_TAG) {
                pairs.push((distance, if same_title { 1.0 } else { s }, i, j));
            }
        }
    }
    // Closest first, then most alike, then in order: each finding once.
    pairs.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.total_cmp(&a.1)).then(a.2.cmp(&b.2)).then(a.3.cmp(&b.3)));
    let mut same: Vec<(usize, usize)> = Vec::new();
    for (_, _, i, j) in pairs {
        if !same.iter().any(|&(a, b)| a == i || b == j) {
            same.push((i, j));
        }
    }
    same.sort();
    let lines_changed = (0..earlier.len()).filter(|&j| moved[j].changed && !same.iter().any(|&(_, b)| b == j)).collect();
    Matched { same, lines_changed, moved }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::types::{DiffLine, Hunk, Severity};

    fn finding(file: &str, line: u32, title: &str) -> Finding {
        Finding {
            id: format!("{file}:{line}"),
            file: file.into(),
            line,
            severity: Severity::Major,
            title: title.into(),
            comment: "why".into(),
            suggestion: None,
            source: "review-changes".into(),
            check: None,
            owasp: None,
            cwe: None,
        }
    }

    /// A hunk from lines written as in a diff (` `, `+`, `-` first).
    fn hunk(old_start: u32, new_start: u32, lines: &[&str]) -> Hunk {
        let (mut old, mut new) = (old_start, new_start);
        let lines = lines
            .iter()
            .map(|l| {
                let (kind, text) = l.split_at(1);
                let kind = match kind {
                    "+" => LineKind::Added,
                    "-" => LineKind::Removed,
                    _ => LineKind::Context,
                };
                let o = (kind != LineKind::Added).then(|| {
                    old += 1;
                    old - 1
                });
                let n = (kind != LineKind::Removed).then(|| {
                    new += 1;
                    new - 1
                });
                DiffLine { kind, old: o, new: n, text: text.into() }
            })
            .collect();
        Hunk { old_start, new_start, header: String::new(), lines }
    }

    fn file(path: &str, old_path: Option<&str>, status: FileStatus, hunks: Vec<Hunk>) -> DiffFile {
        DiffFile { path: path.into(), old_path: old_path.map(Into::into), status, binary: false, hunks }
    }

    /// `src/db.rs`: three lines inserted above line 10, line 20 changed,
    /// line 30 untouched (moves by +3); `old.ts` renamed to `new.ts` with
    /// its line 5 removed; `dead.py` deleted.
    fn diff() -> Vec<DiffFile> {
        vec![
            file("src/db.rs", None, FileStatus::Modified, vec![hunk(8, 8, &[" ctx8", " ctx9", "+new1", "+new2", "+new3", " ctx10"]), hunk(19, 22, &[" ctx19", "-old20", "+new20", " ctx21"])]),
            file("new.ts", Some("old.ts"), FileStatus::Renamed, vec![hunk(4, 4, &[" ctx4", "-gone5", " ctx6"])]),
            file("dead.py", None, FileStatus::Deleted, vec![hunk(1, 0, &["-a", "-b"])]),
        ]
    }

    #[test]
    fn lines_are_moved_through_the_diff_and_changed_ones_said() {
        let d = diff();
        let m = |file: &str, line: u32| moved(&finding(file, line, "t"), Changes::Diff(&d));
        assert_eq!(m("src/db.rs", 5), Moved { path: Some("src/db.rs".into()), line: 5, changed: false });
        assert_eq!(m("src/db.rs", 10), Moved { path: Some("src/db.rs".into()), line: 13, changed: false });
        assert_eq!(m("src/db.rs", 20), Moved { path: Some("src/db.rs".into()), line: 23, changed: true });
        assert_eq!(m("src/db.rs", 30), Moved { path: Some("src/db.rs".into()), line: 33, changed: false });
        assert_eq!(m("old.ts", 5), Moved { path: Some("new.ts".into()), line: 5, changed: true });
        assert_eq!(m("old.ts", 9), Moved { path: Some("new.ts".into()), line: 8, changed: false });
        assert_eq!(m("dead.py", 1), Moved { path: None, line: 1, changed: true });
        assert_eq!(m("other.rs", 7), Moved { path: Some("other.rs".into()), line: 7, changed: false });
        assert_eq!(moved(&finding("src/db.rs", 30, "t"), Changes::Unknown).line, 30);
    }

    #[test]
    fn a_finding_on_moved_lines_is_the_same_one() {
        let d = diff();
        let earlier = [finding("src/db.rs", 30, "SQL injection in the search query")];
        // Three lines further down, as the inserted lines moved it.
        let new = [finding("src/db.rs", 33, "SQL injection in search query")];
        let m = match_findings(&new, &earlier, Changes::Diff(&d));
        assert_eq!(m.same, [(0, 0)]);
        assert!(m.lines_changed.is_empty());
        // Without the move, 33 is too far from 30 only when the lines are known.
        let far = [finding("src/db.rs", 37, "SQL injection in search query")];
        assert!(match_findings(&far, &earlier, Changes::Diff(&d)).same.is_empty());
    }

    #[test]
    fn a_renamed_file_keeps_its_findings() {
        let d = diff();
        let earlier = [finding("old.ts", 9, "Unawaited delete of the session")];
        let new = [finding("new.ts", 8, "Unawaited delete of session")];
        assert_eq!(match_findings(&new, &earlier, Changes::Diff(&d)).same, [(0, 0)]);
        // Under the old name it is no longer the same file.
        let stale = [finding("old.ts", 9, "Unawaited delete of session")];
        assert!(match_findings(&stale, &earlier, Changes::Diff(&d)).same.is_empty());
    }

    #[test]
    fn near_duplicates_match_once_and_true_differents_stay_new() {
        let d = diff();
        let earlier = [finding("src/db.rs", 5, "Hardcoded API key"), finding("src/db.rs", 6, "Unvalidated redirect target")];
        let new = [
            // Reworded, one line off: alike enough to match, but the exact
            // title on line 5 is closer and takes the earlier finding first,
            // so this one stays new.
            finding("src/db.rs", 6, "API key hardcoded in source"),
            // The same title again on the next line: the earlier one is taken.
            finding("src/db.rs", 5, "Hardcoded API key"),
            // Same place, a different problem.
            finding("src/db.rs", 6, "Integer overflow in the page size"),
            // Same title, another file.
            finding("src/other.rs", 6, "Unvalidated redirect target"),
        ];
        let m = match_findings(&new, &earlier, Changes::Diff(&d));
        // The exact title on line 5 wins the key; the reworded one is new.
        assert_eq!(m.same, [(1, 0)]);
        // A secret and a review finding are never the same.
        let mut secret = finding("src/db.rs", 5, "Hardcoded API key");
        secret.source = "scan-secrets".into();
        assert!(match_findings(&[secret], &earlier[..1], Changes::Diff(&d)).same.is_empty());
        // A shared CWE lowers the bar for words, never for lines.
        let mut a = finding("src/db.rs", 5, "User input concatenated into SQL");
        let mut b = finding("src/db.rs", 5, "SQL text built from request input");
        a.cwe = Some("CWE-89".into());
        b.cwe = Some("CWE-89".into());
        assert!(similarity(&a.title, &b.title) < SAME_TITLE);
        assert_eq!(match_findings(&[b.clone()], &[a.clone()], Changes::Diff(&d)).same, [(0, 0)]);
        b.cwe = None;
        assert!(match_findings(&[b], &[a], Changes::Diff(&d)).same.is_empty());
    }

    #[test]
    fn changed_lines_are_listed_unless_the_finding_is_found_again() {
        let d = diff();
        let earlier = [finding("src/db.rs", 20, "Off-by-one in the page loop"), finding("old.ts", 5, "Token logged"), finding("dead.py", 1, "Eval of input"), finding("src/db.rs", 30, "Slow query")];
        let m = match_findings(&[], &earlier, Changes::Diff(&d));
        assert_eq!(m.lines_changed, [0, 1, 2]);
        // Found again on the line that replaced it: not "addressed?".
        let again = [finding("src/db.rs", 23, "Off by one in page loop")];
        let m = match_findings(&again, &earlier, Changes::Diff(&d));
        assert_eq!((m.same.as_slice(), m.lines_changed.as_slice()), (&[(0, 0)][..], &[1, 2][..]));
    }

    #[test]
    fn with_the_history_rewritten_lines_are_not_moved_and_nothing_is_said_changed() {
        let earlier = [finding("src/db.rs", 30, "SQL injection in the search query")];
        let near = [finding("src/db.rs", 41, "SQL injection in search query")];
        let m = match_findings(&near, &earlier, Changes::Unknown);
        assert_eq!(m.same, [(0, 0)]);
        assert!(m.lines_changed.is_empty());
        assert!(match_findings(&[finding("src/db.rs", 50, "SQL injection in search query")], &earlier, Changes::Unknown).same.is_empty());
    }

    #[test]
    fn titles_are_compared_by_their_words() {
        assert!((similarity("Queries are not parameterised", "query not parameterised") - 1.0).abs() < 1e-9);
        assert!(similarity("", "") == 0.0 && similarity("a b", "a b") == 0.0);
        assert!(similarity("Missing null check", "Possible null check issue") > 0.99);
        assert!(similarity("XSS in comment body", "SQL injection in search") < 0.1);
    }
}
