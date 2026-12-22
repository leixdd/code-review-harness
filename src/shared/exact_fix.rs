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

/// Why a proposed fix is not offered as a one-click block. The finding and
/// its fix in words stay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FixDropped {
    Unreadable,
    NotInOneHunk,
    NotOnTheFinding,
    TooLong,
    NoChange,
    Redacted,
    Secret,
    HiddenCharacters,
    ProtectedFile,
    PackageFile,
    GeneratedFile,
    LineEndings,
    NotCode,
    NewAddress,
    NotConfirmed,
}

impl FixDropped {
    pub const ALL: [FixDropped; 15] = [
        FixDropped::Unreadable,
        FixDropped::NotInOneHunk,
        FixDropped::NotOnTheFinding,
        FixDropped::TooLong,
        FixDropped::NoChange,
        FixDropped::Redacted,
        FixDropped::Secret,
        FixDropped::HiddenCharacters,
        FixDropped::ProtectedFile,
        FixDropped::PackageFile,
        FixDropped::GeneratedFile,
        FixDropped::LineEndings,
        FixDropped::NotCode,
        FixDropped::NewAddress,
        FixDropped::NotConfirmed,
    ];

    /// Its name as stored and counted.
    pub fn name(self) -> &'static str {
        match self {
            FixDropped::Unreadable => "unreadable",
            FixDropped::NotInOneHunk => "not_in_one_hunk",
            FixDropped::NotOnTheFinding => "not_on_the_finding",
            FixDropped::TooLong => "too_long",
            FixDropped::NoChange => "no_change",
            FixDropped::Redacted => "redacted",
            FixDropped::Secret => "secret",
            FixDropped::HiddenCharacters => "hidden_characters",
            FixDropped::ProtectedFile => "protected_file",
            FixDropped::PackageFile => "package_file",
            FixDropped::GeneratedFile => "generated_file",
            FixDropped::LineEndings => "line_endings",
            FixDropped::NotCode => "not_code",
            FixDropped::NewAddress => "new_address",
            FixDropped::NotConfirmed => "not_confirmed",
        }
    }

    /// The reason, as it reads after "No one-click fix: ".
    pub fn why(self) -> &'static str {
        match self {
            FixDropped::Unreadable => "its lines or its text could not be read",
            FixDropped::NotInOneHunk => "it replaces lines that are not all in one part of the diff",
            FixDropped::NotOnTheFinding => "it does not cover the line of the finding",
            FixDropped::TooLong => "it is too long to read at a glance",
            FixDropped::NoChange => "it is what the lines say already",
            FixDropped::Redacted => "a value was taken out of these lines as a secret, and it would write over it",
            FixDropped::Secret => "it holds what looks like a secret",
            FixDropped::HiddenCharacters => "it holds characters that cannot be seen",
            FixDropped::ProtectedFile => "this file decides what runs or who may do what, so a fix there is only described",
            FixDropped::PackageFile => "this file names packages to install, so a fix there is only described",
            FixDropped::GeneratedFile => "the file is generated",
            FixDropped::LineEndings => "the file is a link or has Windows line endings, which a block could change",
            FixDropped::NotCode => "it stands for code instead of being it (a placeholder, a comment, the diff's own marks)",
            FixDropped::NewAddress => "it brings in a web address or a download that the lines do not have",
            FixDropped::NotConfirmed => "the second look did not confirm the finding",
        }
    }
}

/// What became of the exact fix proposed with one finding: `fix`, or why
/// there is none. A dropped one's text is not kept.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FindingFix {
    pub finding_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix: Option<ExactFix>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dropped: Option<FixDropped>,
}

impl FindingFix {
    pub fn drop_for(&mut self, why: FixDropped) {
        self.fix = None;
        self.dropped = Some(why);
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
    let kept = fixes.iter().filter(|f| f.fix.is_some()).count();
    let mut why: std::collections::BTreeMap<FixDropped, usize> = Default::default();
    for d in fixes.iter().filter_map(|f| f.dropped) {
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

    #[test]
    fn the_line_counts_each_reason_and_the_stored_names_are_the_ones_counted() {
        assert_eq!(line(&[]), None);
        let kept = FindingFix { finding_id: "f-1".into(), fix: Some(ExactFix { first: 1, last: 1, before: vec!["a".into()], after: vec![] }), dropped: None };
        let mut gone = kept.clone();
        gone.drop_for(FixDropped::TooLong);
        assert_eq!(line(&[kept, gone.clone(), gone.clone()]).unwrap(), "One-click fixes: 3 proposed, 1 offered; not offered: 2 because it is too long to read at a glance.");
        assert_eq!(serde_json::to_value(&gone).unwrap(), serde_json::json!({"finding_id": "f-1", "dropped": FixDropped::TooLong.name()}));
    }
}
