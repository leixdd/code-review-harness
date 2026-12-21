//! Running git as a program (never linked): one place for how it is
//! started and how its failure is worded. Arguments are passed as a list,
//! never through a shell, and a revision is checked before use so it can
//! never be read as an option.

use anyhow::{bail, Context, Result};
use std::path::Path;
use std::process::Command;

/// A branch, tag or commit as a user may name it: no leading `-` (it would
/// be read as an option), no whitespace or control characters, no `..`
/// range (the caller builds ranges).
pub fn check_revision(rev: &str) -> Result<()> {
    let ok = !rev.is_empty()
        && rev.len() <= 200
        && !rev.starts_with('-')
        && !rev.contains("..")
        && rev.chars().all(|c| c.is_ascii_alphanumeric() || "._-/@^~{}".contains(c));
    if !ok {
        bail!("\"{rev}\" is not a branch, tag or commit this tool accepts");
    }
    Ok(())
}

/// Runs `git -C <repo> <args>` and returns its standard output. The repo's
/// own configuration cannot start programs through this call: no pager, no
/// external diff, no text conversion filters.
pub fn run(repo: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["-c", "core.pager=cat", "-c", "diff.external=", "-c", "core.fsmonitor=false"])
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .output()
        .context("starting git (is it installed and on the PATH?)")?;
    if !out.status.success() {
        bail!("git {} failed: {}", args.first().copied().unwrap_or(""), String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Runs `git -C <repo> <args>` as `run` does, with `input` on its standard
/// input, and returns its standard output as bytes (for `cat-file --batch`,
/// whose output holds file contents).
pub fn run_with_input(repo: &Path, args: &[&str], input: &[u8]) -> Result<Vec<u8>> {
    use std::io::Write;
    use std::process::Stdio;
    let mut child = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["-c", "core.pager=cat", "-c", "diff.external=", "-c", "core.fsmonitor=false"])
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("starting git (is it installed and on the PATH?)")?;
    // Written from its own thread, so a large answer cannot block the write.
    let mut stdin = child.stdin.take().context("git's standard input")?;
    let input = input.to_vec();
    let writer = std::thread::spawn(move || stdin.write_all(&input));
    let out = child.wait_with_output().context("waiting for git")?;
    let _ = writer.join();
    if !out.status.success() {
        bail!("git {} failed: {}", args.first().copied().unwrap_or(""), String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(out.stdout)
}

/// Whether `dir` is inside a git working tree.
pub fn is_work_tree(dir: &Path) -> bool {
    run(dir, &["rev-parse", "--is-inside-work-tree"]).map(|s| s.trim() == "true").unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_revision_can_never_be_an_option_or_a_range() {
        for good in ["main", "origin/release-1.2", "HEAD~3", "a1b2c3d", "v1.0^{commit}", "feature/x_y"] {
            assert!(check_revision(good).is_ok(), "{good}");
        }
        for bad in ["", "-rf", "--output=/etc/x", "a..b", "a b", "x;rm", "$(id)", "a\nb"] {
            assert!(check_revision(bad).is_err(), "{bad}");
        }
    }
}
