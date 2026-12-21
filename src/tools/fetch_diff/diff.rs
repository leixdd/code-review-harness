use crate::shared::git;
use anyhow::{bail, Result};
use std::path::Path;

/// A diff larger than this is refused: review a smaller range.
pub const MAX_DIFF_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct Fetched {
    pub diff: String,
    /// What was compared, in words.
    pub scope: String,
}

pub fn fetch(repo: &Path, base: &str, head: Option<&str>) -> Result<Fetched> {
    if !repo.is_dir() || !git::is_work_tree(repo) {
        bail!("{} is not inside a git working tree", repo.display());
    }
    git::check_revision(base)?;
    let name = repo.canonicalize().ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())).unwrap_or_default();
    const FLAGS: [&str; 6] = ["diff", "--no-color", "--no-ext-diff", "--no-textconv", "-M", "--unified=3"];
    let (range, scope) = match head {
        Some(head) => {
            git::check_revision(head)?;
            (format!("{base}...{head}"), format!("{base}...{head} in {name}"))
        }
        None => {
            let fork = git::run(repo, &["merge-base", base, "HEAD"])?.trim().to_string();
            if fork.is_empty() {
                bail!("{base} and HEAD share no history");
            }
            (fork, format!("the working tree against {base} in {name}"))
        }
    };
    let mut args: Vec<&str> = FLAGS.to_vec();
    args.push(&range);
    args.push("--");
    let diff = git::run(repo, &args)?;
    if diff.len() > MAX_DIFF_BYTES {
        bail!("the diff is {} MB, over the {} MB this tool takes: review a smaller range", diff.len() / 1_048_576, MAX_DIFF_BYTES / 1_048_576);
    }
    Ok(Fetched { diff, scope })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command;

    pub fn repo(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("reviewer-fetch-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| {
            let ok = Command::new("git").arg("-C").arg(&dir).args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"]).args(args).output().unwrap();
            assert!(ok.status.success(), "{args:?}: {}", String::from_utf8_lossy(&ok.stderr));
        };
        git(&["init", "-q", "-b", "main"]);
        fs::write(dir.join("a.txt"), "one\ntwo\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "first"]);
        git(&["checkout", "-q", "-b", "feature"]);
        fs::write(dir.join("a.txt"), "one\ntwo\nthree\n").unwrap();
        git(&["commit", "-q", "-am", "second"]);
        dir
    }

    #[test]
    fn a_branch_and_the_working_tree_are_both_compared_with_the_base() {
        let dir = repo("both");
        let committed = fetch(&dir, "main", Some("feature")).unwrap();
        assert!(committed.diff.contains("+three"));
        assert!(committed.scope.starts_with("main...feature in "));
        fs::write(dir.join("a.txt"), "one\ntwo\nthree\nfour\n").unwrap();
        fs::write(dir.join("untracked.txt"), "x\n").unwrap();
        let tree = fetch(&dir, "main", None).unwrap();
        assert!(tree.diff.contains("+three") && tree.diff.contains("+four"));
        assert!(!tree.diff.contains("untracked"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_bad_base_or_a_folder_that_is_no_checkout_is_refused() {
        let dir = repo("bad");
        assert!(fetch(&dir, "--output=/tmp/x", None).is_err());
        assert!(fetch(&dir, "no-such-branch", None).is_err());
        assert!(fetch(&std::env::temp_dir().join("reviewer-no-such-dir"), "main", None).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
