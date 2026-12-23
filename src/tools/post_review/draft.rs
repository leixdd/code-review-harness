use super::section::{section, Section};
use crate::shared::types::{owasp_counts, security_tag, Finding, FollowUp, HeldBack, HeldFinding, Review, ReviewRules, Severity, Verdict};
use crate::shared::exact_fix::{lines_named, lines_of, text_of, ExactFix};
use crate::shared::learnings::LearningsApplied;
use crate::shared::merge_check;
use serde::{Deserialize, Serialize};

/// Line comments posted at most; the rest are listed in the summary.
pub const MAX_INLINE: usize = 30;

/// GitHub takes a review body of 65,536 characters; the draft keeps under.
const MAX_BODY_CHARS: usize = 60_000;

/// How `held_back_line` starts and ends (`it` or `them`).
const HELD_START: &str = "Held back, not posted here: ";
const HELD_END: [&str; 2] = ["The review itself lists it.", "The review itself lists them."];

/// Where the drafted summary's footer starts.
pub const FOOTER_START: &str = "\n---\n<sub>Posted by";

/// The words of a pull request review, before it is sent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Draft {
    /// The summary.
    pub body: String,
    /// One per finding the check did not reject and that is not held back,
    /// most serious first, at most `MAX_INLINE`.
    pub comments: Vec<DraftComment>,
    /// The findings over the limit, written into the summary instead.
    pub listed_in_body: Vec<String>,
    /// The findings held back from posting, most serious first, each with
    /// its comment as it would be posted and why it is held back. Not
    /// sent unless a person moves one into `comments`; the summary says
    /// how many there are (`held_back_line`).
    #[serde(default)]
    pub held_back: Vec<HeldComment>,
    /// The summary of the change, when the review has one: a collapsed
    /// section of the same review, put in as it is sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change_summary: Option<Section>,
}

/// A held-back finding's comment.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HeldComment {
    #[serde(flatten)]
    pub comment: DraftComment,
    pub severity: Severity,
    pub reason: HeldBack,
    /// The reason in words.
    pub why: String,
}

/// The findings held back from posting, each once with why: the same kind
/// as one the team dismissed (`learnings`; never a critical one), or below
/// the rules' minimum severity. A dismissal, a person's explicit act, is
/// the reason given when both hold. Never one the check rejected or an
/// earlier review already reported (neither is posted anyway), and never a
/// secret or a known vulnerability: those are always posted.
pub fn hold_back(findings: &[Finding], follow_up: Option<&FollowUp>, rules: Option<&ReviewRules>, learnings: Option<&LearningsApplied>) -> Vec<HeldFinding> {
    let minimum = rules.and_then(|r| r.min_severity);
    let reason = |f: &Finding| {
        let dismissed = learnings.and_then(|l| l.of(&f.id)).filter(|_| f.severity != Severity::Critical);
        match (dismissed, minimum) {
            (Some(m), _) => Some(HeldBack::Dismissed { learning: m.learning.clone() }),
            // The most serious severity is the smallest.
            (None, Some(minimum)) if f.severity > minimum => Some(HeldBack::BelowSeverity { minimum }),
            _ => None,
        }
    };
    findings
        .iter()
        .filter(|f| !f.rejected() && !f.always_posted() && !follow_up.is_some_and(|u| u.already(&f.id)))
        .filter_map(|f| Some(HeldFinding { finding_id: f.id.clone(), reason: reason(f)?, posted_by_hand: false }))
        .collect()
}

/// What the summary says of the findings held back: how many, of which
/// severity, and why, a sentence per reason; empty when there are none.
pub fn held_back_line(held: &[HeldComment]) -> String {
    if held.is_empty() {
        return String::new();
    }
    let mut reasons: Vec<&str> = Vec::new();
    for h in held {
        if !reasons.contains(&h.why.as_str()) {
            reasons.push(&h.why);
        }
    }
    let each: Vec<String> = reasons
        .iter()
        .map(|why| {
            let counts: Vec<String> = Severity::ALL
                .into_iter()
                .filter_map(|s| {
                    let n = held.iter().filter(|h| h.why == *why && h.severity == s).count();
                    (n > 0).then(|| format!("{n} {}", s.name()))
                })
                .collect();
            format!("{} {why}", counts.join(", "))
        })
        .collect();
    let (n, it) = (plural(held.len(), "finding", "findings"), if held.len() == 1 { "it" } else { "them" });
    format!("{HELD_START}{n} ({}). The review itself lists {it}.", each.join("; "))
}

/// `summary` with its sentence on the findings held back made true of
/// `held`, whatever a person made of the number in it: the first line that
/// starts as `held_back_line` does and goes on with a number (list marks
/// and the like before it are kept), up to the sentence's end, or the
/// line's when a person cut that. A summary without one is left as it is:
/// it gives no count.
pub fn with_held_back(summary: &str, held: &[HeldComment]) -> String {
    let mut done = false;
    let lines: Vec<String> = summary
        .split('\n')
        .map(|line| {
            let text = line.trim_start_matches(|c: char| !c.is_alphanumeric());
            let ours = text.strip_prefix(HELD_START).is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()));
            if done || !ours {
                return line.to_string();
            }
            done = true;
            let end = HELD_END.iter().filter_map(|e| text.find(e).map(|i| i + e.len())).min().unwrap_or(text.trim_end().len());
            format!("{}{}{}", &line[..line.len() - text.len()], held_back_line(held), &text[end..])
        })
        .collect();
    lines.join("\n")
}

/// A comment on one line of the pull request's new side.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DraftComment {
    pub finding_id: String,
    pub path: String,
    pub line: u32,
    pub body: String,
    /// The exact fix offered with it (decision 0042): posted as a block the
    /// author applies with one click, unless a person takes it out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix: Option<DraftFix>,
}

/// A comment's one-click block, kept apart from its words until it is sent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DraftFix {
    /// The lines it replaces.
    pub first: u32,
    pub last: u32,
    /// What they say now, from the diff.
    pub before: Vec<String>,
    /// The new text of those lines (`exact_fix::lines_of`); empty: they are
    /// deleted.
    pub text: String,
    /// What the comment ends with instead when there is no block; empty
    /// when its words say the fix already.
    pub prose: String,
}

impl DraftComment {
    /// The comment with its fix in words only, on the finding's line.
    pub fn in_prose(&self) -> DraftComment {
        let prose = self.fix.as_ref().map(|f| f.prose.as_str()).filter(|p| !p.is_empty());
        let body = prose.map_or_else(|| self.body.clone(), |p| format!("{}\n\n{p}", closed(self.body.trim_end())));
        DraftComment { body, fix: None, ..self.clone() }
    }

    /// The comment's text as sent with its block: the words, then the
    /// block, which a fence left open in the words cannot swallow.
    pub(super) fn with_block(&self, f: &DraftFix) -> String {
        format!("{}\n\nOne-click fix for {}. Read it before you commit it:\n\n{}", closed(self.body.trim_end()), lines_named(f.first, f.last), suggestion_block(&lines_of(&f.text)))
    }
}

/// Text a model or a repository wrote, made safe to post: `&` and `<`
/// escaped so nothing reads as HTML; `@name` broken with a zero-width
/// space so nobody is notified; `#12` broken the same way so no other
/// issue or pull request gets a cross-reference. Links are made inert, so
/// a review cannot be made to post a live link under the reviewer's name:
/// a zero-width space after a scheme's `:` (before `//`) and after a bare
/// `www`, and, outside code (`unlinked`), every `[` written `\[` and a
/// `](` written `]\(`, so no link form (inline, reference, shortcut, a
/// definition, an image) can resolve. A line that would be a heading gets a
/// `\` before its `#`. The text may sit mid-line, so a fence on its first
/// line is not trusted as one.
pub fn neutralise(text: &str) -> String {
    escaped(&unlinked(text, false))
}

