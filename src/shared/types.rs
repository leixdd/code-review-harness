//! Plain data every layer above may use: what a tool or module works on,
//! a parsed diff, a finding and its check, and a review as reported. No
//! logic that belongs to one tool lives here.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// What a tool or module works on: its category in the maps
/// (`docs/tools.md`, `docs/modules.md`) and in `GET /api/modules`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Material {
    Code,
    Text,
    General,
}

impl Material {
    pub fn name(self) -> &'static str {
        match self {
            Material::Code => "code",
            Material::Text => "text",
            Material::General => "general",
        }
    }
}

/// A stack a repository is built on: it chooses the default review
/// guidelines (`src/config/guidelines/<name>.md`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Stack {
    TypeScript,
    React,
    NextJs,
    Rust,
    Python,
}

impl Stack {
    pub const ALL: [Stack; 5] = [Stack::TypeScript, Stack::React, Stack::NextJs, Stack::Rust, Stack::Python];

    /// Its id: the name of its guidelines file.
    pub fn name(self) -> &'static str {
        match self {
            Stack::TypeScript => "typescript",
            Stack::React => "react",
            Stack::NextJs => "nextjs",
            Stack::Rust => "rust",
            Stack::Python => "python",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Stack::TypeScript => "JavaScript/TypeScript",
            Stack::React => "React",
            Stack::NextJs => "Next.js",
            Stack::Rust => "Rust",
            Stack::Python => "Python",
        }
    }
}

/// Where a review's guidelines came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GuidelinesSource {
    /// Given with the request (`--guidelines`, the API's `guidelines`).
    Request,
    /// The repository's own file, read from the base revision.
    Repository,
    /// The built-in defaults for the stacks detected.
    Default,
}

/// The guidelines a review used, for its record and its report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GuidelinesUsed {
    pub source: GuidelinesSource,
    /// The stacks detected, by label ("Next.js", "React").
    pub stacks: Vec<String>,
    /// The default files used (`general`, `react`, ...); empty otherwise.
    pub defaults: Vec<String>,
    /// What the user should know: that the repository has no guidelines of
    /// its own and which defaults were used instead, with how to override.
    pub notice: Option<String>,
}

/// How serious a finding is, most serious first. The labels are kept as the
/// reviewer gave them from end to end; nothing relabels them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Critical,
    Major,
    Minor,
    Trivial,
    Info,
}

impl Severity {
    pub const ALL: [Severity; 5] = [Severity::Critical, Severity::Major, Severity::Minor, Severity::Trivial, Severity::Info];

    pub fn name(self) -> &'static str {
        match self {
            Severity::Critical => "critical",
            Severity::Major => "major",
            Severity::Minor => "minor",
            Severity::Trivial => "trivial",
            Severity::Info => "info",
        }
    }

    pub fn parse(s: &str) -> Option<Severity> {
        Severity::ALL.into_iter().find(|v| v.name() == s.trim().to_ascii_lowercase())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LineKind {
    Context,
    Added,
    Removed,
}

/// One line of a hunk, with its number on each side where it has one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiffLine {
    pub kind: LineKind,
    pub old: Option<u32>,
    pub new: Option<u32>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hunk {
    pub old_start: u32,
    pub new_start: u32,
    /// What follows the second `@@`: usually the enclosing function.
    pub header: String,
    pub lines: Vec<DiffLine>,
}

impl Hunk {
    pub fn chars(&self) -> usize {
        self.lines.iter().map(|l| l.text.len() + 12).sum::<usize>() + self.header.len() + 8
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FileStatus {
    Added,
    Modified,
    Deleted,
    Renamed,
}

impl FileStatus {
    pub fn name(self) -> &'static str {
        match self {
            FileStatus::Added => "added",
            FileStatus::Modified => "modified",
            FileStatus::Deleted => "deleted",
            FileStatus::Renamed => "renamed",
        }
    }
}

/// One file of a diff, or a part of one (some of its hunks).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiffFile {
    /// Its path after the change (before it, for a deleted file).
    pub path: String,
    pub old_path: Option<String>,
    pub status: FileStatus,
    pub binary: bool,
    pub hunks: Vec<Hunk>,
}

impl DiffFile {
    pub fn chars(&self) -> usize {
        self.hunks.iter().map(Hunk::chars).sum::<usize>() + self.path.len() + 24
    }

    pub fn added(&self) -> usize {
        self.hunks.iter().flat_map(|h| &h.lines).filter(|l| l.kind == LineKind::Added).count()
    }

    /// The new-side line numbers the diff shows (context and added lines):
    /// the only lines a finding may point at.
    pub fn new_lines(&self) -> impl Iterator<Item = u32> + '_ {
        self.hunks.iter().flat_map(|h| &h.lines).filter_map(|l| l.new)
    }

    /// The hunk that shows new-side line `line`.
    pub fn hunk_at(&self, line: u32) -> Option<&Hunk> {
        self.hunks.iter().find(|h| h.lines.iter().any(|l| l.new == Some(line)))
    }

    /// The file as a model is shown it: each line with its marker and its
    /// new-side number, so a finding can name a line.
    pub fn render(&self) -> String {
        let hunks: Vec<&Hunk> = self.hunks.iter().collect();
        render_hunks(&self.path, self.status, &hunks)
    }
}

