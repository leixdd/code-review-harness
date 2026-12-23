//! Plain data every layer above may use: what a tool or module works on,
//! a parsed diff, a finding and its check, and a review as reported. No
//! logic that belongs to one tool lives here.

use super::ceiling::{named, Cut, Limit, RankedFile};
use super::exact_fix::FindingFix;
use super::learnings::LearningsApplied;
use super::limit_stop::LimitStop;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// `Finding::source` of a secret found in the change (`scan_secrets`) and
/// of a known vulnerability in a package it adds (`scan_dependencies`).
/// Here since `post_review` must know them too: they are always posted.
pub const SECRET_SOURCE: &str = "scan-secrets";
pub const DEPENDENCY_SOURCE: &str = "scan-dependencies";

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
    /// Guidelines stored on the server for the repository (the guidelines
    /// page), used because the repository has no file of its own.
    #[serde(rename = "repository_override")]
    RepositoryOverride,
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
    /// The default files whose text was an override edited on the server
    /// (the guidelines page), not the built-in. Empty in reviews from before.
    #[serde(default)]
    pub overridden: Vec<String>,
    /// Each text sent as guidelines, with a short fingerprint of it: each
    /// default file by name, or `request`, `repository` (its own file) or
    /// `repository_override`. Empty in reviews from before.
    #[serde(default)]
    pub texts: Vec<TextUsed>,
}

/// One guidelines text a review used, by name, with the first 8 hex
/// digits of FNV-1a over the text sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextUsed {
    pub name: String,
    pub fingerprint: String,
}

impl GuidelinesUsed {
    /// Where the guidelines came from, as a phrase after "Guidelines: ".
    pub fn source_phrase(&self) -> String {
        match self.source {
            GuidelinesSource::Request => "given with the request".to_string(),
            GuidelinesSource::Repository => "the repository's own".to_string(),
            GuidelinesSource::RepositoryOverride => "stored on this server for the repository, which has no .reviewer/guidelines.md".to_string(),
            GuidelinesSource::Default if self.overridden.is_empty() => format!("the built-in defaults ({})", self.defaults.join(", ")),
            GuidelinesSource::Default => format!("the defaults ({}), with {} as edited on this server", self.defaults.join(", "), self.overridden.join(", ")),
        }
    }

    /// The texts used with their fingerprints, as one line; none for a
    /// review from before they were recorded.
    pub fn texts_line(&self) -> Option<String> {
        if self.texts.is_empty() {
            return None;
        }
        let each: Vec<String> = self.texts.iter().map(|t| format!("{} {}", t.name, t.fingerprint)).collect();
        Some(format!("Guideline texts: {}.", each.join(", ")))
    }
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
    /// The OWASP Top 10 category of a security finding, with its edition:
    /// `A05:2025` (`owasp_id`); none for any other finding. The edition is
    /// part of the id because a category's number means something else in
    /// another edition.
    #[serde(default)]
    pub owasp: Option<String>,
    /// The weakness's CWE number, `CWE-89`, validated (`cwe_id`).
    #[serde(default)]
    pub cwe: Option<String>,
}

/// The edition of the OWASP Top 10 the reviewer is asked about and the
/// tags are in (`owasp.org/Top10`, read on 2026-12-21). A new edition is
/// this, `OWASP_TOP_10` and `src/config/guidelines/owasp.md`.
pub const OWASP_EDITION: &str = "2025";

/// The OWASP Top 10 of `OWASP_EDITION`: each category's number and its
/// name. The names are ours, never a model's.
pub const OWASP_TOP_10: [(&str, &str); 10] = [
    ("A01", "Broken Access Control"),
    ("A02", "Security Misconfiguration"),
    ("A03", "Software Supply Chain Failures"),
    ("A04", "Cryptographic Failures"),
    ("A05", "Injection"),
    ("A06", "Insecure Design"),
    ("A07", "Authentication Failures"),
    ("A08", "Software or Data Integrity Failures"),
    ("A09", "Security Logging and Alerting Failures"),
    ("A10", "Mishandling of Exceptional Conditions"),
];

/// A category of the current edition by its number (1 to 10), as stored:
/// `A05:2025`.
pub fn owasp_full_id(n: usize) -> String {
    format!("A{n:02}:{OWASP_EDITION}")
}

/// An OWASP Top 10 category as a model writes it, in its stored spelling
/// with the current edition: `A05`, `a5`, `A05:2025`, `A05 Injection` and
/// `A05:2025-Injection` are all `A05:2025`. `None` for anything that is not
/// one of the ten, and for an id of another edition (`A03:2021`), whose
/// number means another category.
pub fn owasp_id(text: &str) -> Option<String> {
    let t = text.trim();
    let rest = t.strip_prefix(['A', 'a'])?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() || digits.len() > 2 {
        return None;
    }
    let mut after = &rest[digits.len()..];
    if let Some(year_part) = after.strip_prefix(':') {
        let year: String = year_part.chars().take_while(char::is_ascii_digit).collect();
        if year != OWASP_EDITION {
            return None;
        }
        after = &year_part[year.len()..];
    }
    // Only a separator, then words, may follow (`A05 Injection`).
    if !(after.is_empty() || after.starts_with([' ', '-', '\u{2013}', '\u{2014}'])) {
        return None;
    }
    let n: usize = digits.parse().ok()?;
    (1..=10).contains(&n).then(|| owasp_full_id(n))
}

