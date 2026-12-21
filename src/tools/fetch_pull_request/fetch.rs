use crate::shared::git::check_revision;
use crate::shared::github::GitHost;
use crate::shared::types::PullRequest;
use anyhow::Result;

/// A pull request ready to review.
#[derive(Debug, Clone, PartialEq)]
pub struct FetchedPull {
    pub pull: PullRequest,
    pub diff: String,
    /// The commit the diff is of: the comments are posted against it.
    pub head_sha: String,
    /// What was compared, in words: `pull request #12 of owner/name: Add x`.
    pub scope: String,
    /// The repository's guidelines file at the base branch, when it has one.
    pub guidelines: Option<String>,
    /// The root `package.json` at the base branch, for stack detection.
    pub package_json: Option<String>,
    /// What the diff covers: the whole pull request or the commits since
    /// an earlier head.
    pub covered: Covered,
}

/// What the diff covers.
#[derive(Debug, Clone, PartialEq)]
pub enum Covered {
    /// The whole pull request (its base's merge base against its head).
    Whole,
    /// Only the commits since `since`, an earlier head the head descends
    /// from (an empty diff when they are the same commit).
    Since(String),
    /// The whole pull request, though only the commits since `since` were
    /// asked for: `why` in words (its history was rewritten, or the
    /// comparison failed).
    WholeInstead { since: String, why: String },
}

/// `guidelines_file`: where a repository keeps its own review guidelines
/// (the run says which file; `.reviewer/guidelines.md`). `since`: an
/// earlier head; when given, the diff is from it to the head, if the head
/// descends from it, else the whole pull request with the reason.
pub fn fetch(host: &dyn GitHost, repo: &str, number: u64, guidelines_file: &str, since: Option<&str>) -> Result<FetchedPull> {
    let pull = host.pull(repo, number)?;
    let (diff, covered) = match since {
        None => (host.pull_diff(repo, number)?, Covered::Whole),
        Some(since) => match range(host, repo, since, &pull.head_sha) {
            Ok(diff) => (diff, Covered::Since(since.to_string())),
            Err(why) => (host.pull_diff(repo, number)?, Covered::WholeInstead { since: since.to_string(), why }),
        },
    };
    let guidelines = host.file_at(repo, guidelines_file, &pull.base_ref)?;
    let package_json = host.file_at(repo, "package.json", &pull.base_ref)?.filter(|s| s.len() < 1_000_000);
    let title: String = pull.title.chars().take(200).collect();
    let what = match &covered {
        Covered::Whole => String::new(),
        Covered::Since(s) => format!(" (the commits {}..{})", short(s), short(&pull.head_sha)),
        Covered::WholeInstead { .. } => " (the whole pull request again)".to_string(),
    };
    Ok(FetchedPull { scope: format!("pull request #{number} of {repo}: {title}{what}"), head_sha: pull.head_sha.clone(), pull, diff, guidelines, package_json, covered })
}

