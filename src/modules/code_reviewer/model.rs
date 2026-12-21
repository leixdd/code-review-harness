//! The code reviewer's JSON and pure logic: what a request may hold, what
//! is stored, and how a review is shown. No database, no HTTP.

use super::db::ReviewRow;
use crate::config::guidelines::MAX_CHARS as MAX_GUIDELINES_CHARS;
use crate::platform::prompts::PromptsUsed;
use crate::platform::usage::Usage;
use crate::shared::git::check_revision;
use crate::shared::types::{GuidelinesUsed, Review};
use crate::tools::fetch_diff::MAX_DIFF_BYTES;
use crate::tools::report;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// The largest request body: a pasted diff and some room.
pub const MAX_BODY_BYTES: usize = MAX_DIFF_BYTES + 256 * 1024;

/// What `POST /api/reviews` and `POST /api/estimates` take: either `repo`
/// (a checkout's folder name) with `base` and maybe `head`, or `diff`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct NewReview {
    pub repo: Option<String>,
    pub base: Option<String>,
    pub head: Option<String>,
    pub diff: Option<String>,
    pub guidelines: Option<String>,
    pub checks: Option<bool>,
}

/// A request as checked: what to compare, never a path the caller chose.
#[derive(Debug, Clone, PartialEq)]
pub enum Checked {
    Repo { name: String, base: String, head: Option<String> },
    Diff { text: String },
}

/// What a review's row stores of its request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredRequest {
    pub repo: Option<String>,
    pub base: Option<String>,
    pub head: Option<String>,
    /// The file a pasted diff waits in (its name in the diffs folder),
    /// deleted when the review ends.
    pub diff_file: Option<String>,
    pub guidelines: Option<String>,
    pub checks: bool,
}

/// What a running review has done so far, for display.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    pub batches_done: usize,
    pub batches_total: usize,
    pub checks_done: usize,
    pub checks_total: usize,
    pub guidelines: Option<GuidelinesUsed>,
}