/// A stored tag, checked strictly: exactly `Axx:<edition>` of the current
/// edition; anything else (a bare `A05`, another edition, text) is `None`.
/// What a report or a post prints goes through this, so a stored review
/// from anywhere cannot put its own text there.
pub fn owasp_stored(text: &str) -> Option<String> {
    let id = owasp_id(text)?;
    (id == text).then_some(id)
}

/// The name of a stored category id (`A05:2025` → `Injection`).
pub fn owasp_name(id: &str) -> Option<&'static str> {
    let id = owasp_stored(id)?;
    OWASP_TOP_10.iter().find(|(n, _)| id.starts_with(n)).map(|(_, name)| *name)
}

/// A CWE id in its one spelling, `CWE-89`. Accepted: `CWE`, in any case,
/// then a `-`, a space or nothing, then 1 to 5 digits (`CWE-89`, `cwe 89`,
/// `CWE89`). Anything else (`CWE_89`, `CWE--89`, text after the digits, a
/// bare number) is `None`; a reply's bare number is turned into `CWE-<n>`
/// by its parser, not here.
pub fn cwe_id(text: &str) -> Option<String> {
    let t = text.trim();
    let rest = t.get(..3).filter(|p| p.eq_ignore_ascii_case("cwe")).map(|_| &t[3..])?;
    let digits = rest.strip_prefix(['-', ' ']).unwrap_or(rest);
    if digits.is_empty() || digits.len() > 5 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n: u32 = digits.parse().ok()?;
    (n > 0).then(|| format!("CWE-{n}"))
}

/// A finding's tag in words: `OWASP A05:2025 Injection · CWE-89`; `None`
/// when it has neither. Both stored values are checked again here (an
/// invalid one prints nothing), so only our own words and checked ids are
/// ever printed.
pub fn security_tag(f: &Finding) -> Option<String> {
    let owasp = f.owasp.as_deref().and_then(owasp_stored).and_then(|id| owasp_name(&id).map(|n| format!("OWASP {id} {n}")));
    let cwe = f.cwe.as_deref().and_then(|c| cwe_id(c).filter(|id| id == c));
    match (owasp, cwe) {
        (Some(o), Some(c)) => Some(format!("{o} · {c}")),
        (Some(o), None) => Some(o),
        (None, Some(c)) => Some(c),
        (None, None) => None,
    }
}

/// The findings tagged with a category of the current edition, counted per
/// category in the Top 10's order: `(id, name, count)`, only categories
/// with a finding. Invalid stored tags are not counted.
pub fn by_owasp<'a>(findings: impl IntoIterator<Item = &'a Finding>) -> Vec<(String, &'static str, usize)> {
    let tags: Vec<String> = findings.into_iter().filter_map(|f| f.owasp.as_deref().and_then(owasp_stored)).collect();
    OWASP_TOP_10
        .iter()
        .enumerate()
        .map(|(i, (_, name))| {
            let id = owasp_full_id(i + 1);
            let n = tags.iter().filter(|t| **t == id).count();
            (id, *name, n)
        })
        .filter(|(_, _, n)| *n > 0)
        .collect()
}

/// The count per category of a review's security findings, one held back
/// from posting counted like any other and the heading saying so: the same
/// in the report, the posted summary and the page (`review.js`). `None`
/// without any.
pub fn owasp_counts(posted: &[&Finding], held: &[&Finding]) -> Option<(String, String)> {
    let counts = by_owasp(posted.iter().chain(held).copied());
    if counts.is_empty() {
        return None;
    }
    let included = if by_owasp(held.iter().copied()).is_empty() { "" } else { ", those held back included" };
    let list = counts.iter().map(|(id, name, n)| format!("- {id} {name}: {n}\n")).collect();
    Some((format!("Security findings by OWASP category{included}"), list))
}

impl Finding {
    /// Whether the second look thinks it is wrong (a likely false
    /// positive). It is kept either way.
    pub fn rejected(&self) -> bool {
        self.check.as_ref().is_some_and(|c| c.verdict == Verdict::Rejected)
    }

