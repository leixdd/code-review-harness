//! Running git as a program (never linked): one place for how it is
//! started and how its failure is worded. Arguments are passed as a list,
//! never through a shell, and a revision is checked before use so it can
//! never be read as an option.

use crate::platform::log::{instead, ours, told, Named, Told};
use anyhow::{Context, Result};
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
        return Err(instead("a revision is not a branch, tag or commit this tool accepts", &[], format!("\"{rev}\" is not a branch, tag or commit this tool accepts")));
    }
    Ok(())
}

/// A full commit id: 40 hex characters (SHA-1), or 64 (SHA-256). Never a
/// branch, a tag or a short id, so it names one commit that cannot move.
pub fn is_commit_id(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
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
        .context(Told::ours("starting git (is it installed and on the PATH?)", &[]))?;
    if !out.status.success() {
        return Err(told("git {} failed: ", &[&Named(args.first().copied().unwrap_or(""))], String::from_utf8_lossy(&out.stderr).trim()));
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
        .context(Told::ours("starting git (is it installed and on the PATH?)", &[]))?;
    // Written from its own thread, so a large answer cannot block the write.
    let mut stdin = child.stdin.take().context(Told::ours("git's standard input", &[]))?;
    let input = input.to_vec();
    let writer = std::thread::spawn(move || stdin.write_all(&input));
    let out = child.wait_with_output().context(Told::ours("waiting for git", &[]))?;
    let written = writer.join();
    // git's own failure first: it explains a write it stopped reading.
    if !out.status.success() {
        return Err(told("git {} failed: ", &[&Named(args.first().copied().unwrap_or(""))], String::from_utf8_lossy(&out.stderr).trim()));
    }
    // An answer to part of the input is no answer.
    written.map_err(|_| ours("writing to git's standard input stopped unexpectedly", &[]))?.context(Told::ours("writing to git's standard input", &[]))?;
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
    fn input_reaches_git_and_its_failure_is_reported() {
        let dir = std::env::temp_dir();
        // Outside a repository, hash-object still reads standard input.
        let out = run_with_input(&dir, &["hash-object", "--stdin"], b"x").unwrap();
        let id = String::from_utf8(out).unwrap();
        assert!(id.trim().len() == 40 && id.trim().chars().all(|c| c.is_ascii_hexdigit()), "{id}");
        assert!(run_with_input(&dir, &["no-such-command"], b"").unwrap_err().to_string().starts_with("git no-such-command failed"));
    }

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
