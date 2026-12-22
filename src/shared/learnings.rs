//! What a team turned down in a repository ("we do not flag this here"):
//! a `Learning`, where it applies (`in_scope`), where a run reads a
//! repository's learnings (`Store`), and what a review records of them
//! (`LearningsApplied`). Plain data; the comparing is `match_learnings`'
//! job, keeping them is the learnings module's (decision 0035).

use serde::{Deserialize, Serialize};

/// The longest reason a person may give, in characters.
pub const MAX_REASON: usize = 500;
/// The longest scope, in characters.
pub const MAX_SCOPE: usize = 200;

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
    /// False for a finding that is never held back (a critical one): it is
    /// labelled and posted.
    pub held_back: bool,
    /// Held back, but a person ticked it when posting by hand, so the pull
    /// request has it: from then on it counts as reported.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub posted_by_hand: bool,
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

/// How many findings were held back, in a sentence; `None` for none.
pub fn held_sentence(held: usize) -> Option<String> {
    (held > 0).then(|| format!("{} held back: the same kind was dismissed before in this repository.", plural(held, "finding was", "findings were")))
}

impl LearningsApplied {
    /// How many are held back now (one posted by hand is not).
    pub fn held(&self) -> usize {
        self.matches.iter().filter(|m| m.is_held()).count()
    }

    pub fn of(&self, finding_id: &str) -> Option<&LearningMatch> {
        self.matches.iter().find(|m| m.finding_id == finding_id)
    }

    /// What the reader should know, in one line; `None` when the learnings
    /// changed nothing and the comparing worked.
    pub fn line(&self) -> Option<String> {
        let mut said = Vec::new();
        let labelled = self.matches.iter().filter(|m| !m.held_back).count();
        said.extend(held_sentence(self.held()));
        if labelled > 0 {
            said.push(format!("{} the same kind as one dismissed before and reported all the same: a critical finding is never held back.", plural(labelled, "finding is", "findings are")));
        }
        let by_hand = self.matches.iter().filter(|m| m.posted_by_hand).count();
        if by_hand > 0 {
            said.push(format!("{} the same kind as one dismissed before and posted by hand.", plural(by_hand, "finding was", "findings were")));
        }
        if self.by == ComparedBy::SameTitle {
            said.push("Without a decision model, only findings with the same title as a dismissed one were compared.".into());
        }
        if let Some(why) = &self.error {
            said.push(match self.failed {
                0 => format!("What this repository dismissed before could not be read ({why}), so nothing was held back."),
                n => format!("{} could not be compared with what was dismissed before ({why}), so nothing was held back for {}.", plural(n as usize, "finding", "findings"), if n == 1 { "it" } else { "them" }),
            });
        }
        (!said.is_empty()).then(|| said.join(" "))
    }
}

impl LearningMatch {
    /// Whether the finding is held back: not posted, unless by hand.
    pub fn is_held(&self) -> bool {
        self.held_back && !self.posted_by_hand
    }

    /// The label a report or a comment carries.
    pub fn label(&self) -> String {
        match self.chance {
            Some(p) => format!("Dismissed before in this repository ({}% the same kind)", (p * 100.0 + 1e-6).floor()),
            None => "Dismissed before in this repository (the same title)".into(),
        }
    }
}

/// A scope as a person wrote it, checked: a path prefix or a glob,
/// relative to the repository's root. Empty: the whole repository. Each
/// error is a sentence.
pub fn check_scope(raw: &str) -> Result<String, String> {
    let s = raw.trim();
    if s.is_empty() {
        return Ok(String::new());
    }
    if s.chars().count() > MAX_SCOPE {
        return Err(format!("The path is longer than {MAX_SCOPE} characters."));
    }
    let s = s.strip_prefix("./").unwrap_or(s);
    if s.is_empty() || s.starts_with('/') || s.contains('\\') || s.contains("//") || s.chars().any(char::is_control) || s.split('/').any(|p| p == ".." || p == ".") {
        return Err("The path must be relative to the repository's root, such as src/legacy/ or tests/**/*.ts.".into());
    }
    Ok(s.to_string())
}

/// Whether `path` is in `scope`: always when it is empty; with `*` or `?`
/// it is a glob over the whole path (`?` one character and `*` any number,
/// neither a `/`; `**` any number, `/` included; `**/` also nothing);
/// one that ends with `/` is everything under the folders it matches;
/// else the path itself or a folder it is under.
pub fn in_scope(scope: &str, path: &str) -> bool {
    if scope.is_empty() {
        return true;
    }
    if scope.contains(['*', '?']) {
        return if scope.ends_with('/') { glob(&format!("{scope}**"), path) } else { glob(scope, path) };
    }
    let folder = scope.trim_end_matches('/');
    path.strip_prefix(folder).is_some_and(|rest| rest.starts_with('/') || rest.is_empty() && !scope.ends_with('/'))
}

