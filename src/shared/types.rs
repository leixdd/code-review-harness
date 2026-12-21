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
    /// The checker's own confidence in its verdict, 0 to 1.
    pub confidence: Option<f64>,
    /// The checker's reason, in its own words.
    pub reason: String,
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
    /// The OWASP Top 10 (2021) category of a security finding: `A01` to
    /// `A10`, validated (`owasp_id`); none for any other finding.
    #[serde(default)]
    pub owasp: Option<String>,
    /// The weakness's CWE number, `CWE-89`, validated (`cwe_id`).
    #[serde(default)]
    pub cwe: Option<String>,
}

/// The OWASP Top 10 (2021): each category's id and its name. The ids are
/// what a finding carries; the names are ours, never a model's.
pub const OWASP_TOP_10: [(&str, &str); 10] = [
    ("A01", "Broken Access Control"),
    ("A02", "Cryptographic Failures"),
    ("A03", "Injection"),
    ("A04", "Insecure Design"),
    ("A05", "Security Misconfiguration"),
    ("A06", "Vulnerable and Outdated Components"),
    ("A07", "Identification and Authentication Failures"),
    ("A08", "Software and Data Integrity Failures"),
    ("A09", "Security Logging and Monitoring Failures"),
    ("A10", "Server-Side Request Forgery"),
];

/// An OWASP Top 10 category id as written anywhere (`A03`, `a03`, `A3`,
/// `A03:2021`, `A03 Injection`) in its one spelling, `A03`; `None` for
/// anything that is not one of the ten.
pub fn owasp_id(text: &str) -> Option<String> {
    let t = text.trim();
    let t = t.split([':', ' ', '-', '_']).next().unwrap_or("");
    let digits = t.strip_prefix(['A', 'a'])?;
    if digits.is_empty() || digits.len() > 2 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n: usize = digits.parse().ok()?;
    (1..=10).contains(&n).then(|| format!("A{n:02}"))
}

/// The name of an OWASP Top 10 category id (`A03` → `Injection`).
pub fn owasp_name(id: &str) -> Option<&'static str> {
    OWASP_TOP_10.iter().find(|(i, _)| *i == id).map(|(_, n)| *n)
}

/// A CWE id in its one spelling, `CWE-89`: `CWE-` (any case, a space or
/// none for the dash) and 1 to 5 digits; `None` for anything else.
pub fn cwe_id(text: &str) -> Option<String> {
    let t = text.trim();
    let rest = t.get(..3).filter(|p| p.eq_ignore_ascii_case("cwe")).map(|_| &t[3..])?;
    let digits = rest.strip_prefix(['-', ' ', '_']).unwrap_or(rest);
    if digits.is_empty() || digits.len() > 5 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n: u32 = digits.parse().ok()?;
    (n > 0).then(|| format!("CWE-{n}"))
}

/// A finding's tag in words: `OWASP A03 Injection · CWE-89`; `None` when
/// it has neither.
pub fn security_tag(f: &Finding) -> Option<String> {
    let owasp = f.owasp.as_deref().and_then(|id| owasp_name(id).map(|n| format!("OWASP {id} {n}")));
    match (owasp, f.cwe.as_deref()) {
        (Some(o), Some(c)) => Some(format!("{o} · {c}")),
        (Some(o), None) => Some(o),
        (None, Some(c)) => Some(c.to_string()),
        (None, None) => None,
    }
}

/// The findings tagged with an OWASP category, counted per category in the
/// Top 10's order: `(id, name, count)`, only categories with a finding.
pub fn by_owasp<'a>(findings: impl IntoIterator<Item = &'a Finding>) -> Vec<(&'static str, &'static str, usize)> {
    let tags: Vec<&str> = findings.into_iter().filter_map(|f| f.owasp.as_deref()).collect();
    OWASP_TOP_10.iter().map(|(id, name)| (*id, *name, tags.iter().filter(|t| *t == id).count())).filter(|(_, _, n)| *n > 0).collect()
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
            Status::NothingToReview => format!("Nothing was sent to the reviewer (no reviewable changes), but the checks that need no model (secrets, known vulnerabilities in dependencies) made {found}. This is not a clean result."),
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
    fn owasp_ids_and_cwe_ids_are_read_in_one_spelling_or_refused() {
        for (given, want) in [("A03", "A03"), ("a03", "A03"), ("A3", "A03"), ("A03:2021", "A03"), (" A10 ", "A10"), ("A01 Broken Access Control", "A01"), ("a7", "A07")] {
            assert_eq!(owasp_id(given).as_deref(), Some(want), "{given}");
        }
        for bad in ["", "A00", "A11", "A100", "B03", "A", "03", "A0x", "Injection", "null", "A-3"] {
            assert_eq!(owasp_id(bad), None, "{bad}");
        }
        for (given, want) in [("CWE-89", "CWE-89"), ("cwe-79", "CWE-79"), ("CWE 798", "CWE-798"), ("CWE1395", "CWE-1395"), ("CWE-00089", "CWE-89")] {
            assert_eq!(cwe_id(given).as_deref(), Some(want), "{given}");
        }
        for bad in ["", "CWE-", "CWE-123456", "CWE-0", "89", "CVE-2021-1234", "CWE-8a", "CWE--89", "cwe-89; drop"] {
            assert_eq!(cwe_id(bad), None, "{bad}");
        }
        assert_eq!(OWASP_TOP_10.len(), 10);
        assert_eq!(owasp_name("A06"), Some("Vulnerable and Outdated Components"));
    }

    #[test]
    fn a_stored_finding_without_tags_still_loads_and_the_tag_reads_in_words() {
        let old = r#"{"id":"f-1","file":"a.rs","line":1,"severity":"minor","title":"t","comment":"c","suggestion":null,"source":"review-changes","check":null}"#;
        let mut f: Finding = serde_json::from_str(old).unwrap();
        assert_eq!((f.owasp.as_deref(), f.cwe.as_deref(), security_tag(&f)), (None, None, None));
        f.owasp = Some("A03".into());
        f.cwe = Some("CWE-89".into());
        assert_eq!(security_tag(&f).as_deref(), Some("OWASP A03 Injection · CWE-89"));
        let mut g = f.clone();
        g.cwe = None;
        let mut h = f.clone();
        h.owasp = Some("A01".into());
        assert_eq!(by_owasp([&f, &g, &h]), [("A01", "Broken Access Control", 1), ("A03", "Injection", 2)]);
    }
}
