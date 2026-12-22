//! What a team turned down in a repository ("we do not flag this here"):
//! a `Learning`, where it applies (`in_scope`), where a run reads a
//! repository's learnings (`Store`), and what a review records of them
//! (`LearningsApplied`). Plain data; the comparing is `match_learnings`'
//! job, keeping them is the learnings module's (decision 0035).

use super::globs::{Globs, Kind, MAX_CHARS};
use serde::{Deserialize, Serialize};

/// The longest reason a person may give, in characters.
pub const MAX_REASON: usize = 500;

/// A kind of finding a person turned down in a repository. Its texts are a
/// model's (from the finding) and a person's: data wherever they go.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Learning {
    pub id: String,
    pub title: String,
    pub comment: String,
    /// The file of the finding turned down; empty when there was none.
    pub file: String,
    pub owasp: Option<String>,
    pub cwe: Option<String>,
    /// Why, in the person's words; empty when not given.
    pub reason: String,
    /// The paths it applies to (`in_scope`); empty: the whole repository.
    pub scope: String,
}

/// Where a run reads a repository's learnings that are switched on: the
/// learnings module's table, handed over by the shell. Called at most once
/// per run, from the run's own (blocking) thread.
pub trait Store: Send + Sync + std::fmt::Debug {
    fn read(&self, repository: &str) -> anyhow::Result<Vec<Learning>>;
}

/// How findings were compared with the learnings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComparedBy {
    /// The decision model, one yes/no question per finding and learning.
    #[default]
    Decision,
    /// No decision model: only a finding with the same title and tags.
    SameTitle,
}

/// A finding of the same kind as a learning.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LearningMatch {
    pub finding_id: String,
    /// The learning's id.
    pub learning: String,
    /// The decision model's chance that it is the same kind, 0 to 1;
    /// `None` when compared by title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chance: Option<f64>,
    /// How many learnings the finding was compared with, a question each;
    /// `learning` is the one with the highest chance.
    #[serde(default)]
    pub compared: u32,
}

/// What a review did with its repository's learnings.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LearningsApplied {
    /// The repository's learnings switched on when the comparing started.
    pub known: u32,
    #[serde(default)]
    pub by: ComparedBy,
    pub matches: Vec<LearningMatch>,
    /// Findings that could not be compared: nothing was held back for them.
    #[serde(default)]
    pub failed: u32,
    /// Why they could not be, or why the learnings could not be read (then
    /// nothing was compared).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

impl LearningsApplied {
    pub fn of(&self, finding_id: &str) -> Option<&LearningMatch> {
        self.matches.iter().find(|m| m.finding_id == finding_id)
    }

    /// What the reader should know beside what was held back (the review's
    /// own list counts that), in one line; `None` when there is nothing.
    /// `labelled`: the matches not held back (`Review::learnings_line`).
    pub fn line(&self, labelled: usize) -> Option<String> {
        let mut said = Vec::new();
        if labelled > 0 {
            said.push(format!("{} the same kind as one dismissed before and reported all the same: a critical finding is never held back.", plural(labelled, "finding is", "findings are")));
        }
        if self.by == ComparedBy::SameTitle {
            said.push("Without a decision model, only findings with the same title as a dismissed one were compared.".into());
        }
        if let Some(why) = &self.error {
            said.push(match self.failed {
                0 => format!("What this repository dismissed before could not be read ({why}), so nothing was held back for that."),
                n => format!("{} could not be compared with what was dismissed before ({why}), so {} not held back for that.", plural(n as usize, "finding", "findings"), if n == 1 { "it was" } else { "they were" }),
            });
        }
        (!said.is_empty()).then(|| said.join(" "))
    }
}

impl LearningMatch {
    /// How it was found to be the same kind.
    pub fn how(&self) -> String {
        match self.chance {
            Some(p) => format!("{}% the same kind", (p * 100.0 + 1e-6).floor()),
            None => "the same title".into(),
        }
    }

    /// The label a report or a comment carries.
    pub fn label(&self) -> String {
        format!("Dismissed before in this repository ({})", self.how())
    }
}

/// A scope's patterns: itself, and everything under it when it names a
/// folder. `src/legacy/` is short for `src/legacy/**`.
fn patterns(scope: &str) -> [String; 2] {
    [scope.to_string(), format!("{}/**", scope.trim_end_matches("/**"))]
}

/// The longest scope: with `/**` after it, still a pattern `globs` takes.
const MAX_SCOPE_CHARS: usize = MAX_CHARS - "/**".len();

