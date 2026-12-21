use crate::shared::types::{Finding, GuidelinesSource, Review, Severity};
use serde::{Deserialize, Serialize};

/// Line comments posted at most; the rest are listed in the summary.
pub const MAX_INLINE: usize = 30;

/// GitHub takes a review body of 65,536 characters; the draft keeps under.
const MAX_BODY_CHARS: usize = 60_000;

/// Where the drafted summary's footer starts.
pub const FOOTER_START: &str = "\n---\n<sub>Posted by";

/// The words of a pull request review, before it is sent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Draft {
    /// The summary.
    pub body: String,
    /// One per finding the check did not reject, most serious first, at
    /// most `MAX_INLINE`.
    pub comments: Vec<DraftComment>,
    /// The findings over the limit, written into the summary instead.
    pub listed_in_body: Vec<String>,
}

/// A comment on one line of the pull request's new side.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DraftComment {
    pub finding_id: String,
    pub path: String,
    pub line: u32,
    pub body: String,
}

/// Text a model or a repository wrote, made safe to post: `&` and `<`
/// escaped so nothing reads as HTML; `@name` broken with a zero-width
/// space so nobody is notified; `#12` broken the same way so no other
/// issue or pull request gets a cross-reference. Links are made inert, so
/// a review cannot be made to post a live link under the reviewer's name:
/// a zero-width space after a scheme's `:` (before `//`) and after a bare
/// `www`, and a Markdown link or image's `](` written `]\(`. A line that
/// would be a heading gets a `\` before its `#`.
pub fn neutralise(text: &str) -> String {
    let text = text.replace('&', "&amp;").replace('<', "&lt;").replace("](", "]\\(");
    let text = text.split('\n').map(unheaded).collect::<Vec<_>>().join("\n");
    let mut out = String::with_capacity(text.len() + 8);
    let mut prev: Option<char> = None;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        out.push(c);
        let next = chars.peek().map(|&(_, n)| n);
        let word_start = !prev.is_some_and(|p| p.is_alphanumeric() || ".-_/".contains(p));
        if (c == '@' && next.is_some_and(|n| n.is_alphanumeric() || n == '-' || n == '_'))
            || (c == '#' && next.is_some_and(|n| n.is_ascii_digit()))
            || (c == ':' && text[i + 1..].starts_with("//"))
        {
            out.push('\u{200B}');
        } else if word_start && text[i..].get(..4).is_some_and(|w| w.eq_ignore_ascii_case("www.")) {
            // `www`, the zero-width space, then the `.`: no autolink.
            for _ in 0..2 {
                if let Some((_, w)) = chars.next() {
                    out.push(w);
                }
            }
            out.push('\u{200B}');
        }
        prev = out.chars().last();
    }
    out
}

/// A line that Markdown would read as a heading (up to three spaces, one
/// or more `#`, then a space or nothing) gets a `\` before its `#`.
fn unheaded(line: &str) -> String {
    let rest = line.trim_start_matches(' ');
    let indent = line.len() - rest.len();
    let after = rest.trim_start_matches('#');
    if indent <= 3 && after.len() < rest.len() && (after.is_empty() || after.starts_with([' ', '\t'])) {
        format!("{}\\{rest}", &line[..indent])
    } else {
        line.to_string()
    }
}

/// A finding's title as posted: one line, and no backtick to open a code
/// span that runs on into the rest of the comment.
fn title(text: &str) -> String {
    neutralise(&text.split_whitespace().collect::<Vec<_>>().join(" ").replace('`', "'"))
}

/// Model text with a code fence it never closed gets the closing fence, so
/// nothing after it is shown as code. A fence is a line starting with three
/// or more backticks or tildes; a block is closed by a line of at least as
/// many of the same character and nothing else.
fn closed(text: &str) -> String {
    let mut open: Option<(char, usize)> = None;
    for line in text.lines() {
        let line = line.trim_start();
        let Some(c) = line.chars().next().filter(|c| *c == '`' || *c == '~') else { continue };
        let n = line.len() - line.trim_start_matches(c).len();
        if n < 3 {
            continue;
        }
        match open {
            None => open = Some((c, n)),
            Some((o, m)) if o == c && n >= m && line.trim_start_matches(c).trim().is_empty() => open = None,
            Some(_) => {}
        }
    }
    match open {
        Some((c, n)) => format!("{}\n{}", text.trim_end_matches('\n'), c.to_string().repeat(n)),
        None => text.to_string(),
    }
}

