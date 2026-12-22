use super::draft::{Draft, DraftComment, FOOTER_START};
use super::section::with_section;
use crate::platform::log::{instead, Reason};
use crate::shared::github::{host_status, may_be_done, GitHost};
use crate::shared::types::{InlineComment, PostedReview, ReviewPost};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// GitHub takes a review body of 65,536 characters.
const MAX_SENT_CHARS: usize = 65_000;

/// After an answer that says nothing sure, the waits before each look for
/// the review: GitHub may list it a moment later, or still be at it.
const LOOK_AFTER: [Duration; 2] = if cfg!(test) { [Duration::ZERO; 2] } else { [Duration::from_secs(2), Duration::from_secs(6)] };
/// A review looked for may be this much older than our clock says: the
/// host's may be behind. An older one with the same words is not this one.
const CLOCKS_APART: chrono::Duration = chrono::Duration::minutes(2);

/// A review the host accepted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Posted {
    pub html_url: String,
    /// False when the host refused the line comments and they went into
    /// the summary instead.
    pub inline: bool,
    /// Fixes the host took as blocks the author applies with one click: 0
    /// when it refused them. (Absent in a record written before there were
    /// any.)
    #[serde(default)]
    pub one_click: u32,
    /// The host refused the review with them, so each fix is in words only.
    #[serde(default)]
    pub one_click_refused: bool,
}

impl Posted {
    /// What the host would not take and how it was posted instead, in a
    /// sentence; `None` when it took the review as drafted. It names GitHub,
    /// the only host there is.
    pub fn note(&self) -> Option<&'static str> {
        match (self.inline, self.one_click_refused) {
            (true, false) => None,
            (true, true) => Some("GitHub would not take the one-click fixes, so every fix was posted in words."),
            (false, false) => Some("GitHub would not take the comments on their lines, so they were posted in the summary."),
            (false, true) => Some("GitHub would not take the one-click fixes or the comments on their lines, so everything was posted in the summary, the fixes in words."),
        }
    }
}

fn cut(text: String) -> String {
    if text.chars().count() <= MAX_SENT_CHARS {
        return text;
    }
    text.chars().take(MAX_SENT_CHARS).collect::<String>() + "\n\n(The rest was cut: GitHub takes no longer review.)\n"
}

/// A comment as the host takes it: with its one-click block on exactly the
/// lines the block replaces, without one on the finding's line.
fn on_lines(c: &DraftComment) -> InlineComment {
    match &c.fix {
        Some(f) => InlineComment { path: c.path.clone(), start_line: (f.first < f.last).then_some(f.first), line: f.last, body: c.with_block(f) },
        None => InlineComment { path: c.path.clone(), start_line: None, line: c.line, body: c.body.clone() },
    }
}

/// Posts one review. A 5xx, a timeout or a lost connection does not say
/// that it was not stored (GitHub answered 502 for a review it had, with
/// its 29 comments): it is looked for then, read only, and never posted a
/// second time from here.
fn post(host: &dyn GitHost, repo: &str, number: u64, review: &ReviewPost) -> Result<PostedReview> {
    let since = chrono::Utc::now() - CLOCKS_APART;
    let e = match host.post_review(repo, number, review) {
        Err(e) if may_be_done(&e) => e,
        other => return other,
    };
    let mut unread = None;
    for wait in LOOK_AFTER {
        std::thread::sleep(wait);
        match host.find_review(repo, number, review, since) {
            Ok(Some(found)) => return Ok(found),
            Ok(None) => unread = None,
            Err(why) => unread = Some(why),
        }
    }
    Err(match unread {
        None => instead("{} The review was looked for and not found.", &[&e.why()], format!("{e} The review was looked for on the pull request and not found; GitHub can take longer to show it, so look there before posting it again.")),
        Some(why) => instead("{} Looking for the review failed: {}", &[&e.why(), &why.why()], format!("{e} The review may be on the pull request all the same, and looking for it failed ({why}): look there before posting it again.")),
    })
}

