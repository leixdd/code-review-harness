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
}

/// `guidelines_file`: where a repository keeps its own review guidelines
/// (the run says which file; `.reviewer/guidelines.md`).
pub fn fetch(host: &dyn GitHost, repo: &str, number: u64, guidelines_file: &str) -> Result<FetchedPull> {
    let pull = host.pull(repo, number)?;
    let diff = host.pull_diff(repo, number)?;
    let guidelines = host.file_at(repo, guidelines_file, &pull.base_ref)?;
    let package_json = host.file_at(repo, "package.json", &pull.base_ref)?.filter(|s| s.len() < 1_000_000);
    let title: String = pull.title.chars().take(200).collect();
    Ok(FetchedPull { scope: format!("pull request #{number} of {repo}: {title}"), head_sha: pull.head_sha.clone(), pull, diff, guidelines, package_json })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::types::{PostedReview, RepoInfo, ReviewPost};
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
    }

    #[test]
    fn the_repositorys_own_files_are_read_at_the_base_never_the_head() {
        let host = Host(Mutex::new(Vec::new()));
        let f = fetch(&host, "a/b", 12, ".reviewer/guidelines.md").unwrap();
        assert_eq!(f.scope, "pull request #12 of a/b: Add search");
        assert_eq!((f.head_sha.as_str(), f.guidelines.as_deref(), f.package_json.as_deref()), ("h1", Some("rules at main"), None));
        assert_eq!(*host.0.lock().unwrap(), [".reviewer/guidelines.md@main", "package.json@main"]);
    }
}