/// A path or a short value in a code span: no backtick or line break can
/// end it early (and nothing in a code span mentions anyone).
fn code(text: &str) -> String {
    format!("`{}`", text.replace(['`', '\n', '\r'], "'"))
}

/// A fenced block a suggestion cannot break out of: the fence is longer
/// than any run of backticks inside it.
fn fenced(text: &str) -> String {
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat((longest + 1).max(3));
    format!("{fence}\n{}\n{fence}", text.trim_end_matches('\n'))
}

/// One finding as the text of its line comment.
fn comment(f: &Finding) -> String {
    let mut out = format!("**{}**: {}\n\n{}", f.severity.name().to_uppercase(), title(&f.title), neutralise(&closed(f.comment.trim())));
    if let Some(s) = f.suggestion.as_deref().filter(|s| !s.trim().is_empty()) {
        out.push_str(&format!("\n\nSuggested fix:\n\n{}", fenced(s)));
    }
    if let Some(c) = &f.check {
        let sure = c.confidence.map(|x| format!(" ({:.0}% sure)", x * 100.0)).unwrap_or_default();
        out.push_str(&format!("\n\nCheck: {}{sure}. {}", c.verdict.name().replace('_', " "), neutralise(&closed(c.reason.trim()))));
    }
    out
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// The review as one pull request review: a summary and a comment per
/// finding the check did not reject. Pure: nothing is sent.
pub fn draft(review: &Review) -> Draft {
    let mut kept: Vec<&Finding> = review.findings.iter().filter(|f| !f.rejected()).collect();
    kept.sort_by_key(|f| f.severity);
    let (inline, over) = kept.split_at(kept.len().min(MAX_INLINE));

    let mut body = format!("**{}**\n\nCompared: {}.\n", review.headline(), neutralise(&review.scope));
    let g = &review.guidelines;
    let source = match g.source {
        GuidelinesSource::Request => "given with the request".to_string(),
        GuidelinesSource::Repository => "the repository's own".to_string(),
        GuidelinesSource::Default => format!("the built-in defaults ({})", g.defaults.join(", ")),
    };
    body.push_str(&format!("Guidelines: {source}."));
    if !g.stacks.is_empty() {
        body.push_str(&format!(" Stack detected: {}.", g.stacks.join(", ")));
    }
    body.push('\n');
    if let Some(notice) = &g.notice {
        body.push_str(&format!("\n> {}\n", neutralise(notice)));
    }
    let counts: Vec<String> = Severity::ALL
        .into_iter()
        .filter_map(|s| {
            let n = kept.iter().filter(|f| f.severity == s).count();
            (n > 0).then(|| format!("{n} {}", s.name()))
        })
        .collect();
    if counts.is_empty() {
        body.push_str("\nFindings: none.\n");
    } else {
        body.push_str(&format!("\nFindings: {} ({} on the lines below).\n", counts.join(", "), plural(inline.len(), "comment", "comments")));
    }
    if !over.is_empty() {
        body.push_str(&format!("\n### More findings\n\nOnly {MAX_INLINE} are posted on lines; these are the rest.\n"));
        for f in over {
            body.push_str(&format!("\n#### {}\n\n{}\n", code(&format!("{}:{}", f.file, f.line)), comment(f)));
        }
    }
    let doubtful: Vec<&Finding> = review.findings.iter().filter(|f| f.rejected()).collect();
    if !doubtful.is_empty() {
        body.push_str("\n### Likely false positives\n\nThe check disagreed with these, so they are not posted on lines. They are kept so you can judge.\n\n");
        for f in doubtful {
            let reason = f.check.as_ref().map(|c| neutralise(&closed(c.reason.trim()))).unwrap_or_default();
            body.push_str(&format!("- **{}** {} {}: {reason}\n", f.severity.name().to_uppercase(), code(&format!("{}:{}", f.file, f.line)), title(&f.title)));
        }
    }
    if !review.skipped.is_empty() {
        body.push_str("\n### Not reviewed\n\n");
        for s in &review.skipped {
            body.push_str(&format!("- {}: {}\n", code(&s.file), neutralise(&s.reason)));
        }
    }
    if review.dropped > 0 {
        body.push_str(&format!("\n{} the reviewer proposed pointed at no line of the diff and {} dropped.\n", plural(review.dropped as usize, "finding", "findings"), if review.dropped == 1 { "was" } else { "were" }));
    }
    if !review.checked && review.findings.iter().any(|f| f.source != "scan-secrets") {
        body.push_str("\nThe findings were not checked a second time.\n");
    }
    if body.chars().count() > MAX_BODY_CHARS {
        body = body.chars().take(MAX_BODY_CHARS).collect::<String>() + "\n\n(The rest was cut: GitHub takes no longer summary.)\n";
    }
    body.push_str(FOOTER_START);
    body.push_str(" the in-house reviewer. It only comments: it never approves or requests changes.</sub>\n");

    Draft {
        body,
        comments: inline.iter().map(|f| DraftComment { finding_id: f.id.clone(), path: f.file.clone(), line: f.line, body: comment(f) }).collect(),
        listed_in_body: over.iter().map(|f| f.id.clone()).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::types::{Check, GuidelinesUsed, Skipped, Status, Verdict};

    pub fn finding(id: &str, severity: Severity, verdict: Option<Verdict>) -> Finding {
        Finding {
            id: id.into(),
            file: "app/page.tsx".into(),
            line: 3,
            severity,
            title: format!("title {id}"),
            comment: "why".into(),
            suggestion: None,
            source: "review-changes".into(),
            check: verdict.map(|verdict| Check { verdict, confidence: Some(0.9), reason: "because".into() }),
        }
    }

    pub fn review(findings: Vec<Finding>) -> Review {
        Review {
            status: Status::Complete,
            scope: "pull request #12 of a/b: Add search".into(),
            files_reviewed: vec!["app/page.tsx".into()],
            findings,
            skipped: vec![Skipped { file: "package-lock.json".into(), reason: "a lock file".into(), by_design: true }],
            dropped: 0,
            checked: true,
            guidelines: GuidelinesUsed { source: GuidelinesSource::Default, stacks: vec!["React".into()], defaults: vec!["general".into(), "react".into()], notice: Some("No guidelines of its own.".into()) },
        }
    }

    #[test]
    fn the_summary_says_how_it_ended_and_rejected_findings_are_listed_not_posted_on_lines() {
        let d = draft(&review(vec![finding("f-1", Severity::Minor, Some(Verdict::Confirmed)), finding("f-2", Severity::Critical, Some(Verdict::Unsure)), finding("f-3", Severity::Major, Some(Verdict::Rejected))]));
        assert!(d.body.starts_with("**Review complete: 1 file reviewed, 2 findings and 1 the check thinks is wrong.**"), "{}", d.body);
        assert!(d.body.contains("Compared: pull request #\u{200B}12 of a/b: Add search."));
        assert!(d.body.contains("Guidelines: the built-in defaults (general, react). Stack detected: React."));
        assert!(d.body.contains("> No guidelines of its own."));
        assert!(d.body.contains("Findings: 1 critical, 1 minor (2 comments on the lines below)."));
        assert!(d.body.contains("### Likely false positives") && d.body.contains("- **MAJOR** `app/page.tsx:3` title f-3: because"));
        assert!(d.body.contains("### Not reviewed\n\n- `package-lock.json`: a lock file"));
        assert!(d.body.contains("Posted by the in-house reviewer"));
        let ids: Vec<&str> = d.comments.iter().map(|c| c.finding_id.as_str()).collect();
        assert_eq!(ids, ["f-2", "f-1"]);
        assert_eq!(d.comments[0].body, "**CRITICAL**: title f-2\n\nwhy\n\nCheck: unsure (90% sure). because");
        assert!(d.listed_in_body.is_empty());
    }

    #[test]
    fn an_incomplete_review_never_reads_as_clean_when_posted() {
        let mut r = review(vec![]);
        r.status = Status::Incomplete;
        r.skipped.push(Skipped { file: "x.ts".into(), reason: "the review request got no usable answer".into(), by_design: false });
        let d = draft(&r);
        assert!(d.body.contains("This is not a clean result.") && !d.body.contains("no problems found"));
        assert!(d.body.contains("Findings: none."));
    }

    #[test]
    fn at_most_thirty_comments_go_on_lines_and_the_rest_are_in_the_summary() {
        let findings: Vec<Finding> = (1..=33).map(|n| finding(&format!("f-{n}"), Severity::Minor, None)).collect();
        let d = draft(&review(findings));
        assert_eq!(d.comments.len(), MAX_INLINE);
        assert_eq!(d.listed_in_body, ["f-31", "f-32", "f-33"]);
        assert!(d.body.contains("### More findings") && d.body.contains("title f-33") && d.body.contains("33 minor (30 comments"));
    }

    #[test]
    fn nothing_the_model_wrote_can_mention_anyone_inject_html_or_leave_its_fence() {
        let mut f = finding("f-1", Severity::Major, Some(Verdict::Confirmed));
        f.title = "Ask @octocat and @org/team about <script>alert(1)</script>".into();
        f.comment = "See #42 & email a@b.c".into();
        f.suggestion = Some("```\n</details>@admin\n````".into());
        f.check.as_mut().unwrap().reason = "@someone said so <img src=x>".into();
        let d = draft(&review(vec![f]));
        let c = &d.comments[0].body;
        assert!(!c.contains("@octocat") && c.contains("@\u{200B}octocat") && c.contains("@\u{200B}org/team"), "{c}");
        assert!(!c.contains("<script>") && c.contains("&lt;script>"), "{c}");
        assert!(c.contains("#\u{200B}42") && c.contains("&amp; email"), "{c}");
        assert!(c.contains("@\u{200B}someone said so &lt;img"), "{c}");
        // The suggestion sits in a fence longer than any backtick run in it.
        assert!(c.contains("Suggested fix:\n\n`````\n```\n</details>@admin\n````\n`````"), "{c}");
        assert_eq!(neutralise("a@ b @ c"), "a@ b @ c");
        assert_eq!(code("a`b\nc"), "`a'b'c`");
    }

    #[test]
    fn a_title_or_an_unclosed_fence_cannot_turn_the_rest_of_a_comment_into_code() {
        let mut f = finding("f-1", Severity::Major, Some(Verdict::Confirmed));
        f.title = "Uses `eval`\n```js\nin   a loop".into();
        f.comment = "Look:\n```js\neval(x)".into();
        f.check.as_mut().unwrap().reason = "~~~~\nstill open\n~~~".into();
        let c = &draft(&review(vec![f])).comments[0].body;
        assert!(c.starts_with("**MAJOR**: Uses 'eval' '''js in a loop\n\n"), "{c}");
        assert!(c.contains("Look:\n```js\neval(x)\n```\n\nCheck:"), "{c}");
        assert!(c.ends_with("~~~~\nstill open\n~~~\n~~~~"), "{c}");
        // A closed fence is left as it is.
        assert_eq!(closed("a\n```\nb\n```"), "a\n```\nb\n```");
        assert_eq!(closed("````\n```\n````"), "````\n```\n````");
    }

    #[test]
    fn links_and_headings_in_model_text_are_made_inert_but_a_suggestion_is_kept_as_written() {
        assert_eq!(neutralise("[click](https://evil.example/x)"), "[click]\\(https:\u{200B}//evil.example/x)");
        assert_eq!(neutralise("see https://evil.example now"), "see https:\u{200B}//evil.example now");
        assert_eq!(neutralise("![img](http://x)"), "![img]\\(http:\u{200B}//x)");
        assert_eq!(neutralise("go to www.evil.example or WWW.x.y"), "go to www\u{200B}.evil.example or WWW\u{200B}.x.y");
        assert_eq!(neutralise("# heading\n  ## two\n#3 is fine\nnot # one\n#hashtag"), "\\# heading\n  \\## two\n#\u{200B}3 is fine\nnot # one\n#hashtag");
        assert_eq!(neutralise("a.www.b and http:/x"), "a.www.b and http:/x");
        let mut f = finding("f-1", Severity::Major, None);
        f.comment = "[click](https://evil.example/x)".into();
        f.suggestion = Some("fetch(\"https://api.example/x\")".into());
        let c = &draft(&review(vec![f])).comments[0].body;
        assert!(!c.contains("](https") && c.contains("[click]\\(https:\u{200B}//evil"), "{c}");
        assert!(c.contains("```\nfetch(\"https://api.example/x\")\n```"), "{c}");
    }
}