    /// A secret or a known vulnerability: no rule and no learning holds it
    /// back from posting.
    pub fn always_posted(&self) -> bool {
        [SECRET_SOURCE, DEPENDENCY_SOURCE].contains(&self.source.as_str())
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
    /// The context beyond the diff the reviewer was given (unchanged code
    /// from the repository); `None` when it was off or there was no source
    /// of files (a pasted diff), and in reviews stored before it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<ContextUsed>,
    /// A follow-up review of a pull request: what it covered since an
    /// earlier review and which findings were reported before; `None` for
    /// a first review and in reviews stored before follow-ups.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follow_up: Option<FollowUp>,
    /// What the repository dismissed before, compared with the findings
    /// (decision 0035); `None` when nothing was, and in reviews stored
    /// before it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub learnings: Option<LearningsApplied>,
    /// The repository's review rules in force when it started (decision
    /// 0034); `None` for anything but a pull request of a connected
    /// repository, and in reviews stored before them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rules: Option<ReviewRules>,
    /// The findings kept here but not posted to the pull request, each with
    /// why (`post_review::hold_back`). Never one the check rejected or an
    /// earlier review already reported: those are not posted anyway.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub held_back: Vec<HeldFinding>,
    /// The summary of the change (decision 0038), or why there is none;
    /// `None` when it was not asked for, and in reviews stored before it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change_summary: Option<super::change_summary::ChangeSummary>,
    /// What its ceiling cut (decision 0041): the files left out make it
    /// incomplete; `None` when nothing was cut, and in reviews stored
    /// before it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut: Option<Cut>,
    /// What was not done because the subscription's limit was reached
    /// (decision 0039): files not reviewed for it make it incomplete; `None`
    /// when it was not, and in reviews stored before it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limited: Option<LimitStop>,
    /// What became of each exact fix the reviewer proposed (decision 0042);
    /// empty when none was, and in reviews stored before them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exact_fixes: Vec<FindingFix>,
}

impl Review {
    /// Why this finding was held back from posting, if it was; `None` too
    /// once a person posted it by hand.
    pub fn held(&self, finding_id: &str) -> Option<&HeldBack> {
        self.held_back.iter().find(|h| h.finding_id == finding_id && !h.posted_by_hand).map(|h| &h.reason)
    }

    /// What became of the exact fix proposed with this finding, if one was.
    pub fn exact_fix(&self, finding_id: &str) -> Option<&FindingFix> {
        self.exact_fixes.iter().find(|x| x.finding_id == finding_id)
    }
}

/// A connected repository's review rules (decision 0034). The defaults
/// review and post as without rules.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReviewRules {
    /// Base branches automatic review takes (`shared::globs`); empty: all.
    pub base_branches: Vec<String>,
    /// Automatic review leaves drafts until they are ready.
    pub skip_drafts: bool,
    /// Automatic review leaves pull requests opened by a bot.
    pub skip_bots: bool,
    /// Paths no review sends to the model (`shared::globs`).
    pub ignore_paths: Vec<String>,
    /// Findings below this are held back from posting; `None`: none are.
    pub min_severity: Option<Severity>,
    /// The merge check (`shared::merge_check`, decision 0037): a commit
    /// status that fails when a finding is at this severity or above;
    /// `None`: no status is set.
    pub fail_check_at: Option<Severity>,
    /// Each review adds a short summary of the change (decision 0038): one
    /// more model call.
    pub summary: bool,
    /// Its own ceilings for a review (`shared::ceiling`, decision 0041), in
    /// US dollars and in input tokens; `None`: the server's; 0: none.
    #[serde(default)]
    pub max_cost: Option<f64>,
    #[serde(default)]
    pub max_input_tokens: Option<u64>,
    /// Offers a small, exact fix as a block the author applies with one
    /// click (decision 0042).
    pub one_click_fixes: bool,
    /// Replies to the harness's comments are read and answered in their
    /// thread (decision 0043): a model call each.
    pub answer_replies: bool,
}

impl Default for ReviewRules {
    fn default() -> ReviewRules {
        ReviewRules { base_branches: Vec::new(), skip_drafts: true, skip_bots: false, ignore_paths: Vec::new(), min_severity: None, fail_check_at: None, summary: false, one_click_fixes: true, answer_replies: false, max_cost: None, max_input_tokens: None }
    }
}

impl ReviewRules {
    /// The rules in one line; `None` when they are the defaults.
    pub fn line(&self) -> Option<String> {
        if *self == ReviewRules::default() {
            return None;
        }
        let some = |list: &[String]| match list.len() {
            0..=8 => list.join(", "),
            n => format!("{} and {} more", list[..8].join(", "), n - 8),
        };
        let mut parts = Vec::new();
        if !self.base_branches.is_empty() {
            parts.push(format!("automatic reviews only into {}", some(&self.base_branches)));
        }
        parts.push(match (self.skip_drafts, self.skip_bots) {
            (true, true) => "drafts and bot authors not reviewed automatically".to_string(),
            (true, false) => "drafts not reviewed automatically".to_string(),
            (false, true) => "drafts reviewed automatically, bot authors not".to_string(),
            (false, false) => "drafts reviewed automatically".to_string(),
        });
        if !self.ignore_paths.is_empty() {
            parts.push(format!("paths ignored: {}", some(&self.ignore_paths)));
        }
        if let Some(s) = self.min_severity {
            parts.push(format!("findings below {} not posted", s.name()));
        }
        if let Some(s) = self.fail_check_at {
            parts.push(format!("the merge check fails at or above {}", s.name()));
        }
        if self.summary {
            parts.push("a summary of the change added".to_string());
        }
        if !self.one_click_fixes {
            parts.push("no one-click fixes".to_string());
        }
        for (own, unit) in [(self.max_cost.map(Limit::Usd), "US dollars"), (self.max_input_tokens.map(Limit::InputTokens), "input tokens")] {
            match own {
                Some(l) if l.amount() == 0.0 => parts.push(format!("no ceiling in {unit}")),
                Some(l) => parts.push(format!("a ceiling of {l} per review")),
                None => {}
            }
        }
        if self.answer_replies {
            parts.push("replies to review comments answered".to_string());
        }
        Some(format!("Review rules: {}.", parts.join("; ")))
    }
}

