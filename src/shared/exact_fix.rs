//! An exact fix: the replacement of whole lines a finding comments on,
//! which GitHub can apply with one click (decision 0042). Plain data, and
//! the one way its text is read as lines; which fix may be offered is
//! decided by the tool `check_fix`.

use serde::{Deserialize, Serialize};

/// A fix as the reviewer proposed it: a model's words, not to be shown or
/// posted before `check_fix` has let it through.
#[derive(Debug, Clone, PartialEq)]
pub struct ProposedFix {
    /// The first and last line it replaces, numbered in the new file.
    pub first: u32,
    pub last: u32,
    pub replacement: String,
}

/// A fix that passed every check.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExactFix {
    pub first: u32,
    pub last: u32,
    /// The lines there now, from our own reading of the diff.
    pub before: Vec<String>,
    /// The lines in their place; none: they are deleted.
    pub after: Vec<String>,
}

/// The reasons in one table, so that the enum, the list of all, the stored
/// name and the words cannot disagree.
macro_rules! reasons {
    ($($variant:ident = $name:literal: $why:literal,)*) => {
        /// Why a proposed fix is not offered as a one-click block. The
        /// finding and its fix in words stay.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
        pub enum FixDropped {
            $(#[serde(rename = $name)] $variant,)*
        }

        impl FixDropped {
            pub const ALL: &'static [FixDropped] = &[$(FixDropped::$variant,)*];

            /// Its name as stored and counted.
            pub fn name(self) -> &'static str {
                match self {
                    $(FixDropped::$variant => $name,)*
                }
            }

            /// The reason, as it reads after "No one-click fix: ".
            pub fn why(self) -> &'static str {
                match self {
                    $(FixDropped::$variant => $why,)*
                }
            }
        }
    };
}

reasons! {
    Unreadable = "unreadable": "its lines or its text could not be read",
    NotInOneHunk = "not_in_one_hunk": "it replaces lines that are not all in one part of the diff",
    NotOnTheFinding = "not_on_the_finding": "it does not cover the line of the finding",
    TooLong = "too_long": "it is too long to read at a glance",
    NoChange = "no_change": "it is what the lines say already",
    Redacted = "redacted": "a value was taken out of these lines as a secret, and it would write over it",
    Secret = "secret": "it holds what looks like a secret",
    HiddenCharacters = "hidden_characters": "it holds characters that cannot be seen",
    ProtectedFile = "protected_file": "this file decides what runs or who may do what, so a fix there is only described",
    PackageFile = "package_file": "this file names packages to install, so a fix there is only described",
    GeneratedFile = "generated_file": "the file is generated",
    LineEndings = "line_endings": "the file is a link or has Windows line endings, which a block could change",
    NotCode = "not_code": "it stands for code instead of being it (a placeholder, a comment, the diff's own marks)",
    NewAddress = "new_address": "it brings in a web address or a download that the lines do not have",
    NotConfirmed = "not_confirmed": "the second look did not confirm the finding",
}

/// What became of the exact fix proposed with one finding: it is offered,
/// or why it is not, never both and never neither. A dropped one's text is
/// not kept. Stored as `fix` or `dropped`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(from = "Stored", into = "Stored")]
pub struct FindingFix {
    pub finding_id: String,
    pub outcome: Result<ExactFix, FixDropped>,
}

impl FindingFix {
    pub fn fix(&self) -> Option<&ExactFix> {
        self.outcome.as_ref().ok()
    }

    pub fn dropped(&self) -> Option<FixDropped> {
        self.outcome.as_ref().err().copied()
    }
}

#[derive(Serialize, Deserialize)]
struct Stored {
    finding_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fix: Option<ExactFix>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dropped: Option<FixDropped>,
}

impl From<Stored> for FindingFix {
    /// Of a record that says both, the reason not to offer it holds.
    fn from(s: Stored) -> FindingFix {
        let outcome = match (s.fix, s.dropped) {
            (_, Some(why)) => Err(why),
            (Some(fix), None) => Ok(fix),
            (None, None) => Err(FixDropped::Unreadable),
        };
        FindingFix { finding_id: s.finding_id, outcome }
    }
}

impl From<FindingFix> for Stored {
    fn from(f: FindingFix) -> Stored {
        let dropped = f.dropped();
        Stored { finding_id: f.finding_id, fix: f.outcome.ok(), dropped }
    }
}

/// A text as the lines it puts in a file: an empty text is no line at all
/// (a deletion), one line break at the end belongs to the last line, and
/// a line break alone is one empty line.
pub fn lines_of(text: &str) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    text.strip_suffix('\n').unwrap_or(text).split('\n').map(str::to_owned).collect()
}

/// Lines as a text `lines_of` reads back as the same lines.
pub fn text_of(lines: &[String]) -> String {
    let text = lines.join("\n");
    match lines.last() {
        Some(last) if last.is_empty() => text + "\n",
        _ => text,
    }
}

