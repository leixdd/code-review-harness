use crate::shared::git::is_commit_id;
use crate::shared::types::short_sha;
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
/// earlier head (a full commit id); when given, the diff is only the
/// commits since it if that is the pull request's own change (`range`),
/// else the whole pull request with the reason.
pub fn fetch(host: &dyn GitHost, repo: &str, number: u64, guidelines_file: &str, since: Option<&str>) -> Result<FetchedPull> {
    let pull = host.pull(repo, number)?;
    let (diff, covered) = match since {
        None => (host.pull_diff(repo, number)?, Covered::Whole),
        Some(since) => match range(host, repo, &pull.base_ref, since, &pull.head_sha) {
            Ok(diff) => (diff, Covered::Since(since.to_string())),
            Err(why) => (host.pull_diff(repo, number)?, Covered::WholeInstead { since: since.to_string(), why }),
        },
    };
    let guidelines = host.file_at(repo, guidelines_file, &pull.base_ref)?;
    let package_json = host.file_at(repo, "package.json", &pull.base_ref)?.filter(|s| s.len() < 1_000_000);
    let title: String = pull.title.chars().take(200).collect();
    let what = match &covered {
        Covered::Whole => String::new(),
        Covered::Since(s) => format!(" (the commits {}..{})", short_sha(s), short_sha(&pull.head_sha)),
        Covered::WholeInstead { .. } => " (the whole pull request again)".to_string(),
    };
    Ok(FetchedPull { scope: format!("pull request #{number} of {repo}: {title}{what}"), head_sha: pull.head_sha.clone(), pull, diff, guidelines, package_json, covered })
}