/// Sends the draft as one review that only comments, against `commit_id`
/// (the head that was reviewed). When the host answers 422 for the line
/// comments (usually a line it does not show), it is sent once more with
/// every fix in words, each comment on its finding's one line, when it had
/// one-click blocks; and when that too is refused, or there were none, with
/// no line comments and each comment's text in the summary under its
/// `path:line`.
pub fn send(host: &dyn GitHost, repo: &str, number: u64, commit_id: &str, draft: &Draft) -> Result<Posted> {
    let one_click = draft.comments.iter().filter(|c| c.fix.is_some()).count() as u32;
    let first = ReviewPost { commit_id: commit_id.to_string(), body: cut(with_section(&draft.body, draft.change_summary.as_ref())), comments: draft.comments.iter().map(on_lines).collect() };
    match post(host, repo, number, &first) {
        Ok(posted) => Ok(Posted { html_url: posted.html_url, inline: true, one_click, one_click_refused: false }),
        Err(e) if host_status(&e) == Some(422) && one_click > 0 => {
            let in_words = Draft { comments: draft.comments.iter().map(DraftComment::in_prose).collect(), ..draft.clone() };
            Ok(Posted { one_click_refused: true, ..send(host, repo, number, commit_id, &in_words)? })
        }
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
            let posted = post(host, repo, number, &again)?;
            Ok(Posted { html_url: posted.html_url, inline: false, one_click: 0, one_click_refused: false })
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

    /// GitHub over HTTP: how each creation is answered (`ok`, `stored 502`,
    /// `502`, `stored lost`, `lost`, `422`; when all are taken, `ok`), what
    /// it stored, and how many creations were asked for.
    #[derive(Default)]
    struct Hub {
        answers: Mutex<Vec<&'static str>>,
        stored: Mutex<Vec<serde_json::Value>>,
        created: Mutex<usize>,
        listed: Mutex<usize>,
        /// The list of reviews answers 500.
        blind: bool,
        /// Stored reviews are listed from this look on.
        late: usize,
    }

    fn serve(hub: Hub) -> (crate::shared::github::GitHubApi, std::sync::Arc<Hub>) {
        use std::io::{BufRead, BufReader, Read, Write};
        let hub = std::sync::Arc::new(hub);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let api_url = format!("http://{}", listener.local_addr().unwrap());
        let h = hub.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut read = BufReader::new(stream.try_clone().unwrap());
                let (mut first, mut line, mut length) = (String::new(), String::new(), 0);
                read.read_line(&mut first).unwrap();
                while read.read_line(&mut line).unwrap() > 2 {
                    if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = n.trim().parse().unwrap();
                    }
                    line.clear();
                }
                let mut body = vec![0; length];
                read.read_exact(&mut body).unwrap();
                let mut answer = |status: u16, v: serde_json::Value| {
                    let v = v.to_string();
                    write!(stream, "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{v}", v.len()).unwrap();
                };
                if first.starts_with("POST /graphql") {
                    answer(200, serde_json::json!({"data": {"viewer": {"login": "reviewer"}}}));
                } else if first.starts_with("GET /repos/a/b/pulls/12/reviews?") {
                    let mut looked = h.listed.lock().unwrap();
                    *looked += 1;
                    match h.blind {
                        true => answer(500, serde_json::json!({"message": "down"})),
                        false if *looked < h.late => answer(200, serde_json::json!([])),
                        false => answer(200, serde_json::json!(*h.stored.lock().unwrap())),
                    }
                } else if first.starts_with("POST /repos/a/b/pulls/12/reviews ") {
                    *h.created.lock().unwrap() += 1;
                    let how = { let mut a = h.answers.lock().unwrap(); if a.is_empty() { "ok" } else { a.remove(0) } };
                    let sent: serde_json::Value = serde_json::from_slice(&body).unwrap();
                    let mut stored = h.stored.lock().unwrap();
                    if how == "ok" || how.starts_with("stored") {
                        let id = stored.len() + 1;
                        // As GitHub gives it back: other line ends, an app's login.
                        stored.push(serde_json::json!({"user": {"login": "reviewer[bot]"}, "commit_id": sent["commit_id"], "body": sent["body"].as_str().unwrap().trim_end().replace('\n', "\r\n"), "submitted_at": chrono::Utc::now(), "html_url": format!("https://github.com/a/b/pull/12#pullrequestreview-{id}")}));
                    }
                    match how {
                        "ok" => answer(200, stored.last().unwrap().clone()),
                        "422" => answer(422, serde_json::json!({"message": "Line could not be resolved"})),
                        h if h.ends_with("502") => answer(502, serde_json::json!({"message": "Server Error"})),
                        // Lost: closed without an answer.
                        _ => {}
                    }
                } else {
                    panic!("{first}");
                }
            }
        });
        (crate::shared::github::GitHubApi { api_url, token: Some("t".into()) }, hub)
    }

    #[test]
    fn a_review_github_stored_and_did_not_confirm_is_found_and_never_posted_twice() {
        let older = |more: serde_json::Value| {
            let mut v = serde_json::json!({"user": {"login": "reviewer"}, "commit_id": "h1", "body": draft().body, "submitted_at": chrono::Utc::now(), "html_url": "https://github.com/a/b/pull/12#pullrequestreview-other"});
            v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            v
        };
        // Somebody else's, of another commit, with other words, from before: not this one.
        let others = vec![older(serde_json::json!({"user": {"login": "ann"}})), older(serde_json::json!({"user": null})), older(serde_json::json!({"commit_id": "h0"})), older(serde_json::json!({"body": "Summary."})), older(serde_json::json!({"submitted_at": "2026-01-01T00:00:00Z"}))];
        for how in ["502", "lost"] {
            let stored = if how == "502" { "stored 502" } else { "stored lost" };
            for late in [0, 2] {
                let (host, hub) = serve(Hub { answers: Mutex::new(vec![stored]), stored: Mutex::new(others.clone()), late, ..Hub::default() });
                let p = send(&host, "a/b", 12, "h1", &draft()).unwrap();
                assert_eq!((p.html_url.as_str(), p.inline), ("https://github.com/a/b/pull/12#pullrequestreview-6", true), "{how}");
                assert_eq!(*hub.created.lock().unwrap(), 1);
            }
            // Not stored: failed as before, and said to be looked for.
            let (host, hub) = serve(Hub { answers: Mutex::new(vec![how]), stored: Mutex::new(others.clone()), ..Hub::default() });
            let e = send(&host, "a/b", 12, "h1", &draft()).unwrap_err().to_string();
            assert!(e.contains(if how == "502" { "502" } else { "could not be reached" }) && e.contains("was looked for on the pull request and not found"), "{e}");
            assert_eq!((*hub.created.lock().unwrap(), *hub.listed.lock().unwrap()), (1, 2));
            // It could not be looked for: said, and not posted again.
            let (host, hub) = hub_blind(how);
            let e = send(&host, "a/b", 12, "h1", &draft()).unwrap_err().to_string();
            assert!(e.contains("look there before posting it again") && e.contains("500"), "{e}");
            assert_eq!(*hub.created.lock().unwrap(), 1);
        }
        // Refused for its lines, then lost: the second one is looked for.
        let (host, hub) = serve(Hub { answers: Mutex::new(vec!["422", "stored 502"]), ..Hub::default() });
        let p = send(&host, "a/b", 12, "h1", &draft()).unwrap();
        assert_eq!((p.inline, *hub.created.lock().unwrap(), hub.stored.lock().unwrap().len()), (false, 2, 1));
        // Sure answers, and a request that was never sent, are not looked for.
        let (host, hub) = serve(Hub { answers: Mutex::new(vec!["422", "422"]), ..Hub::default() });
        assert_eq!(host_status(&send(&host, "a/b", 12, "h1", &draft()).unwrap_err()), Some(422));
        assert_eq!(*hub.listed.lock().unwrap(), 0);
        let nobody = crate::shared::github::GitHubApi { api_url: "http://127.0.0.1:9".into(), token: Some("t".into()) };
        let e = send(&nobody, "a/b", 12, "h1", &draft()).unwrap_err().to_string();
        assert!(e.contains("could not be reached") && !e.contains("looked for"), "{e}");
    }

    fn hub_blind(how: &'static str) -> (crate::shared::github::GitHubApi, std::sync::Arc<Hub>) {
        serve(Hub { answers: Mutex::new(vec![how]), blind: true, ..Hub::default() })
    }

    /// Records every review posted; refuses line comments, or only blocks, when told to.
    #[derive(Default)]
    struct Host {
        posted: Mutex<Vec<ReviewPost>>,
        refuse_blocks: bool,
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
            if (self.refuse_lines && !review.comments.is_empty()) || (self.refuse_blocks && review.comments.iter().any(|c| c.body.contains("suggestion\n"))) {
                return Err(HostError { status: 422, message: "Line could not be resolved".into(), rate_limited: false, retry_after: None }.into());
            }
            Ok(PostedReview { html_url: format!("https://github.com/a/b/pull/{number}#pullrequestreview-1") })
        }
    }

    fn draft() -> Draft {
        Draft { body: format!("Summary.\n{FOOTER_START}\n<sub>Posted by the in-house reviewer.</sub>\n"), comments: vec![DraftComment { finding_id: "f-1".into(), path: "a.ts".into(), line: 3, body: "**MAJOR**: x".into(), fix: None }], listed_in_body: vec![], held_back: Vec::new(), change_summary: None }
    }

    #[test]
    fn one_review_with_line_comments_is_posted_against_the_reviewed_commit() {
        let host = Host::default();
        let p = send(&host, "a/b", 12, "h1", &draft()).unwrap();
        assert_eq!(p, Posted { html_url: "https://github.com/a/b/pull/12#pullrequestreview-1".into(), inline: true, one_click: 0, one_click_refused: false });
        let posted = host.posted.lock().unwrap();
        assert_eq!(posted.len(), 1);
        assert_eq!((posted[0].commit_id.as_str(), posted[0].body.as_str()), ("h1", draft().body.as_str()));
        assert_eq!(posted[0].comments, [InlineComment { path: "a.ts".into(), start_line: None, line: 3, body: "**MAJOR**: x".into() }]);
    }

    #[test]
    fn a_record_from_before_one_click_fixes_loads_and_what_was_refused_is_said() {
        let old: Posted = serde_json::from_str(r#"{"html_url": "u", "inline": true}"#).unwrap();
        assert_eq!(old, Posted { html_url: "u".into(), inline: true, one_click: 0, one_click_refused: false });
        assert_eq!(old.note(), None);
        let note = |inline, one_click_refused| Posted { inline, one_click_refused, ..old.clone() }.note().unwrap();
        assert!(note(true, true).contains("every fix was posted in words") && note(false, false).contains("in the summary") && note(false, true).contains("the fixes in words"));
    }

    #[test]
    fn the_summary_of_the_change_is_a_folded_section_of_the_one_review() {
        for refuse_lines in [false, true] {
            let host = Host { refuse_lines, ..Host::default() };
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
        let host = Host { refuse_lines: true, ..Host::default() };
        let p = send(&host, "a/b", 12, "h1", &draft()).unwrap();
        assert!(!p.inline);
        let posted = host.posted.lock().unwrap();
        assert_eq!(posted.len(), 2);
        assert!(posted[1].comments.is_empty());
        let body = &posted[1].body;
        assert!(body.starts_with("Summary.") && body.contains("#### `a.ts:3`\n\n**MAJOR**: x"), "{body}");
        assert!(body.find("### Comments on lines").unwrap() < body.find("<sub>Posted by").unwrap(), "{body}");
    }

    #[test]
    fn a_block_is_on_the_lines_it_replaces_and_a_refused_one_costs_only_the_block() {
        use crate::tools::post_review::draft::DraftFix;
        let with = |first, last| {
            let mut d = draft();
            d.comments[0].fix = Some(DraftFix { first, last, before: vec!["a".into(); (last - first + 1) as usize], text: "b".into(), prose: "Suggested fix:\n\n```\nb\n```".into() });
            d.comments.push(DraftComment { finding_id: "f-2".into(), path: "b.ts".into(), line: 9, body: "plain".into(), fix: None });
            d
        };
        let host = Host::default();
        let p = send(&host, "a/b", 12, "h1", &with(3, 3)).unwrap();
        assert_eq!((p.inline, p.one_click, p.one_click_refused), (true, 1, false));
        send(&host, "a/b", 12, "h1", &with(2, 4)).unwrap();
        let posted = host.posted.lock().unwrap();
        let at = |n: usize| (posted[n].comments[0].start_line, posted[n].comments[0].line);
        assert_eq!((posted.len(), at(0), at(1)), (2, (None, 3), (Some(2), 4)));
        assert!(posted[1].comments[0].body.ends_with("```suggestion\nb\n```") && !posted[1].comments[0].body.contains("Suggested fix"));
        // Refused for the block: every comment stays on its line, in words.
        let host = Host { refuse_blocks: true, ..Host::default() };
        let p = send(&host, "a/b", 12, "h1", &with(2, 4)).unwrap();
        assert_eq!((p.inline, p.one_click, p.one_click_refused), (true, 0, true));
        let posted = host.posted.lock().unwrap();
        assert_eq!((posted.len(), posted[1].comments.len(), posted[1].comments[0].start_line, posted[1].comments[0].line), (2, 2, None, 3));
        assert_eq!(posted[1].comments[0].body, "**MAJOR**: x\n\nSuggested fix:\n\n```\nb\n```");
        // Refused for a line too: in the summary, as before.
        let host = Host { refuse_lines: true, ..Host::default() };
        let p = send(&host, "a/b", 12, "h1", &with(2, 4)).unwrap();
        assert_eq!((p.inline, p.one_click, p.one_click_refused), (false, 0, true));
        let posted = host.posted.lock().unwrap();
        assert!(posted.len() == 3 && posted[2].comments.is_empty() && posted[2].body.contains("Suggested fix:") && !posted[2].body.contains("```suggestion"), "{}", posted[2].body);
    }
}