/// `in_scope`'s glob, by the positions of `path` reachable after each part
/// of the pattern: its work is bounded by the two lengths multiplied.
fn glob(pattern: &str, path: &str) -> bool {
    let (p, s): (Vec<char>, Vec<char>) = (pattern.chars().collect(), path.chars().collect());
    // at[j]: the pattern so far matches the first j characters.
    let mut at = vec![false; s.len() + 1];
    at[0] = true;
    let mut i = 0;
    while i < p.len() {
        let mut next = vec![false; s.len() + 1];
        if p[i] == '*' {
            let any = p.get(i + 1) == Some(&'*');
            i += if any { 2 } else { 1 };
            // `**/` at the start of a folder: any folders, or none.
            let folders = any && p.get(i) == Some(&'/') && (i == 2 || p[i - 3] == '/');
            i += usize::from(folders);
            let mut open = false;
            for j in 0..=s.len() {
                if folders {
                    next[j] = at[j] || (open && j > 0 && s[j - 1] == '/');
                    open |= at[j];
                } else {
                    open = at[j] || (open && (any || s[j - 1] != '/'));
                    next[j] = open;
                }
            }
        } else {
            for j in 0..s.len() {
                next[j + 1] = at[j] && (s[j] == p[i] || p[i] == '?' && s[j] != '/');
            }
            i += 1;
        }
        at = next;
    }
    at[s.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scope_is_the_repository_a_folder_a_file_or_a_glob() {
        for (scope, path, want) in [
            ("", "any/where.rs", true),
            ("src/legacy", "src/legacy/a.rs", true),
            ("src/legacy/", "src/legacy/deep/a.rs", true),
            ("src/legacy", "src/legacy2/a.rs", false),
            ("src/legacy", "app/src/legacy/a.rs", false),
            ("src/a.rs", "src/a.rs", true),
            ("src/a.rs/", "src/a.rs", false),
            ("*.ts", "a.ts", true),
            ("*.ts", "src/a.ts", false),
            ("**/*.ts", "a.ts", true),
            ("**/*.ts", "src/deep/a.ts", true),
            ("**/*.ts", "src/deep/a.tsx", false),
            ("tests/**", "tests/a/b.rs", true),
            ("tests/**", "src/tests/b.rs", false),
            ("src/**/test_?.py", "src/test_1.py", true),
            ("src/**/test_?.py", "src/a/b/test_1.py", true),
            ("src/**/test_?.py", "src/a/bxtest_1.py", false),
            ("src/*/x.rs", "src/a/x.rs", true),
            ("src/*/x.rs", "src/a/b/x.rs", false),
            ("a**b", "a/x/b", true),
            ("src/*/", "src/a/deep/x.rs", true),
            ("src/*/", "src/x.rs", false),
            ("**/gen/", "app/gen/x.rs", true),
        ] {
            assert_eq!(in_scope(scope, path), want, "{scope} {path}");
        }
        // Many stars stay quick.
        assert!(!in_scope(&"*a".repeat(90), &"a".repeat(80)));
    }

    #[test]
    fn a_scope_is_checked_before_it_is_kept() {
        assert_eq!(check_scope("  "), Ok(String::new()));
        assert_eq!(check_scope(" ./src/legacy/ "), Ok("src/legacy/".into()));
        for bad in ["/etc", "../x", "a/../b", "a\\b", "a//b", "a\nb", "./"] {
            assert!(check_scope(bad).is_err(), "{bad}");
        }
        assert!(check_scope(&"x".repeat(MAX_SCOPE + 1)).unwrap_err().contains("200"));
    }

    #[test]
    fn the_line_says_what_was_held_back_and_what_failed() {
        let m = |id: &str, held_back| LearningMatch { finding_id: id.into(), learning: "l".into(), chance: Some(0.999), compared: 1, held_back, posted_by_hand: false };
        let mut a = LearningsApplied { known: 2, matches: vec![m("f-1", true), m("f-2", false)], ..Default::default() };
        assert_eq!(a.line().unwrap(), "1 finding was held back: the same kind was dismissed before in this repository. 1 finding is the same kind as one dismissed before and reported all the same: a critical finding is never held back.");
        assert_eq!(a.matches[0].label(), "Dismissed before in this repository (99% the same kind)");
        // Not one percent too few for a chance binary cannot hold.
        a.matches[0].chance = Some(0.57);
        assert!(a.matches[0].label().contains("(57% "));
        a.matches[0].posted_by_hand = true;
        assert_eq!(a.held(), 0);
        assert!(a.line().unwrap().contains("1 finding was the same kind as one dismissed before and posted by hand.") && !a.line().unwrap().contains("held back:"));
        a.matches.clear();
        assert_eq!(a.line(), None);
        a.by = ComparedBy::SameTitle;
        assert!(a.line().unwrap().starts_with("Without a decision model"));
        a = LearningsApplied { error: Some("no connection".into()), failed: 2, ..Default::default() };
        assert_eq!(a.line().unwrap(), "2 findings could not be compared with what was dismissed before (no connection), so nothing was held back for them.");
        a.failed = 0;
        assert!(a.line().unwrap().contains("could not be read (no connection), so nothing was held back."));
    }
}
