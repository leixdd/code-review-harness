use crate::shared::github::GitHost;
use crate::shared::types::PullRequest;
use anyhow::Result;

/// Newest first (the highest number first when two were opened at once).
fn newest_first(mut pulls: Vec<PullRequest>) -> Vec<PullRequest> {
    pulls.sort_by(|a, b| b.created_at.cmp(&a.created_at).then(b.number.cmp(&a.number)));
    pulls
}

/// The repository's open pull requests, newest first. Drafts are among
/// them, marked (`draft`): whether one is reviewed is the caller's rule.
pub fn list(host: &dyn GitHost, repo: &str) -> Result<Vec<PullRequest>> {
    Ok(newest_first(host.open_pulls(repo)?))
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
            author_is_bot: false,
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
    fn the_newest_comes_first_and_drafts_stay_marked() {
        let got: Vec<(u64, bool)> = newest_first(vec![pull(1, 1, false), pull(2, 5, true), pull(3, 3, false), pull(4, 3, false)]).iter().map(|p| (p.number, p.draft)).collect();
        assert_eq!(got, [(2, true), (4, false), (3, false), (1, false)]);
    }
}