/// Why a finding is kept in the review but not posted. More reasons can be
/// added: whatever shows one uses its words (`why`), never its kind.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HeldBack {
    /// Below the repository's minimum severity to post.
    BelowSeverity { minimum: Severity },
    /// The same kind as one the team dismissed: the learning's id.
    Dismissed { learning: String },
}

impl HeldBack {
    /// The reason, as it reads after "held back: ".
    pub fn why(&self) -> String {
        match self {
            HeldBack::BelowSeverity { minimum } => format!("below this repository's minimum severity to post, {}", minimum.name()),
            HeldBack::Dismissed { .. } => "dismissed before in this repository".into(),
        }
    }

    /// Whether a finding held back for this reason still counts for the
    /// merge check. Below the minimum to post it does: nobody said it is
    /// wrong, and the check's line is the repository's own choice. A reason
    /// that says the team does not want the finding does not.
    pub fn counts_for_check(&self) -> bool {
        match self {
            HeldBack::BelowSeverity { .. } => true,
            HeldBack::Dismissed { .. } => false,
        }
    }
}

/// A finding held back from posting.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HeldFinding {
    pub finding_id: String,
    pub reason: HeldBack,
    /// A person ticked it when posting by hand, so the author has seen it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub posted_by_hand: bool,
}

/// A finding of an earlier review of the same pull request, at the head
/// that review covered (a follow-up's `carried` ones: moved to its head).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EarlierFinding {
    /// The review that first reported it (an id the caller gives).
    pub review_id: String,
    pub finding: Finding,
}

/// What a follow-up review is asked to do: review the commits since
/// `head` (the head an earlier review covered), and say which of its
/// findings the earlier ones already reported.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Since {
    /// The head the earlier review covered (a commit id).
    pub head: String,
    /// The earlier findings, at that head, the check did not reject.
    pub earlier: Vec<EarlierFinding>,
    /// Earlier findings the author was never told of (held back from
    /// posting) that still count for the merge check, at that head. Never
    /// "already reported": only kept so the check does not lose them.
    #[serde(default)]
    pub unposted: Vec<EarlierFinding>,
    /// Part of the pull request was not reviewed by the earlier review, or
    /// by one before it, and nothing has reviewed it whole since. Not said
    /// for files a ceiling left out: `left_out` names those.
    #[serde(default)]
    pub incomplete: bool,
    /// The files a ceiling left out that nothing has reviewed since.
    #[serde(default)]
    pub left_out: Vec<RankedFile>,
    /// Set: review those files now, at the same head (decision 0041);
    /// otherwise the commits since it are.
    #[serde(default)]
    pub rest: Option<Rest>,
}

/// A review of the files an earlier one of the same head left out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rest {
    /// The files asked for: every one left out.
    pub files: Vec<String>,
    /// The files the reviews before it reviewed at this head; 0: not known
    /// (they reviewed only some commits).
    pub before: u32,
}

/// An earlier finding that still stands though a follow-up's own lists do
/// not show it at its weight, for the merge check: one never posted whose
/// lines the new commits left as they were, or one found again on such
/// lines that this time was graded lower or doubted by the second look
/// (looking at less of the pull request again is no reason to pass it).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StillOpen {
    pub review_id: String,
    /// As it was judged earlier, at the head reviewed now; of the two
    /// severities the graver.
    pub finding: Finding,
    /// It was held back from posting.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unposted: bool,
    /// This review's finding that is the same one, when it was found again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub same_as: Option<String>,
}

/// A finding of this review that an earlier one already reported.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SameAs {
    /// This review's finding.
    pub finding_id: String,
    /// The earlier review and its finding.
    pub review_id: String,
    pub earlier_id: String,
    /// The new commits changed its lines, or the heads could not be
    /// compared: what was agreed about it before no longer holds.
    #[serde(default)]
    pub lines_changed: bool,
}

/// An earlier finding whose line the new commits changed: a statement
/// about the lines, never a claim that it is fixed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LinesChanged {
    pub review_id: String,
    /// The earlier finding as it was reported (its file and line at the
    /// earlier head).
    pub finding: Finding,
}