pub fn render_hunks(path: &str, status: FileStatus, hunks: &[&Hunk]) -> String {
    let mut out = format!("### {path} ({})\n", status.name());
    for h in hunks {
        out.push_str(&format!("@@ {}\n", h.header.trim()));
        for l in &h.lines {
            let marker = match l.kind {
                LineKind::Context => ' ',
                LineKind::Added => '+',
                LineKind::Removed => '-',
            };
            let number = l.new.map(|n| n.to_string()).unwrap_or_default();
            out.push_str(&format!("{marker}{number:>6} | {}\n", l.text));
        }
    }
    out
}

/// What a second look at a finding concluded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Confirmed,
    Unsure,
    Rejected,
    /// The check could not be made; the finding is kept as it is.
    NotChecked,
}

impl Verdict {
    pub fn name(self) -> &'static str {
        match self {
            Verdict::Confirmed => "confirmed",
            Verdict::Unsure => "unsure",
            Verdict::Rejected => "rejected",
            Verdict::NotChecked => "not_checked",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Check {
    pub verdict: Verdict,
    /// The chat model's own confidence in its verdict, 0 to 1. `None` for
    /// the decision model, which gives `probability` instead.
    pub confidence: Option<f64>,
    /// The checker's reason: the chat model's or the decision model's own
    /// words when it gave some, else a sentence built from the numbers.
    pub reason: String,
    /// The decision model's chance that the finding is a real problem, 0
    /// to 1 (the verdict follows from it and the lines in the tool's
    /// settings). `None` for the chat model and in checks stored before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probability: Option<f64>,
    /// Which model checked. Checks stored before there was a choice were
    /// the chat model's.
    #[serde(default)]
    pub by: CheckedBy,
}

/// Which model took the second look at a finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CheckedBy {
    /// The decision model: a probability, no prose unless it reasoned.
    Decision,
    /// The chat model: a verdict, a confidence and a reason in words.
    #[default]
    Chat,
}

impl Check {
    /// How sure the check was, in words for a report or a comment:
    /// " (91% likely real · decision model)" for the decision model,
    /// " (80% sure)" for the chat model's own confidence, else nothing.
    pub fn how_sure(&self) -> String {
        match (self.probability, self.confidence) {
            (Some(p), _) => format!(" ({:.0}% likely real · decision model)", p * 100.0),
            (None, Some(c)) => format!(" ({:.0}% sure)", c * 100.0),
            (None, None) => String::new(),
        }
    }
}

/// One thing the review found, pointing at a line the diff shows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Finding {
    /// `f-1`, `f-2`, ... in the order found.
    pub id: String,
    pub file: String,
    pub line: u32,
    pub severity: Severity,
    pub title: String,
    pub comment: String,
    pub suggestion: Option<String>,
    /// The tool that made it: `review-changes` or `scan-secrets`.
    pub source: String,
    /// The second look, when one was made. It only labels: a finding is
    /// never removed because of it.
    pub check: Option<Check>,
}

impl Finding {
    /// Whether the second look thinks it is wrong (a likely false
    /// positive). It is kept either way.
    pub fn rejected(&self) -> bool {
        self.check.as_ref().is_some_and(|c| c.verdict == Verdict::Rejected)
    }
}

/// A file (or part of one) that was not reviewed, and why.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Skipped {
    pub file: String,
    pub reason: String,
    /// True when it was left out on purpose (binary, generated, a lock
    /// file, a file of secrets); false when it should have been reviewed
    /// and was not, which makes the review incomplete.
    pub by_design: bool,
}

/// How a review ended. Only `Complete` with no findings means the reviewed
/// code came back clean; nothing else may be read that way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Complete,
    /// Part of the diff could not be reviewed (see `skipped`).
    Incomplete,
    /// The diff held nothing reviewable.
    NothingToReview,
}

/// A review as reported.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Review {
    pub status: Status,
    /// What was compared, in words: `main...HEAD in api-server`, `a pasted diff`.
    pub scope: String,
    pub files_reviewed: Vec<String>,
    pub findings: Vec<Finding>,
    pub skipped: Vec<Skipped>,
    /// Findings the reviewer proposed that pointed at no line of the diff
    /// and were dropped.
    pub dropped: u32,
    pub checked: bool,
    pub guidelines: GuidelinesUsed,
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

