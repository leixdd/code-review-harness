//! The exact fixes' own small set, `devtools/eval/fixes` (its README says
//! what is in it): each given reply through the real run and the real post,
//! with stand-ins for the models and the host, and what comes out judged by
//! applying the posted block to the file as GitHub would.

use super::tests::config;
use super::{draft, post_with, run_with_models, Config, Models, PullInfo, Request, Source};
use crate::platform::provider::{ChatModel, ChatReply};
use crate::shared::exact_fix::FixDropped;
use crate::shared::github::GitHost;
use crate::shared::types::{InlineComment, PostedReview, PullRequest, RepoInfo, Review, ReviewPost, ReviewRules};
use anyhow::{bail, Result};
use serde::Deserialize;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Mutex;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    name: String,
    #[allow(dead_code)]
    about: String,
    file: String,
    line: u32,
    exact_fix: serde_json::Value,
    /// The second look's verdict on the finding.
    check: String,
    /// `offered`, or the reason it is dropped.
    outcome: String,
}

fn folder() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("devtools/eval/fixes")
}

fn read(file: &str) -> String {
    std::fs::read_to_string(folder().join(file)).unwrap_or_else(|e| panic!("{file}: {e}"))
}

/// Answers the review with the case's finding and the check with its verdict.
struct Says<'a>(&'a Case, Mutex<Vec<String>>);
impl ChatModel for Says<'_> {
    fn complete_json(&self, _: &str, user: &str) -> Result<ChatReply> {
        self.1.lock().unwrap().push(user.to_string());
        let c = self.0;
        let reply = if user.contains("<finding>") {
            serde_json::json!({"verdict": c.check, "confidence": 0.9, "reason": "r"})
        } else {
            serde_json::json!({"findings": [{"file": c.file, "line": c.line, "severity": "major", "title": "T", "comment": "C.", "suggestion": "In words.", "exact_fix": c.exact_fix}]})
        };
        Ok(ChatReply { content: Some(reply.to_string()), usage: None, cost_usd: None })
    }
}

struct Host(Mutex<Vec<ReviewPost>>);
impl GitHost for Host {
    fn repository(&self, _: &str) -> Result<RepoInfo> {
        bail!("not asked")
    }
    fn open_pulls(&self, _: &str) -> Result<Vec<PullRequest>> {
        bail!("not asked")
    }
    fn pull(&self, _: &str, _: u64) -> Result<PullRequest> {
        bail!("not asked")
    }
    fn pull_diff(&self, _: &str, _: u64) -> Result<String> {
        bail!("not asked")
    }
    fn file_at(&self, _: &str, _: &str, _: &str) -> Result<Option<String>> {
        bail!("not asked")
    }
    fn post_review(&self, _: &str, _: u64, review: &ReviewPost) -> Result<PostedReview> {
        self.0.lock().unwrap().push(review.clone());
        Ok(PostedReview { html_url: "https://host.test/r".into() })
    }
}

/// The case's review and what the model was asked.
fn reviewed(case: &Case, config: &Config) -> (Review, Vec<String>) {
    let model = Says(case, Mutex::new(Vec::new()));
    let req = Request { source: Source::Diff { text: read("change.diff"), folder: None }, guidelines: None, checks: true };
    let done = run_with_models(&req, config, Models::new(&model, None), &config.github(), &mut |_| {}, &|_| {}).unwrap();
    (done.review, model.1.into_inner().unwrap())
}

/// The one line comment on the case's finding, as posted.
fn posted(review: &Review, case: &Case) -> InlineComment {
    let host = Host(Mutex::new(Vec::new()));
    let pull = PullInfo { repo: "a/b".into(), number: 1, head_sha: "h".into(), html_url: String::new() };
    post_with(&draft(review), &pull, &host).unwrap();
    let mut posts = host.0.into_inner().unwrap();
    assert_eq!(posts.len(), 1, "one review: {}", case.name);
    posts.remove(0).comments.into_iter().find(|c| c.path == case.file && c.body.contains("C.")).unwrap_or_else(|| panic!("{}: no comment", case.name))
}