/// What a follow-up review covered and how its findings relate to the
/// earlier ones (`match_findings`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FollowUp {
    /// The head the earlier review covered.
    pub since: String,
    /// The head reviewed now.
    pub head: String,
    /// Set when the whole pull request was reviewed instead of the new
    /// commits: why (its history was rewritten, or the comparison failed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub whole: Option<String>,
    /// This review's findings an earlier review already reported.
    pub already_reported: Vec<SameAs>,
    /// Earlier findings whose line the new commits changed or removed.
    pub lines_changed: Vec<LinesChanged>,
    /// Earlier findings compared against.
    pub earlier: u32,
    /// The earlier findings not found again whose lines the new commits
    /// left as they were, moved to the head reviewed now, for the next
    /// follow-up to compare against (none after a whole review).
    #[serde(default)]
    pub carried: Vec<EarlierFinding>,
    /// What else of the earlier findings still counts for the merge check
    /// (none after a whole review).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub still_open: Vec<StillOpen>,
    /// The severities of earlier findings never posted whose lines the new
    /// commits changed: they no longer count.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unposted_changed: Vec<Severity>,
    /// Part of the pull request was never reviewed: an earlier review was
    /// incomplete and this one covered only the commits since.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub earlier_incomplete: bool,
    /// Files of the pull request a ceiling left out earlier, still not
    /// reviewed: this review covered only the commits since.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_reviewed: Vec<RankedFile>,
    /// Set: it reviewed the files the earlier review left out, at the same
    /// head, and there were no new commits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rest: Option<Rest>,
}

/// A short commit id for a sentence.
pub fn short_sha(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

impl FollowUp {
    /// Whether this review's finding was already reported.
    pub fn already(&self, finding_id: &str) -> bool {
        self.already_reported.iter().any(|s| s.finding_id == finding_id)
    }

    /// The findings not rejected, as (new, already reported).
    pub fn counts(&self, findings: &[Finding]) -> (usize, usize) {
        let kept: Vec<&Finding> = findings.iter().filter(|f| !f.rejected()).collect();
        let already = kept.iter().filter(|f| self.already(&f.id)).count();
        (kept.len() - already, already)
    }

    /// The follow-up in one line: "Follow-up of the commits since abc1234
    /// (now def5678): 1 new finding, 2 already reported (not repeated), 1
    /// earlier finding whose lines were changed."
    pub fn line(&self, findings: &[Finding]) -> String {
        let (new, already) = self.counts(findings);
        if let Some(rest) = &self.rest {
            return format!(
                "The rest of the review of {}: the {} its ceiling left out. {}, {already} already reported (not repeated).",
                short_sha(&self.head),
                plural(rest.files.len(), "file", "files"),
                plural(new, "new finding", "new findings")
            );
        }
        let what = match &self.whole {
            Some(why) => format!("Follow-up of {}, reviewed whole: {why}", short_sha(&self.head)),
            None => format!("Follow-up of the commits since {} (now {})", short_sha(&self.since), short_sha(&self.head)),
        };
        let changed = match (&self.whole, self.lines_changed.len()) {
            (Some(_), _) => "which earlier lines changed is not known".to_string(),
            (None, n) => format!("{} whose lines were changed", plural(n, "earlier finding", "earlier findings")),
        };
        format!("{what}: {}, {} already reported (not repeated), {changed}.", plural(new, "new finding", "new findings"), already)
    }
}

/// How two commits of a repository compare (`GitHost::compare`).
#[derive(Debug, Clone, PartialEq)]
pub struct Comparison {
    /// The host's word: `ahead` (the head descends from the base),
    /// `identical`, `behind` or `diverged`.
    pub status: String,
    /// The unified diff from the base to the head; empty unless `ahead`.
    pub diff: String,
}

/// Whether a pull request is open, closed without merging, or merged.
/// Anything else read back (a value stored by a later version) is
/// `Unknown`, never mistaken for one of the three.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PullStatus {
    Open,
    Closed,
    Merged,
    #[serde(other)]
    Unknown,
}

impl PullStatus {
    pub fn name(self) -> &'static str {
        match self {
            PullStatus::Open => "open",
            PullStatus::Closed => "closed",
            PullStatus::Merged => "merged",
            PullStatus::Unknown => "unknown",
        }
    }

    /// The status a word names; `Unknown` for any other.
    pub fn parse(s: &str) -> PullStatus {
        match s {
            "open" => PullStatus::Open,
            "closed" => PullStatus::Closed,
            "merged" => PullStatus::Merged,
            _ => PullStatus::Unknown,
        }
    }
}

/// Where a pull request stands now (`GitHost::pull_state`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PullState {
    pub state: PullStatus,
    /// The commit at its head (at closing, for a closed one).
    pub head_sha: String,
    /// When it was closed or merged; `None` while open.
    pub closed_at: Option<DateTime<Utc>>,
}