impl Review {
    /// The review in one sentence: how it ended and what it found. Only a
    /// complete review with no findings says the code came back clean.
    pub fn headline(&self) -> String {
        let kept = self.findings.iter().filter(|f| !f.rejected()).count();
        let doubtful = self.findings.len() - kept;
        let files = plural(self.files_reviewed.len(), "file", "files");
        let found = if self.findings.is_empty() {
            "no findings".to_string()
        } else if doubtful == 0 {
            plural(kept, "finding", "findings")
        } else {
            format!("{} and {} the check thinks {} wrong", plural(kept, "finding", "findings"), doubtful, if doubtful == 1 { "is" } else { "are" })
        };
        match self.status {
            // Proposals that were all dropped are not a clean result.
            Status::Complete if self.findings.is_empty() && self.dropped > 0 => format!(
                "Review complete: {files} reviewed, no findings on its lines; {} the reviewer proposed pointed at no line of the diff and {} dropped. This is not a clean result.",
                plural(self.dropped as usize, "finding", "findings"),
                if self.dropped == 1 { "was" } else { "were" }
            ),
            Status::Complete if self.findings.is_empty() => format!("Review complete: {files} reviewed, no problems found."),
            Status::Complete => format!("Review complete: {files} reviewed, {found}."),
            Status::Incomplete => format!(
                "Review incomplete: {files} reviewed, {found}; {} could not be reviewed. This is not a clean result.",
                plural(self.skipped.iter().filter(|s| !s.by_design).count(), "part", "parts")
            ),
            Status::NothingToReview if self.findings.is_empty() => "Nothing was reviewed: the diff holds no reviewable changes. This is not a clean result.".to_string(),
            Status::NothingToReview => format!("Nothing was sent for review (no reviewable changes), but the local checks made {found}. This is not a clean result."),
        }
    }
}

/// A repository on a git host, as connecting one checks it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RepoInfo {
    /// `owner/name`, in the host's own spelling.
    pub full_name: String,
    pub default_branch: String,
    pub private: bool,
}

/// An open pull request, as the git host lists it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PullRequest {
    pub number: u64,
    pub title: String,
    /// The login of whoever opened it.
    pub author: String,
    pub draft: bool,
    /// The commit at its head now.
    pub head_sha: String,
    /// The branch it would merge into, and the branch it comes from.
    pub base_ref: String,
    pub head_ref: String,
    pub html_url: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// One comment on a line of a pull request's new side.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InlineComment {
    pub path: String,
    pub line: u32,
    pub body: String,
}

/// A review to post on a pull request: it only ever comments (it never
/// approves or requests changes).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReviewPost {
    /// The commit the comments are about (the head that was reviewed).
    pub commit_id: String,
    pub body: String,
    pub comments: Vec<InlineComment>,
}

/// A review the host accepted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PostedReview {
    pub html_url: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn severities_keep_their_names_and_order() {
        assert!(Severity::Critical < Severity::Info);
        for s in Severity::ALL {
            assert_eq!(Severity::parse(s.name()), Some(s));
        }
        assert_eq!(Severity::parse(" MAJOR "), Some(Severity::Major));
        assert_eq!(Severity::parse("warning"), None);
        assert_eq!(serde_json::to_string(&Severity::Trivial).unwrap(), "\"trivial\"");
    }

    #[test]
    fn a_check_stored_before_the_decision_model_loads_as_the_chat_models() {
        let old: Check = serde_json::from_str(r#"{"verdict":"confirmed","confidence":0.9,"reason":"r"}"#).unwrap();
        assert_eq!((old.by, old.probability, old.confidence), (CheckedBy::Chat, None, Some(0.9)));
        assert_eq!(serde_json::to_value(CheckedBy::Decision).unwrap(), "decision");
        assert!(serde_json::from_str::<Check>(r#"{"verdict":"unsure","confidence":null,"reason":"r","by":"oracle"}"#).is_err());
        let new = Check { verdict: Verdict::Unsure, confidence: None, reason: "r".into(), probability: Some(0.5), by: CheckedBy::Decision };
        let back: Check = serde_json::from_str(&serde_json::to_string(&new).unwrap()).unwrap();
        assert_eq!(back, new);
        assert_eq!(Check { probability: Some(0.913), ..new.clone() }.how_sure(), " (91% likely real · decision model)");
        assert_eq!(old.how_sure(), " (90% sure)");
        assert_eq!(Check { confidence: None, ..old }.how_sure(), "");
    }
}