fn given(s: &Option<String>) -> Option<&str> {
    s.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

/// A checkout's name: one plain folder name, so it can only ever be a
/// folder directly inside the repos folder.
pub fn plain_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 100 && !name.starts_with('.') && name.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

/// Checks a request's shape. Each error is a sentence for the user.
pub fn check(new: &NewReview) -> Result<(Checked, Option<String>, bool), String> {
    let guidelines = given(&new.guidelines).map(str::to_owned);
    if guidelines.as_ref().is_some_and(|g| g.chars().count() > MAX_GUIDELINES_CHARS) {
        return Err(format!("The guidelines are longer than {MAX_GUIDELINES_CHARS} characters."));
    }
    let checks = new.checks.unwrap_or(true);
    let rev = |r: &str, what: &str| check_revision(r).map(|()| r.to_string()).map_err(|_| format!("The {what} \"{r}\" is not a branch, tag or commit."));
    let checked = match (given(&new.repo), given(&new.diff)) {
        (Some(_), Some(_)) => return Err("Give a repository or a diff, not both.".into()),
        (None, None) => return Err("Give a repository to review (repo and base) or a diff.".into()),
        (None, Some(_)) => {
            let text = new.diff.clone().unwrap_or_default();
            if text.len() > MAX_DIFF_BYTES {
                return Err(format!("The diff is over {} MB: review a smaller change.", MAX_DIFF_BYTES / 1_048_576));
            }
            if given(&new.base).is_some() || given(&new.head).is_some() {
                return Err("A pasted diff takes no base or head.".into());
            }
            Checked::Diff { text }
        }
        (Some(name), None) => {
            if !plain_name(name) {
                return Err(format!("\"{name}\" is not the name of a checkout."));
            }
            let Some(base) = given(&new.base) else { return Err("Say what to compare against (base).".into()) };
            let head = given(&new.head).map(|h| rev(h, "head")).transpose()?;
            Checked::Repo { name: name.to_string(), base: rev(base, "base")?, head }
        }
    };
    Ok((checked, guidelines, checks))
}

/// The checkout named, when it is a folder directly inside `repos_dir`
/// (links resolved, so a link out of the folder is refused).
pub fn repo_path(repos_dir: &Path, name: &str) -> Option<PathBuf> {
    if !plain_name(name) {
        return None;
    }
    let root = repos_dir.canonicalize().ok()?;
    let path = root.join(name).canonicalize().ok()?;
    (path.parent() == Some(root.as_path()) && path.is_dir()).then_some(path)
}

/// A review as the API shows it.
#[derive(Debug, Serialize)]
pub struct ReviewJson {
    pub id: Uuid,
    /// `queued`, `running`, `done` or `failed`.
    pub status: String,
    pub stage: Option<String>,
    pub progress: Option<Progress>,
    pub request: RequestJson,
    /// The review in one sentence, once done.
    pub headline: Option<String>,
    pub review: Option<Review>,
    pub usage: Option<Usage>,
    pub actual_usd: Option<f64>,
    pub prompts: Option<PromptsUsed>,
    pub error: Option<String>,
    pub created_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
}

/// What was asked, without the diff's text or the guidelines' text.
#[derive(Debug, Serialize)]
pub struct RequestJson {
    pub repo: Option<String>,
    pub base: Option<String>,
    pub head: Option<String>,
    pub pasted_diff: bool,
    pub own_guidelines: bool,
    pub checks: bool,
}

impl ReviewJson {
    /// `full`: with the findings (one review); without, the list's form.
    pub fn from_row(row: ReviewRow, full: bool) -> ReviewJson {
        let r = row.request.0;
        let review = row.result.map(|j| j.0);
        let usage = row.usage.map(|j| j.0);
        ReviewJson {
            id: row.id,
            status: row.status,
            stage: row.stage,
            progress: row.progress.map(|j| j.0),
            request: RequestJson { pasted_diff: r.repo.is_none(), repo: r.repo, base: r.base, head: r.head, own_guidelines: r.guidelines.is_some(), checks: r.checks },
            headline: review.as_ref().map(report::headline),
            actual_usd: usage.as_ref().and_then(|u| u.cost_usd),
            review: if full { review } else { None },
            usage: if full { usage } else { None },
            prompts: if full { row.prompts.map(|j| j.0) } else { None },
            error: row.error,
            created_at: row.created_at,
            started_at: row.started_at,
            finished_at: row.finished_at,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new(repo: Option<&str>, base: Option<&str>, head: Option<&str>, diff: Option<&str>) -> NewReview {
        NewReview { repo: repo.map(Into::into), base: base.map(Into::into), head: head.map(Into::into), diff: diff.map(Into::into), ..NewReview::default() }
    }

    #[test]
    fn a_request_is_a_named_checkout_or_a_diff_and_nothing_else() {
        let (c, g, checks) = check(&new(Some("shop"), Some("main"), Some(" feature/x "), None)).unwrap();
        assert_eq!(c, Checked::Repo { name: "shop".into(), base: "main".into(), head: Some("feature/x".into()) });
        assert_eq!((g, checks), (None, true));
        assert!(matches!(check(&new(None, None, None, Some("diff --git a/x b/x"))).unwrap().0, Checked::Diff { .. }));
        for bad in [
            new(None, None, None, None),
            new(Some("shop"), Some("main"), None, Some("diff")),
            new(Some("shop"), None, None, None),
            new(Some("../etc"), Some("main"), None, None),
            new(Some("/home/user/shop"), Some("main"), None, None),
            new(Some(".git"), Some("main"), None, None),
            new(Some("shop"), Some("--upload-pack=x"), None, None),
            new(Some("shop"), Some("main"), Some("a..b"), None),
            new(None, Some("main"), None, Some("diff")),
        ] {
            assert!(check(&bad).is_err(), "{bad:?}");
        }
        let long = NewReview { guidelines: Some("x".repeat(MAX_GUIDELINES_CHARS + 1)), ..new(None, None, None, Some("d")) };
        assert!(check(&long).unwrap_err().contains("longer than"));
    }

    #[test]
    fn a_checkout_is_only_ever_a_folder_directly_in_the_repos_folder() {
        let root = std::env::temp_dir().join(format!("reviewer-repos-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("repos/shop")).unwrap();
        std::fs::create_dir_all(root.join("outside")).unwrap();
        std::fs::write(root.join("repos/file"), "x").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.join("outside"), root.join("repos/link")).unwrap();
        let repos = root.join("repos");
        assert!(repo_path(&repos, "shop").is_some());
        for bad in ["missing", "file", "link", "..", "shop/..", ""] {
            assert!(repo_path(&repos, bad).is_none(), "{bad}");
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}
