use crate::shared::github::GitHost;
use crate::shared::types::PullRequest;
use anyhow::Result;

/// The pull requests open for review among `pulls`: drafts left out,
/// newest first (the highest number first when two were opened at once).
pub fn open_for_review(mut pulls: Vec<PullRequest>) -> Vec<PullRequest> {
    pulls.retain(|p| !p.draft);
    pulls.sort_by(|a, b| b.created_at.cmp(&a.created_at).then(b.number.cmp(&a.number)));
    pulls
}

/// The repository's open, non-draft pull requests, newest first.
pub fn list(host: &dyn GitHost, repo: &str) -> Result<Vec<PullRequest>> {
    Ok(open_for_review(host.open_pulls(repo)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};

    pub fn pull(number: u64, day: u32, draft: bool) -> PullRequest {
        let at = Utc.with_ymd_and_hms(2026, 12, day, 9, 0, 0).unwrap();
        PullRequest {
            number,
            title: format!("change {number}"),
            author: "ann".into(),
            draft,
            head_sha: format!("sha{number}"),
            base_ref: "main".into(),
            head_ref: format!("feat-{number}"),
            html_url: format!("https://github.com/a/b/pull/{number}"),
            created_at: at,
            updated_at: at,
        }
    }

    #[test]
    fn drafts_are_left_out_and_the_newest_comes_first() {
        let got: Vec<u64> = open_for_review(vec![pull(1, 1, false), pull(2, 5, true), pull(3, 3, false), pull(4, 3, false)]).iter().map(|p| p.number).collect();
        assert_eq!(got, [4, 3, 1]);
    }
}