/// One line comment of a posted review, with the counts of the reactions
/// on it (`GitHost::review_comments`). Only counts: no author, no text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommentReactions {
    /// The host's id of the review the comment belongs to
    /// (`pull_request_review_id`), when the answer gives it.
    pub review_id: Option<u64>,
    pub path: String,
    /// The line it was posted on: GitHub's `original_line`, which stays
    /// when later commits make the comment outdated (its `line` is then
    /// null); `line` only when `original_line` is missing.
    pub line: Option<u32>,
    /// `+1` reactions.
    pub up: u32,
    /// `-1` reactions.
    pub down: u32,
}

/// What the context beyond the diff was built from and what it gave.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ContextUsed {
    /// Source files whose names and definitions were indexed.
    pub files_indexed: u32,
    /// Definitions found in them.
    pub symbols: u32,
    /// Pieces of unchanged code given to the reviewer, over every batch.
    pub pieces: u32,
    /// Pieces found but left out to stay within the budget.
    pub left_out: u32,
    /// Source files the index left out (over its limits, or unreadable).
    #[serde(default)]
    pub files_left_out: u32,
    /// The git host listed only part of the repository's files.
    #[serde(default)]
    pub truncated_tree: bool,
    /// Seconds spent indexing and reading the context.
    pub seconds: f64,
    /// Why there is no context, when the index could not be built: the
    /// review went on without it (the diff was still reviewed in full).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl ContextUsed {
    /// The context in one line: "Context: 14 pieces from 212 indexed files".
    pub fn line(&self) -> String {
        if let Some(e) = &self.error {
            return format!("Context: none (the repository could not be indexed: {e}); the diff was reviewed without it.");
        }
        let mut out = format!("Context: {} from {} indexed {}", plural(self.pieces as usize, "piece", "pieces"), self.files_indexed, if self.files_indexed == 1 { "file" } else { "files" });
        if self.left_out > 0 {
            out.push_str(&format!(", {} left out for the size budget", plural(self.left_out as usize, "piece", "pieces")));
        }
        if self.files_left_out > 0 {
            out.push_str(&format!(", {} not indexed", plural(self.files_left_out as usize, "file", "files")));
        }
        if self.truncated_tree {
            out.push_str(", the host listed only part of the repository");
        }
        out.push('.');
        out
    }
}

/// `text` with every `<tag` and `</tag` (any case) written `&lt;tag` and
/// `&lt;/tag`, so text from a repository put inside a marked
/// `<tag>…</tag>` block can never close it or open another.
pub fn neutralise_tag(text: &str, tag: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let tag = tag.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for (i, _) in lower.match_indices('<') {
        let rest = lower[i + 1..].trim_start();
        let rest = rest.strip_prefix('/').unwrap_or(rest).trim_start();
        if rest.starts_with(&tag) && !rest[tag.len()..].starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
            out.push_str(&text[last..i]);
            out.push_str("&lt;");
            last = i + 1;
        }
    }
    out.push_str(&text[last..]);
    out
}

/// A file of a repository as a source of files lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    /// Relative to the repository's root, with `/`.
    pub path: String,
    /// The content id (a git blob id) when the source has one; the same id
    /// is the same content, whichever repository or revision it is in.
    pub blob: Option<String>,
    pub size: u64,
}

/// A repository's files at a commit, as a git host lists them.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Tree {
    pub files: Vec<FileEntry>,
    /// The host listed only part of them.
    pub truncated: bool,
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

impl Review {
    /// Whether this finding was held back as the same kind as one dismissed
    /// before, posted by hand since or not.
    pub fn dismissed(&self, finding_id: &str) -> bool {
        self.held_back.iter().any(|h| h.finding_id == finding_id && matches!(h.reason, HeldBack::Dismissed { .. }))
    }

    /// What its learnings did beside holding back, in one line
    /// (`LearningsApplied::line`): the matches not held back are labelled.
    /// Those are critical ones: a finding that is never posted (rejected,
    /// already reported) or always (a secret, a known vulnerability) is
    /// never compared, and any other match is dismissed (`hold_back`).
    pub fn learnings_line(&self) -> Option<String> {
        let l = self.learnings.as_ref()?;
        l.line(l.matches.iter().filter(|m| !self.dismissed(&m.finding_id)).count())
    }

    /// Whether it is incomplete only because its ceiling left files out,
    /// which are known by name; nothing went wrong.
    pub fn only_cut(&self) -> bool {
        self.status == Status::Incomplete && self.cut.as_ref().is_some_and(|c| !c.left_out.is_empty()) && self.skipped.iter().all(|s| s.by_design)
    }

    /// The files of the change a ceiling left out that nothing has reviewed
    /// yet: this review's, then those an earlier one left out; each once.
    pub fn not_yet_reviewed(&self) -> Vec<&RankedFile> {
        let mut out: Vec<&RankedFile> = Vec::new();
        for f in self.cut.iter().flat_map(|c| &c.left_out).chain(self.follow_up.iter().flat_map(|u| &u.not_reviewed)) {
            if !out.iter().any(|o| o.file == f.file) {
                out.push(f);
            }
        }
        out
    }