fn short(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

/// The diff from `since` to `head`, or why there is none to review.
fn range(host: &dyn GitHost, repo: &str, since: &str, head: &str) -> Result<String, String> {
    if check_revision(since).is_err() || check_revision(head).is_err() {
        return Err("the earlier head is not a commit this tool accepts, so the whole pull request was reviewed".into());
    }
    match host.compare(repo, since, head) {
        Ok(c) if c.status == "ahead" => Ok(c.diff),
        Ok(c) if c.status == "identical" => Ok(String::new()),
        Ok(_) => Err(format!("its history was rewritten (force-pushed): {} is no longer part of it, so the whole pull request was reviewed", short(since))),
        Err(e) => {
            let cause: String = format!("{e:#}").lines().next().unwrap_or("").chars().take(200).collect();
            Err(format!("the new commits could not be compared with {} ({cause}), so the whole pull request was reviewed", short(since)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::types::{Comparison, PostedReview, RepoInfo, ReviewPost};
    use chrono::Utc;
    use std::sync::Mutex;

    /// A host whose base branch holds guidelines and whose head would hold
    /// others; records which refs were read.
    struct Host(Mutex<Vec<String>>);
    impl GitHost for Host {
        fn repository(&self, _: &str) -> Result<RepoInfo> {
            unreachable!()
        }
        fn open_pulls(&self, _: &str) -> Result<Vec<PullRequest>> {
            unreachable!()
        }
        fn pull(&self, _: &str, number: u64) -> Result<PullRequest> {
            Ok(PullRequest {
                number,
                title: "Add search".into(),
                author: "ann".into(),
                draft: false,
                head_sha: "h1".into(),
                base_ref: "main".into(),
                head_ref: "feat".into(),
                html_url: "u".into(),
                created_at: Utc::now(),
                updated_at: Utc::now(),
            })
        }
        fn pull_diff(&self, _: &str, _: u64) -> Result<String> {
            Ok("diff --git a/x b/x\n".into())
        }
        fn file_at(&self, _: &str, path: &str, git_ref: &str) -> Result<Option<String>> {
            self.0.lock().unwrap().push(format!("{path}@{git_ref}"));
            Ok((path == ".reviewer/guidelines.md").then(|| format!("rules at {git_ref}")))
        }
        fn post_review(&self, _: &str, _: u64, _: &ReviewPost) -> Result<PostedReview> {
            unreachable!()
        }
        fn compare(&self, _: &str, base: &str, head: &str) -> Result<Comparison> {
            assert!(!base.starts_with('-'), "an option-like revision was sent");
            match base {
                "aaa1111" => Ok(Comparison { status: "ahead".into(), diff: "diff --git a/range b/range\n".into() }),
                "ddd2222" => Ok(Comparison { status: "diverged".into(), diff: String::new() }),
                b if b == head => Ok(Comparison { status: "identical".into(), diff: String::new() }),
                _ => anyhow::bail!("GitHub has no the comparison (404). No commit found"),
            }
        }
    }

    #[test]
    fn the_repositorys_own_files_are_read_at_the_base_never_the_head() {
        let host = Host(Mutex::new(Vec::new()));
        let f = fetch(&host, "a/b", 12, ".reviewer/guidelines.md", None).unwrap();
        assert_eq!(f.scope, "pull request #12 of a/b: Add search");
        assert_eq!((f.head_sha.as_str(), f.guidelines.as_deref(), f.package_json.as_deref()), ("h1", Some("rules at main"), None));
        assert_eq!(*host.0.lock().unwrap(), [".reviewer/guidelines.md@main", "package.json@main"]);
        assert_eq!(f.covered, Covered::Whole);
    }

    #[test]
    fn the_commits_since_an_earlier_head_are_compared_and_a_rewritten_history_falls_back_to_the_whole() {
        let host = Host(Mutex::new(Vec::new()));
        // The head descends from the earlier one: only the range.
        let f = fetch(&host, "a/b", 12, ".reviewer/guidelines.md", Some("aaa1111")).unwrap();
        assert_eq!((f.diff.as_str(), &f.covered), ("diff --git a/range b/range\n", &Covered::Since("aaa1111".into())));
        assert_eq!(f.scope, "pull request #12 of a/b: Add search (the commits aaa1111..h1)");
        // The same commit: nothing new.
        assert_eq!(fetch(&host, "a/b", 12, ".reviewer/guidelines.md", Some("h1")).unwrap().diff, "");
        // Force-pushed: the whole pull request, saying why.
        let f = fetch(&host, "a/b", 12, ".reviewer/guidelines.md", Some("ddd2222")).unwrap();
        assert_eq!(f.diff, "diff --git a/x b/x\n");
        let Covered::WholeInstead { since, why } = &f.covered else { panic!("{:?}", f.covered) };
        assert_eq!(since, "ddd2222");
        assert!(why.contains("history was rewritten") && why.contains("ddd2222"), "{why}");
        // The comparison failing (an unknown commit): the whole, with the cause.
        let Covered::WholeInstead { why, .. } = fetch(&host, "a/b", 12, ".reviewer/guidelines.md", Some("eee3333")).unwrap().covered else { panic!() };
        assert!(why.contains("could not be compared") && why.contains("No commit found"), "{why}");
        // A revision that could be read as an option is never sent.
        let Covered::WholeInstead { why, .. } = fetch(&host, "a/b", 12, ".reviewer/guidelines.md", Some("--output=x")).unwrap().covered else { panic!() };
        assert!(why.contains("not a commit"), "{why}");
    }
}
