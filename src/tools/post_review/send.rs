use super::draft::{Draft, FOOTER_START};
use super::section::with_section;
use crate::shared::github::{host_status, GitHost};
use crate::shared::types::{InlineComment, ReviewPost};
use anyhow::Result;
use serde::{Deserialize, Serialize};

/// GitHub takes a review body of 65,536 characters.
const MAX_SENT_CHARS: usize = 65_000;

/// A review the host accepted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Posted {
    pub html_url: String,
    /// False when the host refused the line comments and they went into
    /// the summary instead.
    pub inline: bool,
}

fn cut(text: String) -> String {
    if text.chars().count() <= MAX_SENT_CHARS {
        return text;
    }
    text.chars().take(MAX_SENT_CHARS).collect::<String>() + "\n\n(The rest was cut: GitHub takes no longer review.)\n"
}

/// Sends the draft as one review that only comments, against `commit_id`
/// (the head that was reviewed). When the host answers 422 for the line
/// comments (usually a line it does not show), it is sent once more with
/// no line comments and each comment's text in the summary under its
/// `path:line`.
pub fn send(host: &dyn GitHost, repo: &str, number: u64, commit_id: &str, draft: &Draft) -> Result<Posted> {
    let comments: Vec<InlineComment> = draft.comments.iter().map(|c| InlineComment { path: c.path.clone(), line: c.line, body: c.body.clone() }).collect();
    let first = ReviewPost { commit_id: commit_id.to_string(), body: cut(with_section(&draft.body, draft.change_summary.as_ref())), comments };
    match host.post_review(repo, number, &first) {
        Ok(posted) => Ok(Posted { html_url: posted.html_url, inline: true }),
        Err(e) if host_status(&e) == Some(422) && !first.comments.is_empty() => {
            let mut section = String::from("\n### Comments on lines\n\nGitHub would not take these as comments on lines, so they are here.\n");
            for c in &draft.comments {
                section.push_str(&format!("\n#### `{}:{}`\n\n{}\n", c.path.replace(['`', '\n'], "'"), c.line, c.body));
            }
            // Before the drafted footer, when the summary still has it.
            let mut body = draft.body.clone();
            let at = body.rfind(FOOTER_START).unwrap_or(body.len());
            body.insert_str(at, &section);
            let again = ReviewPost { commit_id: commit_id.to_string(), body: cut(with_section(&body, draft.change_summary.as_ref())), comments: Vec::new() };
            let posted = host.post_review(repo, number, &again)?;
            Ok(Posted { html_url: posted.html_url, inline: false })
        }
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::github::HostError;
    use crate::shared::types::{PostedReview, PullRequest, RepoInfo};
    use crate::tools::post_review::draft::DraftComment;
    use std::sync::Mutex;

    /// Records every review posted; refuses line comments when told to.
    struct Host {
        posted: Mutex<Vec<ReviewPost>>,
        refuse_lines: bool,
    }
    impl GitHost for Host {
        fn repository(&self, _: &str) -> Result<RepoInfo> {
            unreachable!()
        }
        fn open_pulls(&self, _: &str) -> Result<Vec<PullRequest>> {
            unreachable!()
        }
        fn pull(&self, _: &str, _: u64) -> Result<PullRequest> {
            unreachable!()
        }
        fn pull_diff(&self, _: &str, _: u64) -> Result<String> {
            unreachable!()
        }
        fn file_at(&self, _: &str, _: &str, _: &str) -> Result<Option<String>> {
            unreachable!()
        }
        fn post_review(&self, _: &str, number: u64, review: &ReviewPost) -> Result<PostedReview> {
            self.posted.lock().unwrap().push(review.clone());
            if self.refuse_lines && !review.comments.is_empty() {
                return Err(HostError { status: 422, message: "Line could not be resolved".into(), rate_limited: false, retry_after: None }.into());
            }
            Ok(PostedReview { html_url: format!("https://github.com/a/b/pull/{number}#pullrequestreview-1") })
        }
    }

    fn draft() -> Draft {
        Draft { body: format!("Summary.\n{FOOTER_START}\n<sub>Posted by the in-house reviewer.</sub>\n"), comments: vec![DraftComment { finding_id: "f-1".into(), path: "a.ts".into(), line: 3, body: "**MAJOR**: x".into() }], listed_in_body: vec![], held_back: Vec::new(), change_summary: None }
    }

    #[test]
    fn one_review_with_line_comments_is_posted_against_the_reviewed_commit() {
        let host = Host { posted: Mutex::new(Vec::new()), refuse_lines: false };
        let p = send(&host, "a/b", 12, "h1", &draft()).unwrap();
        assert_eq!(p, Posted { html_url: "https://github.com/a/b/pull/12#pullrequestreview-1".into(), inline: true });
        let posted = host.posted.lock().unwrap();
        assert_eq!(posted.len(), 1);
        assert_eq!((posted[0].commit_id.as_str(), posted[0].body.as_str()), ("h1", draft().body.as_str()));
        assert_eq!(posted[0].comments, [InlineComment { path: "a.ts".into(), line: 3, body: "**MAJOR**: x".into() }]);
    }

    #[test]
    fn the_summary_of_the_change_is_a_folded_section_of_the_one_review() {
        for refuse_lines in [false, true] {
            let host = Host { posted: Mutex::new(Vec::new()), refuse_lines };
            let section = super::super::Section { title: "Summary of the change".into(), text: "Adds search.".into() };
            // However long the rest is, the fold is closed.
            let d = Draft { body: format!("**One finding.**\n\n{}", "x".repeat(MAX_SENT_CHARS)), change_summary: Some(section), ..draft() };
            send(&host, "a/b", 12, "h1", &d).unwrap();
            let posted = host.posted.lock().unwrap();
            assert_eq!(posted.len(), if refuse_lines { 2 } else { 1 });
            for p in posted.iter() {
                assert!(p.body.starts_with("**One finding.**\n\n<details>\n<summary>Summary of the change</summary>\n\nAdds search.\n\n</details>\n\nxxx"), "{}", &p.body[..200]);
                assert!(p.body.chars().count() < 65_536);
            }
        }
    }

    #[test]
    fn when_the_lines_are_refused_it_is_sent_again_with_the_comments_in_the_summary() {
        let host = Host { posted: Mutex::new(Vec::new()), refuse_lines: true };
        let p = send(&host, "a/b", 12, "h1", &draft()).unwrap();
        assert!(!p.inline);
        let posted = host.posted.lock().unwrap();
        assert_eq!(posted.len(), 2);
        assert!(posted[1].comments.is_empty());
        let body = &posted[1].body;
        assert!(body.starts_with("Summary.") && body.contains("#### `a.ts:3`\n\n**MAJOR**: x"), "{body}");
        assert!(body.find("### Comments on lines").unwrap() < body.find("<sub>Posted by").unwrap(), "{body}");
    }
}