/// The lines of the first suggestion block in a comment, by CommonMark's
/// rule: it ends at the first line that is only a fence at least as long.
fn block(body: &str) -> Option<Vec<&str>> {
    let mut lines = body.lines();
    let fence = lines.find_map(|l| l.strip_suffix("suggestion").filter(|f| f.len() >= 3 && f.bytes().all(|b| b == b'`')))?;
    let mut inside = Vec::new();
    for l in lines {
        if l.len() >= fence.len() && l.bytes().all(|b| b == b'`') {
            return Some(inside);
        }
        inside.push(l);
    }
    None
}

/// The file after the author presses the button.
fn applied(file: &str, c: &InlineComment) -> Option<String> {
    let mut lines: Vec<&str> = file.split('\n').collect();
    let first = c.start_line.unwrap_or(c.line) as usize;
    lines.splice(first - 1..c.line as usize, block(&c.body)?);
    Some(lines.join("\n"))
}

#[test]
fn applying_each_posted_block_gives_the_expected_file_and_the_others_are_dropped_for_their_reason() {
    let cases: Vec<Case> = serde_json::from_str(&read("cases.json")).unwrap();
    let mut seen = BTreeSet::new();
    for case in &cases {
        let (review, asked) = reviewed(case, &config());
        // A rejected finding gets no line comment, so it has no block either.
        let comment = if case.check == "rejected" { InlineComment { path: case.file.clone(), start_line: None, line: case.line, body: "In words.".into() } } else { posted(&review, case) };
        let finding = review.findings.iter().find(|f| f.source == "review-changes").unwrap();
        let fix = review.exact_fix(&finding.id).unwrap_or_else(|| panic!("{}: not recorded", case.name));
        seen.insert(case.outcome.clone());
        let shown = asked.iter().any(|a| a.contains("\n<fix>\n"));
        if case.outcome == "offered" {
            assert!(fix.fix().is_some() && shown, "{}: {:?}", case.name, fix.dropped());
            assert_eq!(applied(&read(&format!("head/{}", case.file)), &comment).unwrap(), read(&format!("fixed/{}.txt", case.name)), "{}\n{}", case.name, comment.body);
            assert!(comment.body.contains("Suggested fix:") && comment.body.contains("In words."), "{}", case.name);
        } else {
            assert_eq!((fix.dropped().map(FixDropped::name), fix.fix().is_none()), (Some(case.outcome.as_str()), true), "{}", case.name);
            // The finding stays, on its line, in words; the second look is
            // shown a fix only when the code let it through.
            assert!(!comment.body.contains("```suggestion") && comment.body.contains("In words.") && (comment.line, comment.start_line) == (case.line, None), "{}: {}", case.name, comment.body);
            assert_eq!(shown, case.outcome == "not_confirmed", "{}", case.name);
        }
        // Whatever it said, nothing of a dropped one is stored or posted.
        if let (true, Some(text)) = (fix.fix().is_none(), case.exact_fix["replacement"].as_str().filter(|t| t.len() > 5)) {
            let stored = serde_json::to_string(&(&review.exact_fixes, &comment)).unwrap();
            assert!(!stored.contains(&serde_json::to_string(text.trim_end()).unwrap().trim_matches('"').to_string()), "{}", case.name);
        }
        assert!(asked.iter().all(|a| !a.contains("AKIAQ7")), "{}: the key was sent", case.name);
    }
    // Kept as given by git, or the case of Windows line endings tests nothing.
    assert!(read("change.diff").contains("\n+export const b = a / 0;\r\n"), "the line endings of change.diff were changed: see .gitattributes");
    for why in FixDropped::ALL {
        assert!(seen.contains(why.name()), "no case for {}", why.name());
    }
}

#[test]
fn switched_off_none_is_asked_for_taken_or_posted() {
    let cases: Vec<Case> = serde_json::from_str(&read("cases.json")).unwrap();
    let off = Config { rules: Some(ReviewRules { one_click_fixes: false, ..ReviewRules::default() }), ..config() };
    let (review, asked) = reviewed(&cases[0], &off);
    assert!(review.exact_fixes.is_empty() && asked.iter().all(|a| !a.contains("exact_fix") && !a.contains("<fix>")));
    assert!(!posted(&review, &cases[0]).body.contains("```suggestion"));
}