/// A scope as a person wrote it, checked: one path pattern (`globs`; a
/// folder's path is also everything under it). Empty: the whole
/// repository. Each error is a sentence.
pub fn check_scope(raw: &str) -> Result<String, String> {
    let s = raw.trim();
    let s = s.strip_suffix('/').filter(|f| !f.is_empty()).map_or(s.to_string(), |folder| format!("{folder}/**"));
    // Its folder pattern has to fit too: a longer one would match nothing.
    if s.trim_end_matches("/**").chars().count() > MAX_SCOPE_CHARS {
        return Err(format!("The path is longer than {MAX_SCOPE_CHARS} characters."));
    }
    if !s.is_empty() {
        Globs::checked(&patterns(&s), Kind::Path, "path")?;
    }
    Ok(s)
}

/// Whether `path` is in `scope`: always when it is empty.
pub fn in_scope(scope: &str, path: &str) -> bool {
    scope.is_empty() || Globs::stored(&patterns(scope), Kind::Path).first_match(path).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scope_is_the_repository_a_folder_a_file_or_a_pattern() {
        for (scope, path, want) in [
            ("", "any/where.rs", true),
            ("src/legacy", "src/legacy/deep/a.rs", true),
            ("src/legacy/", "src/legacy/deep/a.rs", true),
            ("src/legacy/", "src/legacy", false),
            ("src/legacy", "src/legacy2/a.rs", false),
            ("src/legacy", "app/src/legacy/a.rs", false),
            ("legacy", "legacy/a.rs", true),
            ("src/a.rs", "src/a.rs", true),
            // As the review rules read it: no slash is a file's name anywhere.
            ("*.ts", "src/a.ts", true),
            ("/*.ts", "src/a.ts", false),
            ("**/*.ts", "src/deep/a.tsx", false),
            ("tests/**", "tests/a/b.rs", true),
            ("src/*/", "src/a/deep/x.rs", true),
            ("src/*/", "src/x.rs", false),
            ("**/gen/", "app/gen/x.rs", true),
            ("**", "a/b.rs", true),
        ] {
            assert_eq!(in_scope(&check_scope(scope).unwrap(), path), want, "{scope} {path}");
        }
    }

    #[test]
    fn a_scope_is_checked_as_the_review_rules_patterns_are() {
        assert_eq!(check_scope("  "), Ok(String::new()));
        assert_eq!(check_scope(" src/legacy/ "), Ok("src/legacy/**".into()));
        for bad in ["/", "//", "../x", "a/./b", "a\\b", "a//b", "a\nb", "./", "!x", "src/**.ts", "x/**/"] {
            let said = check_scope(bad);
            assert_eq!(said.is_err(), bad != "x/**/", "{bad}: {said:?}");
        }
        assert_eq!(check_scope("a//b").unwrap_err(), "The path \"a//b\" has an empty part between slashes.");
        // The limit is on what the person wrote, and the longest one works.
        let longest = "x".repeat(197);
        for ending in ["", "/", "/**"] {
            let scope = check_scope(&format!("{longest}{ending}")).unwrap();
            assert!(in_scope(&scope, &format!("{longest}/a.rs")), "{ending}");
            assert_eq!(check_scope(&format!("x{longest}{ending}")).unwrap_err(), "The path is longer than 197 characters.");
        }
    }

    #[test]
    fn the_line_says_what_was_only_labelled_and_what_failed() {
        let m = |id: &str| LearningMatch { finding_id: id.into(), learning: "l".into(), chance: Some(0.999), compared: 1 };
        let mut a = LearningsApplied { known: 2, matches: vec![m("f-1")], ..Default::default() };
        assert_eq!(a.line(1).unwrap(), "1 finding is the same kind as one dismissed before and reported all the same: a critical finding is never held back.");
        assert_eq!(a.matches[0].label(), "Dismissed before in this repository (99% the same kind)");
        // Not one percent too few for a chance binary cannot hold.
        a.matches[0].chance = Some(0.57);
        assert_eq!(a.matches[0].how(), "57% the same kind");
        // What is held back is said by the review's own list, not here.
        assert_eq!(a.line(0), None);
        a.by = ComparedBy::SameTitle;
        assert!(a.line(0).unwrap().starts_with("Without a decision model"));
        a = LearningsApplied { error: Some("no connection".into()), failed: 2, ..Default::default() };
        assert_eq!(a.line(0).unwrap(), "2 findings could not be compared with what was dismissed before (no connection), so they were not held back for that.");
        a.failed = 0;
        assert!(a.line(0).unwrap().contains("could not be read (no connection), so nothing was held back for that."));
    }
}