/// `neutralise` for text that starts a line of its own (a comment's body):
/// a fence on its first line counts.
fn neutralise_block(text: &str) -> String {
    escaped(&unlinked(text, true))
}

/// The rest of `neutralise`, on text whose brackets are dealt with.
fn escaped(text: &str) -> String {
    let text = text.replace('&', "&amp;").replace('<', "&lt;");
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

/// A fence line (at most three spaces, then three or more backticks or
/// tildes; a backtick fence's info string holds no backtick): its
/// character, its length and its indent.
fn fence(line: &str) -> Option<(char, usize, usize)> {
    let rest = line.trim_start_matches(' ');
    let indent = line.len() - rest.len();
    let c = rest.chars().next().filter(|c| *c == '`' || *c == '~')?;
    let after = rest.trim_start_matches(c);
    let n = rest.len() - after.len();
    (indent <= 3 && n >= 3 && !(c == '`' && after.contains('`'))).then_some((c, n, indent))
}

/// Whether `line` closes a fence of `n` `c`s: at least as many of the same
/// character and nothing else.
fn closes(line: &str, c: char, n: usize) -> bool {
    fence(line).is_some_and(|(d, m, _)| d == c && m >= n && line.trim_start_matches(' ').trim_start_matches(c).trim().is_empty())
}

/// Every `[` outside code written `\[`, and a `](` written `]\(`, so no
/// link can resolve; text in a code span or a fenced block is left as it
/// is. What is taken as code is only what Markdown is sure to read as
/// code wherever the text is put, and nothing is left that could open
/// code past the text's end: a fenced block only when its opening line is
/// at the start of a line (`at_line_start` for the first line) with no
/// indent and it is closed within the text; a code span only when it is
/// closed on the same line with no `|` in it (a table cell would split it).
/// Any other fence line or backtick run is escaped, so it opens nothing.
fn unlinked(text: &str, at_line_start: bool) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out = String::with_capacity(text.len() + 8);
    let mut k = 0;
    while k < lines.len() {
        if k > 0 {
            out.push('\n');
        }
        let line = lines[k];
        let opener = fence(line).filter(|&(_, _, indent)| indent == 0 && (k > 0 || at_line_start));
        let end = opener.and_then(|(c, n, _)| (k + 1..lines.len()).find(|&j| closes(lines[j], c, n)));
        if let Some(end) = end {
            out.push_str(plain_opener(line));
            out.push('\n');
            out.push_str(&lines[k + 1..=end].join("\n"));
            k = end + 1;
            continue;
        }
        match fence(line) {
            // A tilde fence that is not trusted is made plain text (a
            // backtick one is, as an unclosed backtick run, just below).
            Some(('~', _, indent)) => {
                out.push_str(&line[..indent]);
                out.push('\\');
                inline_unlinked(&line[indent..], &mut out);
            }
            _ => inline_unlinked(line, &mut out),
        }
        k += 1;
    }
    out
}

/// A code block's opening line, without its info string when that would
/// make the block one GitHub applies with a click: only an exact fix the
/// checks kept is ever one (`suggestion_block`).
fn plain_opener(line: &str) -> &str {
    let info = line.trim_start_matches(['`', '~']);
    let applied = info.trim_start().get(..10).is_some_and(|w| w.eq_ignore_ascii_case("suggestion"));
    if applied { &line[..line.len() - info.len()] } else { line }
}