    /// "Not reviewed: a.rs, b.rs and 78 more." of those files; `None`: none.
    pub fn not_reviewed_line(&self) -> Option<String> {
        let files: Vec<RankedFile> = self.not_yet_reviewed().into_iter().cloned().collect();
        (!files.is_empty()).then(|| format!("Not reviewed: {}.", named(&files)))
    }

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
        let failed = self.skipped.iter().filter(|s| !s.by_design).count();
        if let Some(stop) = self.limited.as_ref().filter(|s| s.files > 0) {
            let failed = failed.saturating_sub(stop.files as usize);
            let other = if failed > 0 { format!(" {} could not be reviewed for another reason.", plural(failed, "part", "parts")) } else { String::new() };
            let cut = self.cut.as_ref().filter(|c| !c.left_out.is_empty()).map(|c| format!(" {}", c.line())).unwrap_or_default();
            return format!("Review incomplete: {} {} reviewed, {found} so far.{other}{cut} This is not a clean result.", stop.line(), capital(&files));
        }
        // Every file was read, and a second look was not made.
        let after = |said: String| match &self.limited {
            Some(stop) => format!("{said} {}", capital(&stop.line())),
            None => said,
        };
        after(self.ended(failed, &files, &found))
    }

    fn ended(&self, failed: usize, files: &str, found: &str) -> String {
        if let Some(cut) = self.cut.as_ref().filter(|c| !c.left_out.is_empty()) {
            let other = if failed > 0 { format!(" {} could not be reviewed for another reason.", plural(failed, "part", "parts")) } else { String::new() };
            return format!("{} {} so far.{other} This is not a complete review, and not a clean result.", cut.line(), capital(found));
        }
        let unseen = self.not_yet_reviewed().len();
        match self.status {
            // What a ceiling left out earlier is still not reviewed.
            Status::Complete if unseen > 0 => format!(
                "New commits reviewed: {files}, {found}. {} of this pull request {} still not reviewed: the ceiling of an earlier review was reached. This is not a clean result.",
                plural(unseen, "file", "files"),
                if unseen == 1 { "is" } else { "are" }
            ),
            Status::Complete if self.follow_up.as_ref().is_some_and(|u| u.rest.is_some() && !u.earlier_incomplete) => {
                let before = self.follow_up.iter().filter_map(|u| u.rest.as_ref()).map(|r| r.before as usize).sum::<usize>();
                let all = if before > 0 { format!("all {} files are", before + self.files_reviewed.len()) } else { "every file is".to_string() };
                format!("Review complete: the {files} left out before reviewed, {found} in them; with the review before it, {all} reviewed.")
            }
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
    /// The host says the author is a bot (GitHub's user type `Bot`), never
    /// guessed from the name.
    #[serde(default)]
    pub author_is_bot: bool,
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
    /// The first line, for a comment on more than one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_line: Option<u32>,
    /// The line, or the last of several.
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

/// Whether a finding of an evaluation run was real, as its case says
/// (`score_review`) or as a person relabelled it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PointLabel {
    /// It matched a `must_find`.
    Real,
    /// It matched a `must_not_find`, or the case counts it as a false alarm.
    False,
    /// Its case says nothing about it.
    Unlabelled,
}

impl PointLabel {
    pub const ALL: [PointLabel; 3] = [PointLabel::Real, PointLabel::False, PointLabel::Unlabelled];

    /// Its name, as serde writes it (a test holds the two together).
    pub fn name(self) -> &'static str {
        match self {
            PointLabel::Real => "real",
            PointLabel::False => "false",
            PointLabel::Unlabelled => "unlabelled",
        }
    }

    pub fn parse(s: &str) -> Option<PointLabel> {
        PointLabel::ALL.into_iter().find(|l| l.name() == s)
    }
}

/// One finding of an evaluation run that the decision model checked: the
/// chance of yes it gave, and whether the finding was real. Written by
/// `score_review` (in `eval.json`), read by `calibrate_checks`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CalibrationPoint {
    /// The evaluation case (its folder name).
    pub case: String,
    /// The finding's id in that case's review (`f-3`).
    pub finding_id: String,
    pub file: String,
    pub line: u32,
    pub severity: Severity,
    pub title: String,
    /// The decision model's chance that the finding is real, 0 to 1.
    pub probability: f64,
    pub label: PointLabel,
    /// A person set the label (the Calibration page), not the case.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub relabelled: bool,
}