/// "line 3" or "lines 3 to 5".
pub fn lines_named(first: u32, last: u32) -> String {
    if first == last {
        format!("line {first}")
    } else {
        format!("lines {first} to {last}")
    }
}

/// What became of the fixes, in one line; `None` when none was proposed.
pub fn line(fixes: &[FindingFix]) -> Option<String> {
    if fixes.is_empty() {
        return None;
    }
    let kept = fixes.iter().filter(|f| f.fix().is_some()).count();
    let mut why: std::collections::BTreeMap<FixDropped, usize> = Default::default();
    for d in fixes.iter().filter_map(FindingFix::dropped) {
        *why.entry(d).or_default() += 1;
    }
    let mut out = format!("One-click fixes: {} proposed, {kept} offered", fixes.len());
    if !why.is_empty() {
        let each: Vec<String> = why.iter().map(|(d, n)| format!("{n} because {}", d.why())).collect();
        out.push_str(&format!("; not offered: {}", each.join("; ")));
    }
    Some(out + ".")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_is_read_as_lines_and_written_back_the_same() {
        let l = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        for (text, lines) in [("", vec![]), ("\n", l(&[""])), ("a", l(&["a"])), ("a\n", l(&["a"])), ("a\n\n", l(&["a", ""])), ("\n  a\nb", l(&["", "  a", "b"]))] {
            assert_eq!(lines_of(text), lines, "{text:?}");
            assert_eq!(lines_of(&text_of(&lines)), lines, "{text:?}");
        }
    }

    /// Reviews as they lie in the database: one from before exact fixes, and
    /// one written while a record had the fields `fix` and `dropped`.
    #[test]
    fn a_review_stored_earlier_loads_with_its_fixes() {
        let mut stored = serde_json::json!({"status": "complete", "scope": "s", "files_reviewed": ["a.rs"], "dropped": 0, "checked": true, "skipped": [],
            "guidelines": {"source": "default", "stacks": [], "defaults": [], "notice": null},
            "findings": [{"id": "f-1", "file": "a.rs", "line": 1, "severity": "major", "title": "T", "comment": "C", "suggestion": "S", "source": "review-changes", "check": null}]});
        let read = |v: &serde_json::Value| serde_json::from_value::<crate::shared::types::Review>(v.clone()).unwrap();
        assert!(read(&stored).exact_fixes.is_empty());
        let fixes = serde_json::json!([{"finding_id": "f-1", "fix": {"first": 1, "last": 1, "before": ["a"], "after": ["b"]}}, {"finding_id": "f-2", "dropped": "too_long"}]);
        stored["exact_fixes"] = fixes.clone();
        let review = read(&stored);
        assert_eq!(review.exact_fix("f-1").unwrap().fix().unwrap().after, ["b"]);
        assert_eq!(review.exact_fix("f-2").unwrap().dropped(), Some(FixDropped::TooLong));
        // And it is written as it was.
        assert_eq!(serde_json::to_value(&review).unwrap()["exact_fixes"], fixes);
    }

    #[test]
    fn the_line_counts_each_reason_and_the_stored_names_are_the_ones_counted() {
        assert_eq!(line(&[]), None);
        let fix = ExactFix { first: 1, last: 1, before: vec!["a".into()], after: vec![] };
        let kept = FindingFix { finding_id: "f-1".into(), outcome: Ok(fix.clone()) };
        let gone = FindingFix { finding_id: "f-1".into(), outcome: Err(FixDropped::TooLong) };
        assert_eq!(line(&[kept.clone(), gone.clone(), gone.clone()]).unwrap(), "One-click fixes: 3 proposed, 1 offered; not offered: 2 because it is too long to read at a glance.");
        assert_eq!(serde_json::to_value(&gone).unwrap(), serde_json::json!({"finding_id": "f-1", "dropped": "too_long"}));
        assert_eq!(serde_json::to_value(&kept).unwrap(), serde_json::json!({"finding_id": "f-1", "fix": fix}));
        for d in FixDropped::ALL {
            assert_eq!(serde_json::to_value(d).unwrap(), d.name());
            let one = FindingFix { finding_id: "f-1".into(), outcome: Err(*d) };
            assert_eq!(serde_json::from_value::<FindingFix>(serde_json::to_value(&one).unwrap()).unwrap(), one);
        }
        // A record that says both, or neither, is not offered.
        let read = |v: serde_json::Value| serde_json::from_value::<FindingFix>(v).unwrap().outcome;
        assert_eq!(read(serde_json::json!({"finding_id": "f-1", "fix": fix, "dropped": "secret"})), Err(FixDropped::Secret));
        assert_eq!(read(serde_json::json!({"finding_id": "f-1"})), Err(FixDropped::Unreadable));
    }
}