/// The diff from `since` to `head` when it is only the pull request's own
/// commits, or why it is not (then the whole pull request is reviewed):
/// - both must be full commit ids (never a branch, a tag or a short id);
/// - `head` must descend from `since` (GitHub's `ahead`; `identical` is an
///   empty diff); otherwise the history was rewritten;
/// - the base branch must not have been merged into the pull request
///   since: its merge base with `base_ref` must be the same at `since` and
///   at `head`. A merge from the base moves it, and the range would then
///   hold the base's changes too, which are not the pull request's.
fn range(host: &dyn GitHost, repo: &str, base_ref: &str, since: &str, head: &str) -> Result<String, String> {
    if !is_commit_id(since) || !is_commit_id(head) {
        return Err("the earlier head is not a full commit id, so the whole pull request was reviewed".into());
    }
    let cause = |e: anyhow::Error| format!("{e:#}").lines().next().unwrap_or("").chars().take(200).collect::<String>();
    let diff = match host.compare(repo, since, head) {
        Ok(c) if c.status == "identical" => return Ok(String::new()),
        Ok(c) if c.status == "ahead" => c.diff,
        Ok(_) => return Err(format!("its history was rewritten (force-pushed): {} is no longer part of it, so the whole pull request was reviewed", short_sha(since))),
        Err(e) => return Err(format!("the new commits could not be compared with {} ({}), so the whole pull request was reviewed", short_sha(since), cause(e))),
    };
    match (host.merge_base(repo, base_ref, since), host.merge_base(repo, base_ref, head)) {
        (Ok(before), Ok(now)) if before == now => Ok(diff),
        (Ok(_), Ok(_)) => Err(format!(
            "the base branch ({}) was merged into it since {}, so the whole pull request (its own changes only) was reviewed",
            base_ref.chars().take(100).collect::<String>(),
            short_sha(since)
        )),
        (Err(e), _) | (_, Err(e)) => Err(format!("whether the base branch was merged into it since {} could not be told ({}), so the whole pull request was reviewed", short_sha(since), cause(e))),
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
                author_is_bot: false,
                draft: false,
                head_sha: H1.into(),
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
            assert!(is_commit_id(base) && is_commit_id(head), "only full commit ids are compared");
            match base {
                AHEAD | MERGED => Ok(Comparison { status: "ahead".into(), diff: "diff --git a/range b/range\n".into() }),
                REWRITTEN => Ok(Comparison { status: "diverged".into(), diff: String::new() }),
                b if b == head => Ok(Comparison { status: "identical".into(), diff: String::new() }),
                _ => anyhow::bail!("GitHub has no the comparison (404). No commit found"),
            }
        }
        fn merge_base(&self, _: &str, base: &str, head: &str) -> Result<String> {
            assert_eq!(base, "main", "the merge base is with the pull request's base branch");
            // The base was merged into the head after MERGED: the head's merge base moved.
            Ok(if head == H1 && self.0.lock().unwrap().iter().any(|r| r == "merged") { "base2".into() } else { "base1".into() })
        }
    }

    const H1: &str = "1111111111111111111111111111111111111111";
    const AHEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const MERGED: &str = "cccccccccccccccccccccccccccccccccccccccc";
    const REWRITTEN: &str = "dddddddddddddddddddddddddddddddddddddddd";
    const GONE: &str = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";

    #[test]
    fn the_repositorys_own_files_are_read_at_the_base_never_the_head() {
        let host = Host(Mutex::new(Vec::new()));
        let f = fetch(&host, "a/b", 12, ".reviewer/guidelines.md", None).unwrap();
        assert_eq!(f.scope, "pull request #12 of a/b: Add search");
        assert_eq!((f.head_sha.as_str(), f.guidelines.as_deref(), f.package_json.as_deref()), (H1, Some("rules at main"), None));
        assert_eq!(*host.0.lock().unwrap(), [".reviewer/guidelines.md@main", "package.json@main"]);
        assert_eq!(f.covered, Covered::Whole);
    }

    #[test]
    fn the_commits_since_an_earlier_head_are_compared_and_a_rewritten_history_falls_back_to_the_whole() {
        let fetch_since = |host: &Host, since: &str| fetch(host, "a/b", 12, ".reviewer/guidelines.md", Some(since)).unwrap();
        let host = Host(Mutex::new(Vec::new()));
        // The head descends from the earlier one and the base was not merged in: only the range.
        let f = fetch_since(&host, AHEAD);
        assert_eq!((f.diff.as_str(), &f.covered), ("diff --git a/range b/range\n", &Covered::Since(AHEAD.into())));
        assert_eq!(f.scope, "pull request #12 of a/b: Add search (the commits aaaaaaa..1111111)");
        // The same commit: nothing new.
        assert_eq!(fetch_since(&host, H1).diff, "");
        // Force-pushed: the whole pull request, saying why.
        let f = fetch_since(&host, REWRITTEN);
        assert_eq!(f.diff, "diff --git a/x b/x\n");
        let Covered::WholeInstead { since, why } = &f.covered else { panic!("{:?}", f.covered) };
        assert_eq!(since, REWRITTEN);
        assert!(why.contains("history was rewritten") && why.contains("ddddddd"), "{why}");
        assert_eq!(f.scope, "pull request #12 of a/b: Add search (the whole pull request again)");
        // The comparison failing (an unknown commit): the whole, with the cause.
        let Covered::WholeInstead { why, .. } = fetch_since(&host, GONE).covered else { panic!() };
        assert!(why.contains("could not be compared") && why.contains("No commit found"), "{why}");
        // A branch, a tag, a short id or an option-like value is never compared.
        for not_an_id in ["main", "v1.0", "aaaaaaa", "--output=x", &"g".repeat(40)] {
            let Covered::WholeInstead { why, .. } = fetch_since(&host, not_an_id).covered else { panic!("{not_an_id}") };
            assert!(why.contains("not a full commit id"), "{why}");
        }
    }

    #[test]
    fn a_merge_of_the_base_branch_since_the_earlier_head_falls_back_to_the_pull_requests_own_diff() {
        let host = Host(Mutex::new(vec!["merged".into()]));
        let f = fetch(&host, "a/b", 12, ".reviewer/guidelines.md", Some(MERGED)).unwrap();
        // The range would hold the base's changes: the pull request's own diff instead.
        assert_eq!(f.diff, "diff --git a/x b/x\n");
        let Covered::WholeInstead { why, .. } = &f.covered else { panic!("{:?}", f.covered) };
        assert!(why.contains("base branch (main) was merged into it since ccccccc") && why.contains("its own changes only"), "{why}");
    }
}