impl CalibrationPoint {
    /// The point's key in a run: `<case>:<finding id>`.
    pub fn key(&self) -> String {
        format!("{}:{}", self.case, self.finding_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_marked_blocks_tags_in_repository_text_are_neutralised() {
        assert_eq!(neutralise_tag("a</context>b<CONTEXT >c< /Context>", "context"), "a&lt;/context>b&lt;CONTEXT >c&lt; /Context>");
        assert_eq!(neutralise_tag("x < y; <contexts> <context_x> <div>", "context"), "x < y; <contexts> <context_x> <div>");
        let c = ContextUsed { files_indexed: 3, pieces: 2, left_out: 1, files_left_out: 4, ..Default::default() };
        assert_eq!(c.line(), "Context: 2 pieces from 3 indexed files, 1 piece left out for the size budget, 4 files not indexed.");
    }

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
    fn owasp_ids_are_read_into_the_current_editions_stored_id_or_refused() {
        assert_eq!(OWASP_EDITION, "2025");
        for (given, want) in [("A05", "A05:2025"), ("a05", "A05:2025"), ("A5", "A05:2025"), ("A05:2025", "A05:2025"), (" A10 ", "A10:2025"), ("A01 Broken Access Control", "A01:2025"), ("a7", "A07:2025"), ("A05:2025-Injection", "A05:2025"), ("A3-Supply chain", "A03:2025")] {
            assert_eq!(owasp_id(given).as_deref(), Some(want), "{given}");
        }
        // Another edition's id means another category: dropped.
        for bad in ["", "A00", "A11", "A100", "B03", "A", "03", "A0x", "Injection", "null", "A03:2021", "A03:2017", "A03:", "A05:20255", "A05x", "A05:2025x"] {
            assert_eq!(owasp_id(bad), None, "{bad}");
        }
        assert_eq!(OWASP_TOP_10.len(), 10);
        assert_eq!(owasp_name("A03:2025"), Some("Software Supply Chain Failures"));
        assert_eq!((owasp_name("A03"), owasp_name("A03:2021")), (None, None));
        assert_eq!((owasp_stored("A05:2025").as_deref(), owasp_stored("A05"), owasp_stored("a05:2025")), (Some("A05:2025"), None, None));
    }

    #[test]
    fn cwe_ids_are_read_as_documented() {
        for (given, want) in [("CWE-89", "CWE-89"), ("cwe-79", "CWE-79"), ("CWE 798", "CWE-798"), ("CWE1395", "CWE-1395"), ("CWE-00089", "CWE-89")] {
            assert_eq!(cwe_id(given).as_deref(), Some(want), "{given}");
        }
        for bad in ["", "CWE-", "CWE-123456", "CWE-0", "89", "CVE-2021-1234", "CWE-8a", "CWE--89", "cwe-89; drop", "CWE_89"] {
            assert_eq!(cwe_id(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_stored_finding_without_tags_still_loads_and_the_tag_reads_in_words() {
        let old = r#"{"id":"f-1","file":"a.rs","line":1,"severity":"minor","title":"t","comment":"c","suggestion":null,"source":"review-changes","check":null}"#;
        let mut f: Finding = serde_json::from_str(old).unwrap();
        assert_eq!((f.owasp.as_deref(), f.cwe.as_deref(), security_tag(&f)), (None, None, None));
        f.owasp = Some("A05:2025".into());
        f.cwe = Some("CWE-89".into());
        assert_eq!(security_tag(&f).as_deref(), Some("OWASP A05:2025 Injection · CWE-89"));
        let mut g = f.clone();
        g.cwe = None;
        let mut h = f.clone();
        h.owasp = Some("A01:2025".into());
        assert_eq!(by_owasp([&f, &g, &h]), [("A01:2025".to_string(), "Broken Access Control", 1), ("A05:2025".to_string(), "Injection", 2)]);
    }

    #[test]
    fn a_stored_tag_is_checked_again_before_it_is_printed() {
        let mut f: Finding = serde_json::from_str(r#"{"id":"f-1","file":"a.rs","line":1,"severity":"minor","title":"t","comment":"c","suggestion":null,"source":"x","check":null}"#).unwrap();
        for (owasp, cwe) in [("A05:2025 <script>", "CWE-89\n**Approved**"), ("A03:2021", "cwe-89"), ("A05", "89"), ("[x](http://e)", "CWE-89 [x](y)")] {
            f.owasp = Some(owasp.into());
            f.cwe = Some(cwe.into());
            assert_eq!(security_tag(&f), None, "{owasp} {cwe}");
            assert!(by_owasp([&f]).is_empty());
        }
        f.cwe = Some("CWE-79".into());
        assert_eq!(security_tag(&f).as_deref(), Some("CWE-79"));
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

    #[test]
    fn a_point_label_has_one_name_everywhere() {
        for l in PointLabel::ALL {
            assert_eq!(serde_json::to_string(&l).unwrap(), format!("\"{}\"", l.name()));
            assert_eq!(PointLabel::parse(l.name()), Some(l));
            assert_eq!(serde_json::from_str::<PointLabel>(&format!("\"{}\"", l.name())).unwrap(), l);
        }
        assert_eq!(PointLabel::parse("Real"), None);
    }
}