/// `unlinked` for one line outside a fenced block.
fn inline_unlinked(line: &str, out: &mut String) {
    let chars: Vec<char> = line.chars().collect();
    let run = |i: usize| chars[i..].iter().take_while(|&&c| c == '`').count();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            // An escaped character stays as written (`\[` is plain already).
            '\\' if chars.get(i + 1).is_some_and(char::is_ascii_punctuation) => {
                out.push(c);
                out.push(chars[i + 1]);
                i += 2;
                continue;
            }
            '`' => {
                let n = run(i);
                let mut j = i + n;
                let close = loop {
                    if j >= chars.len() || chars[j] == '|' {
                        break None;
                    }
                    if chars[j] == '`' {
                        let m = run(j);
                        if m == n {
                            break Some(j);
                        }
                        j += m;
                    } else {
                        j += 1;
                    }
                };
                match close {
                    Some(j) => out.extend(&chars[i..j + n]),
                    None => (0..n).for_each(|_| out.push_str("\\`")),
                }
                i = close.map_or(i + n, |j| j + n);
                continue;
            }
            '[' => out.push_str("\\["),
            ']' if chars.get(i + 1) == Some(&'(') => {
                out.push_str("]\\(");
                i += 2;
                continue;
            }
            _ => out.push(c),
        }
        i += 1;
    }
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
/// or more backticks or tildes after at most three spaces (four or more
/// make an indented code line, not a fence); a block is closed by a line of
/// at least as many of the same character and nothing else.
fn closed(text: &str) -> String {
    let mut open: Option<(char, usize)> = None;
    for line in text.lines() {
        match open {
            None => open = fence(line).map(|(c, n, _)| (c, n)),
            Some((c, n)) if closes(line, c, n) => open = None,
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
pub(super) fn code(text: &str) -> String {
    format!("`{}`", text.replace(['`', '\n', '\r'], "'"))
}

/// A fenced block a suggestion cannot break out of: the fence is longer
/// than any run of backticks inside it.
fn fenced(text: &str) -> String {
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat((longest + 1).max(3));
    format!("{fence}\n{}\n{fence}", text.trim_end_matches('\n'))
}

/// The lines as GitHub's suggestion block: exactly these lines, a fence
/// longer than any run of backticks in them, so nothing in it can end the
/// block, and all of it is code: no mention, link or markup.
fn suggestion_block(lines: &[String]) -> String {
    let longest = lines.iter().flat_map(|l| l.split(|c| c != '`')).map(str::len).max().unwrap_or(0);
    let fence = "`".repeat((longest + 1).max(3));
    let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
    format!("{fence}suggestion\n{text}{fence}")
}

/// A finding's fix in words, as a comment without a block has it.
fn suggested(f: &Finding) -> Option<String> {
    f.suggestion.as_deref().filter(|s| !s.trim().is_empty()).map(|s| format!("Suggested fix:\n\n{}", fenced(s)))
}

/// The block offered with a finding: its exact fix, and only when the
/// second look confirmed the finding. `prose` is the finding's own fix in
/// words when that says no more than the block, which then stands in its
/// place, or the block's own text when the finding has none: a block given
/// up, by GitHub or by a person, is always there in words.
fn draft_fix(f: &Finding, fix: &ExactFix) -> DraftFix {
    let text = text_of(&fix.after);
    let bare = |s: &str| s.split_whitespace().collect::<String>();
    let lines = lines_named(fix.first, fix.last);
    let prose = match (f.suggestion.as_deref().filter(|s| !s.trim().is_empty()), suggested(f)) {
        (Some(s), Some(words)) if bare(s) == bare(&text) || (fix.after.is_empty() && s == format!("Delete {lines}.")) => words,
        (_, Some(_)) => String::new(),
        _ if fix.after.is_empty() => format!("Suggested fix: delete {lines}."),
        _ if text.trim().is_empty() => format!("Suggested fix: leave {lines} empty."),
        _ => format!("Suggested fix for {lines}:\n\n{}", fenced(&text)),
    };
    DraftFix { first: fix.first, last: fix.last, before: fix.before.clone(), text, prose }
}

/// One finding as the text of its line comment, with its label when it is
/// like something dismissed before and posted all the same (critical).
fn comment(f: &Finding, review: &Review, fix_in_words: bool) -> String {
    let mut out = format!("**{}**: {}\n\n", f.severity.name().to_uppercase(), title(&f.title));
    if let Some(m) = review.learnings.as_ref().and_then(|l| l.of(&f.id)).filter(|_| f.severity == Severity::Critical) {
        out.push_str(&format!("_{}; a critical finding is always posted._\n\n", m.label()));
    }
    // The ids are validated and the names are ours.
    if let Some(tag) = security_tag(f) {
        out.push_str(&format!("_{tag}_\n\n"));
    }
    out.push_str(&neutralise_block(&closed(f.comment.trim())));
    if let Some(s) = suggested(f).filter(|_| fix_in_words) {
        out.push_str(&format!("\n\n{s}"));
    }
    if let Some(c) = &f.check {
        let sure = c.how_sure();
        out.push_str(&format!("\n\nCheck: {}{sure}. {}", c.verdict.name().replace('_', " "), neutralise(&closed(c.reason.trim()))));
    }
    out
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn footer(body: &mut String) {
    body.push_str(FOOTER_START);
    body.push_str(" the in-house reviewer. It only comments: it never approves or requests changes.</sub>\n");
}

/// With the repository's merge check on: what it says of this review.
fn merge_check_line(review: &Review, body: &mut String) {
    if let Some(line) = review.rules.as_ref().and_then(|r| r.fail_check_at) {
        body.push_str(&format!("\n{}\n", merge_check::summary(review, line)));
    }
}

/// Files a ceiling left out that a posted summary names with their reason;
/// the rest is counted, and the review itself lists every one.
const MAX_LEFT_OUT: usize = 20;

/// The files left out by the ceiling, for the top of the summary (a few
/// names: it stays when a long summary is cut) and for its own list.
fn left_out(review: &Review) -> (String, String) {
    let files = review.not_yet_reviewed();
    if files.is_empty() {
        return (String::new(), String::new());
    }
    let more = |shown: usize, of: &str| match files.len().saturating_sub(shown) {
        0 => String::new(),
        n => format!("{of}{n} more"),
    };
    let named: Vec<String> = files.iter().take(5).map(|f| code(&f.file)).collect();
    let mut list: String = files.iter().take(MAX_LEFT_OUT).map(|f| format!("- {}: left out by the ceiling ({})\n", code(&f.file), neutralise(&f.why))).collect();
    if files.len() > MAX_LEFT_OUT {
        list.push_str(&format!("{}: the review itself lists every one.\n", more(MAX_LEFT_OUT, "- and ")));
    }
    (format!("\nNot reviewed: {}{}.\n\n", named.join(", "), more(5, " and ")), list)
}

/// What a ceiling cut, under the headline.
fn cut_lines(review: &Review) -> String {
    let mut out = left_out(review).0;
    if let Some(cut) = review.cut.as_ref().filter(|c| c.unchecked > 0) {
        out.push_str(&if cut.left_out.is_empty() { format!("\n{}\n", cut.line()) } else { format!("\n{} not checked a second time: the same ceiling.\n", plural(cut.unchecked as usize, "finding was", "findings were")) });
    }
    out
}

/// A follow-up with nothing new to post: the summary alone (how it ended,
/// the follow-up's counts, and what could not be reviewed, so an
/// incomplete review never reads as clean), no line comments.
fn short_follow_up(review: &Review, mut body: String, held_back: Vec<HeldComment>, security: &str) -> Draft {
    if !held_back.is_empty() {
        body.push_str(&format!("\n{}\n", held_back_line(&held_back)));
    }
    merge_check_line(review, &mut body);
    body.push_str(security);
    let missed: Vec<_> = review.skipped.iter().filter(|s| !s.by_design).collect();
    let cut = left_out(review).1;
    if !missed.is_empty() || !cut.is_empty() {
        body.push_str("\n### Not reviewed\n\n");
        body.push_str(&cut);
        for s in missed {
            body.push_str(&format!("- {}: {}\n", code(&s.file), neutralise(&s.reason)));
        }
    }
    if review.dropped > 0 {
        body.push_str(&format!("\n{} the reviewer proposed pointed at no line of the diff and {} dropped.\n", plural(review.dropped as usize, "finding", "findings"), if review.dropped == 1 { "was" } else { "were" }));
    }
    if !review.checked && review.findings.iter().any(|f| f.source == "review-changes") {
        body.push_str("\nThe findings were not checked a second time.\n");
    }
    if body.chars().count() > MAX_BODY_CHARS {
        body = body.chars().take(MAX_BODY_CHARS).collect::<String>() + "\n\n(The rest was cut: GitHub takes no longer summary.)\n";
    }
    footer(&mut body);
    Draft { body, comments: Vec::new(), listed_in_body: Vec::new(), held_back, change_summary: review.change_summary.as_ref().and_then(section) }
}

/// The review as one pull request review: a summary and a comment per
/// finding the check did not reject. Pure: nothing is sent.
pub fn draft(review: &Review) -> Draft {
    // A follow-up posts only what an earlier review did not report.
    let follow = review.follow_up.as_ref();
    let reported_before = |f: &Finding| follow.is_some_and(|u| u.already(&f.id));
    let mut kept: Vec<&Finding> = review.findings.iter().filter(|f| !f.rejected() && !reported_before(f) && review.held(&f.id).is_none()).collect();
    kept.sort_by_key(|f| f.severity);
    let on_line = |f: &Finding| {
        let confirmed = f.check.as_ref().is_some_and(|c| c.verdict == Verdict::Confirmed);
        let fix = review.exact_fix(&f.id).and_then(|x| x.fix()).filter(|_| confirmed).map(|x| draft_fix(f, x));
        let in_words = fix.as_ref().is_none_or(|x| x.prose.is_empty());
        DraftComment { finding_id: f.id.clone(), path: f.file.clone(), line: f.line, body: comment(f, review, in_words), fix }
    };
    // Never one that is not posted anyway: it would be said twice.
    let mut held: Vec<(&Finding, &HeldBack)> = review.findings.iter().filter(|f| !f.rejected() && !reported_before(f)).filter_map(|f| Some((f, review.held(&f.id)?))).collect();
    held.sort_by_key(|(f, _)| f.severity);
    let held_back: Vec<HeldComment> = held.iter().map(|&(f, reason)| HeldComment { comment: on_line(f), severity: f.severity, reason: reason.clone(), why: reason.why() }).collect();
    // With those held back, so the count stays true when a person posts one.
    let security = owasp_counts(&kept, &held.iter().map(|(f, _)| *f).collect::<Vec<_>>()).map(|(heading, counts)| format!("\n{heading}:\n\n{counts}")).unwrap_or_default();
    let (inline, over) = kept.split_at(kept.len().min(MAX_INLINE));

    let mut body = format!("**{}**\n\nCompared: {}.\n", review.headline(), neutralise(&review.scope));
    body.push_str(&cut_lines(review));
    // One that was asked for and could not be made is said, with why; new
    // commits too few for one are not worth the author's time.
    if let Some(line) = review.change_summary.as_ref().filter(|s| s.failed).and_then(|s| s.no_summary()) {
        body.push_str(&format!("\n{}\n", neutralise(&line)));
    }
    if let Some(u) = follow {
        body.push_str(&format!("\n{}\n", neutralise(&u.line(&review.findings))));
    }
    if let Some(line) = review.learnings_line() {
        body.push_str(&format!("\n{}\n", neutralise(&line)));
    }
    if follow.is_some() {
        // The summary alone only when nothing at all is new: a new finding
        // the check thinks is wrong is still listed, as in any review.
        if kept.is_empty() && !review.findings.iter().any(|f| f.rejected() && !reported_before(f)) {
            return short_follow_up(review, body, held_back, &security);
        }
    }
    let g = &review.guidelines;
    let source = g.source_phrase();
    body.push_str(&format!("Guidelines: {source}."));
    if !g.stacks.is_empty() {
        body.push_str(&format!(" Stack detected: {}.", g.stacks.join(", ")));
    }
    body.push('\n');
    if let Some(notice) = &g.notice {
        body.push_str(&format!("\n> {}\n", neutralise(notice)));
    }
    if let Some(c) = &review.context {
        body.push_str(&format!("\n{}\n", neutralise(&c.line())));
    }
    let counts: Vec<String> = Severity::ALL
        .into_iter()
        .filter_map(|s| {
            let n = kept.iter().filter(|f| f.severity == s).count();
            (n > 0).then(|| format!("{n} {}", s.name()))
        })
        .collect();
    if counts.is_empty() {
        // With some held back, "none" would not be true: the line after says it.
        if held_back.is_empty() {
            body.push_str("\nFindings: none.\n");
        }
    } else {
        body.push_str(&format!("\nFindings: {} ({} on the lines below).\n", counts.join(", "), plural(inline.len(), "comment", "comments")));
    }
    if !held_back.is_empty() {
        body.push_str(&format!("\n{}\n", held_back_line(&held_back)));
    }
    merge_check_line(review, &mut body);
    body.push_str(&security);
    if !over.is_empty() {
        body.push_str(&format!("\n### More findings\n\nOnly {MAX_INLINE} are posted on lines; these are the rest.\n"));
        for f in over {
            body.push_str(&format!("\n#### {}\n\n{}\n", code(&format!("{}:{}", f.file, f.line)), comment(f, review, true)));
        }
    }
    if let Some(u) = follow.filter(|u| !u.lines_changed.is_empty()) {
        body.push_str("\n### Earlier findings whose lines were changed\n\nThe new commits changed or removed the lines these point at. Whether the problem is gone was not checked.\n\n");
        for c in &u.lines_changed {
            let f = &c.finding;
            body.push_str(&format!("- **{}** {} {}\n", f.severity.name().to_uppercase(), code(&format!("{}:{}", f.file, f.line)), title(&f.title)));
        }
    }
    let doubtful: Vec<&Finding> = review.findings.iter().filter(|f| f.rejected() && !reported_before(f)).collect();
    if !doubtful.is_empty() {
        body.push_str("\n### Likely false positives\n\nThe check disagreed with these, so they are not posted on lines. They are kept so you can judge.\n\n");
        for f in doubtful {
            let reason = f.check.as_ref().map(|c| neutralise(&closed(c.reason.trim()))).unwrap_or_default();
            body.push_str(&format!("- **{}** {} {}: {reason}\n", f.severity.name().to_uppercase(), code(&format!("{}:{}", f.file, f.line)), title(&f.title)));
        }
    }
    let cut = left_out(review).1;
    if !review.skipped.is_empty() || !cut.is_empty() {
        body.push_str("\n### Not reviewed\n\n");
        body.push_str(&cut);
        for s in &review.skipped {
            body.push_str(&format!("- {}: {}\n", code(&s.file), neutralise(&s.reason)));
        }
    }
    if review.dropped > 0 {
        body.push_str(&format!("\n{} the reviewer proposed pointed at no line of the diff and {} dropped.\n", plural(review.dropped as usize, "finding", "findings"), if review.dropped == 1 { "was" } else { "were" }));
    }
    if !review.checked && review.findings.iter().any(|f| f.source == "review-changes") {
        body.push_str("\nThe findings were not checked a second time.\n");
    }
    if body.chars().count() > MAX_BODY_CHARS {
        body = body.chars().take(MAX_BODY_CHARS).collect::<String>() + "\n\n(The rest was cut: GitHub takes no longer summary.)\n";
    }
    footer(&mut body);

    Draft {
        body,
        comments: inline.iter().map(|f| on_line(f)).collect(),
        listed_in_body: over.iter().map(|f| f.id.clone()).collect(),
        held_back,
        change_summary: review.change_summary.as_ref().and_then(section),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::types::{Check, CheckedBy, GuidelinesSource, GuidelinesUsed, Skipped, Status};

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
            check: verdict.map(|verdict| Check { verdict, confidence: Some(0.9), reason: "because".into(), probability: None, by: CheckedBy::Chat }),
            owasp: None,
            cwe: None,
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
            guidelines: GuidelinesUsed { source: GuidelinesSource::Default, stacks: vec!["React".into()], defaults: vec!["general".into(), "react".into()], notice: Some("No guidelines of its own.".into()), overridden: Vec::new(), texts: Vec::new() },
            context: None,
            follow_up: None,
            learnings: None,
            rules: None,
            held_back: Vec::new(),
            change_summary: None,
            cut: None,
            limited: None,
            exact_fixes: Vec::new(),
        }
    }

    #[test]
    fn a_dismissed_kind_is_held_back_before_the_minimum_is_asked_and_a_critical_one_is_posted_with_its_label() {
        use crate::shared::learnings::LearningMatch;
        let m = |id: &str| LearningMatch { finding_id: id.into(), learning: "l-9".into(), chance: Some(0.93), compared: 1 };
        let mut secret = finding("f-6", Severity::Minor, None);
        secret.source = "scan-secrets".into();
        let mut r = review(vec![finding("f-1", Severity::Major, None), finding("f-2", Severity::Critical, None), finding("f-3", Severity::Minor, None), finding("f-4", Severity::Minor, None), finding("f-5", Severity::Major, None), secret]);
        // f-3 is both dismissed and below the minimum; f-6 cannot match, and would be posted if it did.
        r.learnings = Some(LearningsApplied { known: 1, matches: ["f-1", "f-2", "f-3", "f-6"].map(m).to_vec(), ..Default::default() });
        held(&mut r, Severity::Major);
        let d = draft(&r);
        assert_eq!(d.comments.iter().map(|c| c.finding_id.as_str()).collect::<Vec<_>>(), ["f-2", "f-5", "f-6"]);
        assert!(d.comments[0].body.contains("_Dismissed before in this repository (93% the same kind); a critical finding is always posted._"), "{}", d.comments[0].body);
        let dismissed = HeldBack::Dismissed { learning: "l-9".into() };
        assert_eq!(d.held_back.iter().map(|c| (c.comment.finding_id.as_str(), c.reason.clone())).collect::<Vec<_>>(), [("f-1", dismissed.clone()), ("f-3", dismissed), ("f-4", HeldBack::BelowSeverity { minimum: Severity::Major })]);
        // Each counted once, under its reason; the count is given in one place.
        assert!(d.body.contains("\nHeld back, not posted here: 3 findings (1 major, 1 minor dismissed before in this repository; 1 minor below this repository's minimum severity to post, major). The review itself lists them.\n"), "{}", d.body);
        assert_eq!(d.body.to_lowercase().matches("held back").count(), 2, "{}", d.body);
        assert!(d.body.contains("a critical finding is never held back.") && !d.body.contains("title f-1"));
        // A follow-up whose only new finding is held back: the short summary, the finding offered.
        let mut r = review(vec![finding("f-1", Severity::Major, None)]);
        r.learnings = Some(LearningsApplied { known: 1, matches: vec![m("f-1")], ..Default::default() });
        r.follow_up = Some(follow_up(&[]));
        r.held_back = hold_back(&r.findings, r.follow_up.as_ref(), None, r.learnings.as_ref());
        let d = draft(&r);
        assert!(d.comments.is_empty() && d.held_back.len() == 1 && d.body.contains("Held back, not posted here: 1 finding (1 major dismissed before") && !d.body.contains("Guidelines:"), "{}", d.body);
    }

    #[test]
    fn the_summary_says_how_it_ended_and_rejected_findings_are_listed_not_posted_on_lines() {
        let d = draft(&review(vec![finding("f-1", Severity::Minor, Some(Verdict::Confirmed)), finding("f-2", Severity::Critical, Some(Verdict::Unsure)), finding("f-3", Severity::Major, Some(Verdict::Rejected))]));
        assert!(d.body.starts_with("**Review complete: 1 file reviewed, 2 findings and 1 the check thinks is wrong.**"), "{}", d.body);
        assert!(d.body.contains("Compared: pull request #\u{200B}12 of a/b: Add search."));
        assert!(d.body.contains("Guidelines: the built-in defaults (general, react). Stack detected: React."));
        assert!(d.body.contains("> No guidelines of its own."));
        assert!(!d.body.contains("Context:"));
        let mut with = review(vec![]);
        with.context = Some(crate::shared::types::ContextUsed { files_indexed: 1, pieces: 1, left_out: 2, truncated_tree: true, ..Default::default() });
        assert!(draft(&with).body.contains("\nContext: 1 piece from 1 indexed file, 2 pieces left out for the size budget, the host listed only part of the repository.\n"), "{}", draft(&with).body);
        assert!(d.body.contains("Findings: 1 critical, 1 minor (2 comments on the lines below)."));
        assert!(d.body.contains("### Likely false positives") && d.body.contains("- **MAJOR** `app/page.tsx:3` title f-3: because"));
        assert!(d.body.contains("### Not reviewed\n\n- `package-lock.json`: a lock file"));
        assert!(d.body.contains("Posted by the in-house reviewer"));
        let ids: Vec<&str> = d.comments.iter().map(|c| c.finding_id.as_str()).collect();
        assert_eq!(ids, ["f-2", "f-1"]);
        assert_eq!(d.comments[0].body, "**CRITICAL**: title f-2\n\nwhy\n\nCheck: unsure (90% sure). because");
        let mut decided = finding("f-4", Severity::Minor, None);
        decided.check = Some(Check { verdict: Verdict::Unsure, confidence: None, reason: "r".into(), probability: Some(0.55), by: CheckedBy::Decision });
        assert!(comment(&decided, &review(vec![]), true).ends_with("Check: unsure (55% likely real · decision model). r"), "{}", comment(&decided, &review(vec![]), true));
        assert!(d.listed_in_body.is_empty());
    }

    fn follow_up(already: &[&str]) -> crate::shared::types::FollowUp {
        use crate::shared::types::{FollowUp, LinesChanged, SameAs};
        FollowUp {
            since: "aaaaaaa1".into(),
            head: "bbbbbbb2".into(),
            whole: None,
            already_reported: already.iter().map(|id| SameAs { finding_id: id.to_string(), review_id: "r1".into(), earlier_id: "f-9".into(), lines_changed: false }).collect(),
            lines_changed: vec![LinesChanged { review_id: "r1".into(), finding: finding("f-7", Severity::Major, None) }],
            earlier: 3,
            ..FollowUp::default()
        }
    }

    /// A learning that matches each of them.
    #[test]
    fn a_dismissal_takes_a_finding_out_of_the_merge_check_but_never_a_critical_one_a_secret_or_a_vulnerability() {
        use crate::shared::types::{DEPENDENCY_SOURCE, SECRET_SOURCE};
        for (severity, source, counts) in [(Severity::Major, "review-changes", false), (Severity::Critical, "review-changes", true), (Severity::Major, SECRET_SOURCE, true), (Severity::Major, DEPENDENCY_SOURCE, true)] {
            let mut r = review(vec![Finding { source: source.into(), ..finding("f-1", severity, None) }]);
            r.rules = Some(ReviewRules { fail_check_at: Some(Severity::Major), ..ReviewRules::default() });
            r.learnings = Some(serde_json::from_value(serde_json::json!({"known": 1, "by": "decision", "matches": [{"finding_id": "f-1", "learning": "l-1", "chance": 0.99, "compared": 1}]})).unwrap());
            r.held_back = hold_back(&r.findings, None, r.rules.as_ref(), r.learnings.as_ref());
            assert_eq!((r.held_back.is_empty(), merge_check::counted(&r, Severity::Major).total()), (counts, usize::from(counts)), "{severity:?} {source}");
            let body = draft(&r).body;
            assert_eq!((body.contains("Merge check `reviewer` fails: 1 finding"), body.contains("1 finding at or above major is not counted: its kind was dismissed before")), (counts, !counts), "{body}");
        }
    }

    #[test]
    fn the_summary_explains_the_merge_check_only_when_it_is_on() {
        let mut r = review(vec![finding("f-1", Severity::Minor, None)]);
        held(&mut r, Severity::Major);
        assert!(!draft(&r).body.contains("Merge check"));
        r.rules.as_mut().unwrap().fail_check_at = Some(Severity::Minor);
        let d = draft(&r);
        assert!(d.body.contains("Merge check `reviewer` fails: 1 finding at or above minor. Findings held back for their severity count too"), "{}", d.body);
        // A follow-up with nothing new posts the summary alone: the check is in it.
        let mut r = review(vec![]);
        r.rules = Some(ReviewRules { fail_check_at: Some(Severity::Major), ..ReviewRules::default() });
        r.follow_up = Some(follow_up(&[]));
        let body = draft(&r).body;
        assert!(body.contains("Merge check `reviewer` passes: No findings at or above major. 1 earlier finding at or above major no longer counts: its lines were changed"), "{body}");
    }

    #[test]
    fn a_follow_up_posts_only_new_findings_and_says_what_it_left_out() {
        let mut r = review(vec![finding("f-1", Severity::Minor, Some(Verdict::Confirmed)), finding("f-2", Severity::Critical, Some(Verdict::Confirmed)), finding("f-3", Severity::Major, Some(Verdict::Rejected))]);
        r.follow_up = Some(follow_up(&["f-2"]));
        let d = draft(&r);
        assert_eq!(d.comments.iter().map(|c| c.finding_id.as_str()).collect::<Vec<_>>(), ["f-1"]);
        assert!(d.body.contains("Follow-up of the commits since aaaaaaa (now bbbbbbb): 1 new finding, 1 already reported (not repeated), 1 earlier finding whose lines were changed."), "{}", d.body);
        assert!(d.body.contains("Findings: 1 minor (1 comment on the lines below)."));
        assert!(d.body.contains("### Earlier findings whose lines were changed") && d.body.contains("Whether the problem is gone was not checked."));
        // Nothing new (the doubtful one reported before too): the summary alone.
        r.follow_up = Some(follow_up(&["f-1", "f-2", "f-3"]));
        let d = draft(&r);
        assert!(d.comments.is_empty() && d.listed_in_body.is_empty());
        assert!(d.body.contains("0 new findings, 2 already reported (not repeated)") && !d.body.contains("### "), "{}", d.body);
        assert!(d.body.contains("Posted by the in-house reviewer"));
        // Still honest when incomplete: what was not reviewed is said.
        r.status = Status::Incomplete;
        r.skipped.push(Skipped { file: "x.ts".into(), reason: "the review request got no usable answer".into(), by_design: false });
        let d = draft(&r);
        assert!(d.body.contains("This is not a clean result.") && d.body.contains("### Not reviewed\n\n- `x.ts`"), "{}", d.body);
        assert!(!d.body.contains("package-lock.json"));
        // A new finding the check thinks is wrong is never dropped: the
        // full summary, with it under likely false positives.
        let mut doubtful = review(vec![finding("f-1", Severity::Minor, Some(Verdict::Confirmed)), finding("f-3", Severity::Major, Some(Verdict::Rejected))]);
        doubtful.follow_up = Some(follow_up(&["f-1"]));
        doubtful.dropped = 2;
        let d = draft(&doubtful);
        assert!(d.comments.is_empty() && d.body.contains("### Likely false positives") && d.body.contains("title f-3"), "{}", d.body);
        assert!(d.body.contains("2 findings the reviewer proposed pointed at no line"));
        // Nothing new at all, but some dropped: the short summary says so.
        doubtful.findings.pop();
        let d = draft(&doubtful);
        assert!(!d.body.contains("### ") && d.body.contains("2 findings the reviewer proposed pointed at no line"), "{}", d.body);
        // History rewritten: said, and no claim about earlier lines.
        let mut u = follow_up(&["f-1", "f-2", "f-3"]);
        u.whole = Some("its history was rewritten (force-pushed): aaaaaaa is no longer part of it, so the whole pull request was reviewed".into());
        u.lines_changed.clear();
        r.follow_up = Some(u);
        let body = draft(&r).body;
        assert!(body.contains("Follow-up of bbbbbbb, reviewed whole: its history was rewritten") && body.contains("which earlier lines changed is not known"), "{body}");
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
        assert_eq!(neutralise("[click](https://evil.example/x)"), "\\[click]\\(https:\u{200B}//evil.example/x)");
        assert_eq!(neutralise("see https://evil.example now"), "see https:\u{200B}//evil.example now");
        assert_eq!(neutralise("![img](http://x)"), "!\\[img]\\(http:\u{200B}//x)");
        assert_eq!(neutralise("go to www.evil.example or WWW.x.y"), "go to www\u{200B}.evil.example or WWW\u{200B}.x.y");
        assert_eq!(neutralise("# heading\n  ## two\n#3 is fine\nnot # one\n#hashtag"), "\\# heading\n  \\## two\n#\u{200B}3 is fine\nnot # one\n#hashtag");
        assert_eq!(neutralise("a.www.b and http:/x"), "a.www.b and http:/x");
        let mut f = finding("f-1", Severity::Major, None);
        f.comment = "[click](https://evil.example/x)".into();
        f.suggestion = Some("fetch(\"https://api.example/x\")".into());
        let c = &draft(&review(vec![f])).comments[0].body;
        assert!(!c.contains("](https") && c.contains("\\[click]\\(https:\u{200B}//evil"), "{c}");
        assert!(c.contains("```\nfetch(\"https://api.example/x\")\n```"), "{c}");
    }
    #[test]
    fn no_link_form_resolves_outside_code_and_code_is_left_as_written() {
        // Reference, shortcut, definition and image forms: every `[` is escaped.
        assert_eq!(neutralise("[click][evil]\n\n[evil]: https://evil.example/x"), "\\[click]\\[evil]\n\n\\[evil]: https:\u{200B}//evil.example/x");
        assert_eq!(neutralise("see [evil]"), "see \\[evil]");
        assert_eq!(neutralise("![a][b]"), "!\\[a]\\[b]");
        // Plain brackets still read as brackets: `\[` renders as `[`.
        assert_eq!(neutralise("arr[0]"), "arr\\[0]");
        // Already escaped: not escaped twice.
        assert_eq!(neutralise("a \\[b](c)"), "a \\[b]\\(c)");
        // Inside a code span, nothing changes.
        assert_eq!(neutralise("use `arr[0]` and `f](x)`"), "use `arr[0]` and `f](x)`");
        assert_eq!(neutralise("``a ` [b]``"), "``a ` [b]``");
        // A backtick run with no close on its line opens nothing: it is escaped, and so is the text after it.
        assert_eq!(neutralise("`a [b]"), "\\`a \\[b]");
        assert_eq!(neutralise("`a | [b]`"), "\\`a | \\[b]\\`");
        // A fenced block in a comment is left as written.
        let mut f = finding("f-1", Severity::Major, None);
        f.comment = "Look:\n```js\nconst x = arr[0]; // [a](b)\n```\n[click][evil]".into();
        f.suggestion = Some("let y = arr[0];\n[evil]: https://x".into());
        let c = &draft(&review(vec![f])).comments[0].body;
        assert!(c.contains("```js\nconst x = arr[0]; // [a](b)\n```\n\\[click]\\[evil]"), "{c}");
        assert!(c.contains("```\nlet y = arr[0];\n[evil]: https://x\n```"), "{c}");
        // A comment may start with its fence.
        assert_eq!(neutralise_block("```\n[a](b)\n```"), "```\n[a](b)\n```");
    }

    #[test]
    fn a_fence_that_markdown_might_not_read_as_one_is_not_trusted() {
        // On the first line of text that may sit mid-line.
        assert_eq!(neutralise("```\n[a][b]\n```"), "\\`\\`\\`\n\\[a]\\[b]\n\\`\\`\\`");
        // Never closed: it could close a fence opened elsewhere.
        assert_eq!(neutralise("x\n~~~\n[a][b]"), "x\n\\~~~\n\\[a]\\[b]");
        // Indented, as in a list item.
        assert_eq!(neutralise("x\n  ~~~\n[a]\n  ~~~"), "x\n  \\~~~\n\\[a]\n  \\~~~");
        // A backtick in a backtick fence's info string: no fence at all.
        assert_eq!(neutralise("x\n```a`b\n[c]"), "x\n\\`\\`\\`a\\`b\n\\[c]");
    }

    #[test]
    fn a_fence_indented_four_spaces_is_a_code_line_not_a_fence() {
        assert_eq!(closed("a\n    ```\nb"), "a\n    ```\nb");
        assert_eq!(closed("a\n   ```\nb"), "a\n   ```\nb\n```");
        // Nor does one close a block.
        assert_eq!(closed("```\nb\n    ```"), "```\nb\n    ```\n```");
        assert_eq!(closed("```\nb\n   ```"), "```\nb\n   ```");
    }

    #[test]
    fn a_security_finding_is_posted_with_its_tag_and_counted_by_category() {
        let mut sql = finding("f-1", Severity::Critical, Some(Verdict::Confirmed));
        sql.owasp = Some("A05:2025".into());
        sql.cwe = Some("CWE-89".into());
        let mut rejected = finding("f-2", Severity::Major, Some(Verdict::Rejected));
        rejected.owasp = Some("A01:2025".into());
        let d = draft(&review(vec![sql, rejected, finding("f-3", Severity::Minor, None)]));
        assert!(d.comments[0].body.starts_with("**CRITICAL**: title f-1\n\n_OWASP A05:2025 Injection · CWE-89_\n\nwhy"), "{}", d.comments[0].body);
        assert!(!d.comments[1].body.contains("OWASP"));
        // Only the findings not rejected are counted.
        assert!(d.body.contains("\nSecurity findings by OWASP category:\n\n- A05:2025 Injection: 1\n") && !d.body.contains("A01"), "{}", d.body);
        // A stored tag that is not a valid id is not posted.
        let mut forged = finding("f-4", Severity::Major, None);
        forged.owasp = Some("A05:2025 @everyone".into());
        forged.cwe = Some("CWE-1 [x](http://e)".into());
        let d = draft(&review(vec![forged]));
        assert!(!d.comments[0].body.contains("everyone") && !d.comments[0].body.contains("CWE") && !d.body.contains("OWASP"), "{}", d.comments[0].body);
        assert!(!draft(&review(vec![finding("f-3", Severity::Minor, None)])).body.contains("OWASP"));
    }

    #[test]
    fn a_security_finding_held_back_is_counted_and_said_to_be() {
        let tagged = |id: &str, severity| Finding { owasp: Some("A05:2025".into()), ..finding(id, severity, None) };
        let mut r = review(vec![tagged("f-1", Severity::Major), tagged("f-2", Severity::Minor)]);
        held(&mut r, Severity::Major);
        let d = draft(&r);
        assert!(d.body.contains("\nSecurity findings by OWASP category, those held back included:\n\n- A05:2025 Injection: 2\n") && d.comments.len() == 1, "{}", d.body);
        // Nothing else to post: still said.
        r = review(vec![tagged("f-2", Severity::Minor)]);
        held(&mut r, Severity::Major);
        assert!(draft(&r).body.contains("those held back included:\n\n- A05:2025 Injection: 1\n"));
        // Also in a follow-up's short form.
        r.follow_up = Some(follow_up(&[]));
        assert!(draft(&r).body.contains("those held back included:\n\n- A05:2025 Injection: 1\n") && !draft(&r).body.contains("Guidelines:"));
        r.follow_up = None;
        // Once posted by hand it is a finding like any other.
        r.held_back[0].posted_by_hand = true;
        assert!(draft(&r).body.contains("by OWASP category:\n\n- A05:2025 Injection: 1\n"));
    }

    #[test]
    fn whatever_the_rules_a_match_is_held_back_as_dismissed_unless_critical() {
        use crate::shared::learnings::{LearningMatch, LearningsApplied};
        for severity in Severity::ALL {
            for minimum in Severity::ALL {
                let mut r = review(vec![finding("f-1", severity, None)]);
                r.learnings = Some(LearningsApplied { known: 1, matches: vec![LearningMatch { finding_id: "f-1".into(), learning: "l".into(), chance: Some(0.9), compared: 1 }], ..Default::default() });
                held(&mut r, minimum);
                // What the page, the learnings' counts and the insights rely on.
                let dismissed = severity != Severity::Critical;
                assert_eq!((r.dismissed("f-1"), r.held_back.len(), r.learnings_line().is_none()), (dismissed, usize::from(dismissed), dismissed));
            }
        }
    }

    fn held(r: &mut Review, minimum: Severity) {
        r.rules = Some(ReviewRules { min_severity: Some(minimum), ..ReviewRules::default() });
        r.held_back = hold_back(&r.findings, r.follow_up.as_ref(), r.rules.as_ref(), r.learnings.as_ref());
    }

    #[test]
    fn findings_below_the_minimum_are_held_back_and_the_summary_says_how_many_and_why() {
        let mut secret = finding("f-4", Severity::Minor, None);
        secret.source = "scan-secrets".into();
        let mut package = finding("f-5", Severity::Trivial, None);
        package.source = "scan-dependencies".into();
        let mut r = review(vec![finding("f-1", Severity::Minor, Some(Verdict::Confirmed)), finding("f-2", Severity::Major, None), finding("f-3", Severity::Info, Some(Verdict::Rejected)), secret, package, finding("f-6", Severity::Trivial, None)]);
        // No rule, or the default ones: everything is posted, as before.
        let plain = draft(&r);
        assert!(hold_back(&r.findings, None, None, None).is_empty() && hold_back(&r.findings, None, Some(&ReviewRules::default()), None).is_empty());
        assert!(plain.held_back.is_empty() && plain.comments.len() == 5 && !plain.body.contains("eld back"));
        held(&mut r, Severity::Major);
        let d = draft(&r);
        // At the minimum is posted; a secret and a vulnerability always are; the rejected one is not "held back".
        let ids = |c: &[DraftComment]| c.iter().map(|c| c.finding_id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&d.comments), ["f-2", "f-4", "f-5"]);
        assert_eq!(d.held_back.iter().map(|h| h.comment.finding_id.as_str()).collect::<Vec<_>>(), ["f-1", "f-6"]);
        assert_eq!(d.held_back[0].why, "below this repository's minimum severity to post, major");
        assert!(d.held_back[0].comment.body.starts_with("**MINOR**: title f-1"));
        assert!(d.body.contains("\nFindings: 1 major, 1 minor, 1 trivial (3 comments on the lines below).\n"), "{}", d.body);
        assert!(d.body.contains("\nHeld back, not posted here: 2 findings (1 minor, 1 trivial below this repository's minimum severity to post, major). The review itself lists them.\n"), "{}", d.body);
        assert!(!d.body.contains("title f-1") && d.body.contains("title f-3"));
        // Everything held back: never "Findings: none".
        let mut r = review(vec![finding("f-1", Severity::Minor, None)]);
        held(&mut r, Severity::Critical);
        let d = draft(&r);
        assert!(d.comments.is_empty() && !d.body.contains("Findings: none") && d.body.contains("Held back, not posted here: 1 finding (1 minor below") && d.body.contains("The review itself lists it."), "{}", d.body);
        // One a person posted by hand is a comment again.
        r.held_back[0].posted_by_hand = true;
        assert_eq!((ids(&draft(&r).comments), draft(&r).held_back.len()), (vec!["f-1".to_string()], 0));
        // Known to the API as finding_id, path, line, body, severity, reason, why.
        r.held_back[0].posted_by_hand = false;
        let json = serde_json::to_value(&draft(&r).held_back[0]).unwrap();
        assert_eq!((json["finding_id"].as_str(), json["severity"].as_str(), json["reason"]["kind"].as_str(), json["reason"]["minimum"].as_str()), (Some("f-1"), Some("minor"), Some("below_severity"), Some("critical")));
    }

    #[test]
    fn a_follow_up_holds_back_only_what_is_new_and_says_so_in_its_short_form() {
        let mut r = review(vec![finding("f-1", Severity::Minor, None), finding("f-2", Severity::Minor, None)]);
        r.follow_up = Some(follow_up(&["f-2"]));
        held(&mut r, Severity::Major);
        assert_eq!(r.held_back.iter().map(|h| h.finding_id.as_str()).collect::<Vec<_>>(), ["f-1"]);
        let d = draft(&r);
        assert!(d.comments.is_empty() && d.held_back.len() == 1);
        assert!(d.body.contains("1 new finding, 1 already reported") && d.body.contains("Held back, not posted here: 1 finding (1 minor") && !d.body.contains("Guidelines:"), "{}", d.body);
    }

    #[test]
    fn an_edited_summarys_count_is_made_true_and_its_other_words_are_kept() {
        let reason = HeldBack::BelowSeverity { minimum: Severity::Major };
        let one = [HeldComment { comment: DraftComment { finding_id: "f-1".into(), path: "a".into(), line: 1, body: "b".into(), fix: None }, severity: Severity::Minor, why: reason.why(), reason }];
        let line = held_back_line(&one);
        // The number changed, a list mark before and words after; the end cut off.
        assert_eq!(with_held_back("Hi.\n- Held back, not posted here: 9 findings (x). The review itself lists them. Ask me.\nBye.", &one), format!("Hi.\n- {line} Ask me.\nBye."));
        assert_eq!(with_held_back("Held back, not posted here: 0 findings", &one), line);
        // None held back any more: the sentence goes.
        assert_eq!(with_held_back(&format!("a\n{line}\nb"), &[]), "a\n\nb");
        // No count of ours: not touched, nor a mention inside a line.
        for own in ["Held back, not posted here: some.", "See \"Held back, not posted here: 2 findings\".", ""] {
            assert_eq!(with_held_back(own, &one), own);
        }
    }

    #[test]
    fn what_a_ceiling_left_out_is_said_at_the_top_and_listed() {
        use crate::shared::ceiling::{Cut, Limit, RankedFile};
        let left_out: Vec<RankedFile> = (0..25).map(|i| RankedFile { file: format!("docs/n{i:02}.md"), why: "documentation".into() }).collect();
        let taken = vec![RankedFile { file: "src/auth.rs".into(), why: "authentication".into() }];
        let mut r = Review { status: Status::Incomplete, cut: Some(Cut { limit: Limit::Usd(0.5), used: 0.41, estimated: 0, files: 26, reviewed: 1, taken, left_out, unchecked: 2 }), ..review(vec![]) };
        let body = draft(&r).body;
        assert!(body.contains("Reviewed 1 of 26 files: the ceiling of $0.50 was reached.") && body.contains("not a clean result"), "{body}");
        assert!(body.contains("Not reviewed: `docs/n00.md`, `docs/n01.md`, `docs/n02.md`, `docs/n03.md`, `docs/n04.md` and 20 more."), "{body}");
        assert!(body.contains("- `docs/n19.md`: left out by the ceiling (documentation)\n- and 5 more") && !body.contains("n20.md"), "{body}");
        assert!(body.contains("2 findings were not checked a second time"), "{body}");
        // Files an earlier review left out stay listed by a follow-up with nothing new.
        let cut = r.cut.take().unwrap();
        r.status = Status::Complete;
        r.follow_up = Some(serde_json::from_value(serde_json::json!({"since": "a", "head": "b", "already_reported": [], "lines_changed": [], "earlier": 0, "not_reviewed": cut.left_out})).unwrap());
        let body = draft(&r).body;
        assert!(body.contains("25 files of this pull request are still not reviewed") && body.contains("- `docs/n19.md`") && !body.contains("no problems found"), "{body}");
    }

    #[test]
    fn a_confirmed_findings_exact_fix_is_a_block_nothing_in_it_can_leave() {
        use crate::shared::exact_fix::FindingFix;
        let l = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let nasty = l(&["  const s = `a ```` b`; // @ann #12", "```", "[x](https://evil.test) <img src=x>", ""]);
        let with = |f: Finding, after: &[String]| {
            let mut r = review(vec![f.clone()]);
            r.exact_fixes = vec![FindingFix { finding_id: f.id.clone(), outcome: Ok(ExactFix { first: 3, last: 4, before: l(&["a", "b"]), after: after.to_vec() }) }];
            draft(&r).comments.remove(0)
        };
        let f = Finding { suggestion: Some(text_of(&nasty)), ..finding("f-1", Severity::Major, Some(Verdict::Confirmed)) };
        let c = with(f.clone(), &nasty);
        let fix = c.fix.clone().unwrap();
        assert_eq!((fix.first, fix.last, lines_of(&fix.text)), (3, 4, nasty.clone()));
        assert!(!c.body.contains("Suggested fix"), "said once: {}", c.body);
        let sent = c.with_block(&fix);
        assert!(sent.ends_with(&format!("One-click fix for lines 3 to 4. Read it before you commit it:\n\n`````suggestion\n{}\n`````", nasty.join("\n"))), "{sent}");
        // In words it is what it was before there were blocks.
        assert!(c.in_prose().fix.is_none() && c.in_prose().body.ends_with(&suggested(&f).unwrap()), "{}", c.in_prose().body);
        // A finding without words of its own: the block's text is the words.
        for none in [None, Some("  ".to_string())] {
            for (after, says) in [(l(&["one();"]), "Suggested fix for lines 3 to 4:\n\n```\none();\n```"), (l(&[]), "Suggested fix: delete lines 3 to 4."), (l(&[""]), "Suggested fix: leave lines 3 to 4 empty.")] {
                let c = with(Finding { suggestion: none.clone(), ..f.clone() }, &after);
                assert!(!c.body.contains("Suggested fix") && c.in_prose().body.ends_with(says), "{}", c.in_prose().body);
            }
        }
        // Words that say more than the block stay beside it.
        let c = with(Finding { suggestion: Some("Escape it, here and in the export.".into()), ..f.clone() }, &nasty);
        assert!(c.body.contains("here and in the export") && c.fix.as_ref().unwrap().prose.is_empty() && c.in_prose().body == c.body);
        // Deleted lines are an empty block, one empty line is one line.
        assert_eq!((suggestion_block(&[]), suggestion_block(&l(&[""]))), ("```suggestion\n```".into(), "```suggestion\n\n```".into()));
        // A person's open fence cannot swallow the block.
        let open = DraftComment { body: "See:\n```\nx".into(), ..with(f.clone(), &nasty) };
        assert!(open.with_block(&fix).starts_with("See:\n```\nx\n```\n\nOne-click"));
        // Not confirmed, or not checked: in words, as before.
        for verdict in [Some(Verdict::Unsure), Some(Verdict::NotChecked), None] {
            let c = with(Finding { check: verdict.and_then(|v| finding("f-1", Severity::Major, Some(v)).check), ..f.clone() }, &nasty);
            assert!(c.fix.is_none() && c.body.contains("Suggested fix:"), "{verdict:?}");
        }
    }

    #[test]
    fn a_block_a_model_writes_in_its_prose_is_never_one_applied_with_a_click() {
        for fence in ["```suggestion", "~~~ Suggestion", "````suggestion:-0+1", "```suggestion\r"] {
            let end = fence.trim_end().split(|c: char| c != '`' && c != '~').next().unwrap();
            for said in [neutralise(&format!("Do this:\n{fence}\nevil();\n{end}")), neutralise_block(&format!("{fence}\nevil();\n{end}"))] {
                assert!(!said.to_lowercase().contains("suggestion") && said.contains(&format!("{end}\nevil();\n{end}")), "{said}");
            }
        }
        // Where it is no fence of ours to trust, it opens nothing.
        for text in ["> ```suggestion\n> evil();\n> ```", "- ```suggestion\n  evil();\n  ```", "  ```suggestion\nevil();\n  ```"] {
            assert!(!neutralise(text).contains("```"), "{}", neutralise(text));
        }
        assert_eq!(neutralise("a\n```rust\nlet a = 1;\n```"), "a\n```rust\nlet a = 1;\n```");
    }
}
