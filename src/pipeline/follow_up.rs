//! A follow-up review of a pull request: the commits since an earlier
//! review (or the whole pull request when its history was rewritten), its
//! findings matched against the earlier ones (`match_findings`), and what
//! the new commits changed of the earlier findings' lines. The run calls
//! `Pending::new` when it fetches, `Pending::keep` once the diff is parsed,
//! and `Pending::finish` when the review is put together.

use crate::shared::ceiling::RankedFile;
use crate::shared::types::{DiffFile, EarlierFinding, FileStatus, Finding, FollowUp, Severity, LinesChanged, SameAs, Since, StillOpen};
use crate::tools::fetch_pull_request::Covered;
use crate::tools::match_findings::{self, Changes, Matched};

/// What a follow-up needs between fetching and reporting.
#[derive(Debug)]
pub(crate) struct Pending {
    since: Since,
    head: String,
    /// Why the whole pull request was reviewed instead, if it was.
    whole: Option<String>,
    /// The diff between the two heads, parsed and redacted (redaction keeps
    /// every line where it is).
    files: Vec<DiffFile>,
}

impl Pending {
    /// For a pull request fetched with an earlier head (`since`); `None`
    /// for a first review.
    pub(crate) fn new(since: Option<&Since>, covered: &Covered, head: &str) -> Option<Pending> {
        let since = since?.clone();
        // The files left out at this same head: there is nothing in between.
        // At another head they are not that any more (the run refuses it
        // before; here it is never taken for the same).
        if since.rest.is_some() && since.head == head {
            return Some(Pending { since, head: head.to_string(), whole: None, files: Vec::new() });
        }
        let whole = match covered {
            Covered::WholeInstead { why, .. } => Some(why.clone()),
            Covered::Whole => Some("the earlier head was not compared".to_string()),
            Covered::Since(_) => None,
        };
        Some(Pending { since, head: head.to_string(), whole, files: Vec::new() })
    }

    /// The earlier head, when only the commits since it are reviewed.
    pub(crate) fn since(&self) -> Option<&str> {
        self.whole.is_none().then_some(self.since.head.as_str())
    }

    /// Keeps the parsed diff between the heads (not when the whole pull
    /// request was reviewed: its lines say nothing about the earlier head).
    pub(crate) fn keep(&mut self, files: &[DiffFile]) {
        if self.whole.is_none() && self.rest().is_none() {
            self.files = files.to_vec();
        }
    }

    /// The files to review when only those an earlier review left out are.
    pub(crate) fn rest(&self) -> Option<&[String]> {
        self.since.rest.as_ref().filter(|_| self.since.head == self.head).map(|r| r.files.as_slice())
    }

    /// The files the earlier findings are about.
    pub(crate) fn found_in(&self) -> impl Iterator<Item = &str> {
        self.since.earlier.iter().chain(&self.since.unposted).map(|e| e.finding.file.as_str())
    }

    /// The files a ceiling left out earlier that this review did not cover
    /// either: under the name they have now, without those deleted since. A
    /// file whose new lines were reviewed is still one: the rest of its
    /// change was not.
    fn still_left(&self) -> Vec<RankedFile> {
        if self.whole.is_some() || self.rest().is_some() {
            return Vec::new();
        }
        // The file it was: the change that moved it away goes before another
        // that has its old name now.
        let of = |f: &RankedFile| self.files.iter().find(|c| c.old_path.as_ref() == Some(&f.file)).or_else(|| self.files.iter().find(|c| c.path == f.file));
        let now = |f: &RankedFile| match of(f) {
            Some(c) if c.status == FileStatus::Deleted => None,
            Some(c) => Some(RankedFile { file: c.path.clone(), why: f.why.clone() }),
            None => Some(f.clone()),
        };
        self.since.left_out.iter().filter_map(now).collect()
    }

    /// The follow-up's record: which findings were reported before, which
    /// earlier lines the new commits changed, and the earlier findings not
    /// found again, moved to the new head, for the next follow-up.
    pub(crate) fn finish(self, findings: &[Finding]) -> FollowUp {
        let earlier: Vec<Finding> = self.since.earlier.iter().map(|e| e.finding.clone()).collect();
        let changes = if self.whole.is_some() { Changes::Unknown } else { Changes::Diff(&self.files) };
        let m = match_findings::match_findings(findings, &earlier, changes);
        let already_reported = m
            .same
            .iter()
            .map(|&(i, j)| SameAs { finding_id: findings[i].id.clone(), review_id: self.since.earlier[j].review_id.clone(), earlier_id: earlier[j].id.clone(), lines_changed: self.whole.is_some() || m.moved[j].changed })
            .collect();
        let lines_changed = m.lines_changed.iter().map(|&j| LinesChanged { review_id: self.since.earlier[j].review_id.clone(), finding: earlier[j].clone() }).collect();
        // Carried: an earlier finding not found again whose line the new
        // commits left as it was (it may be outside what this review was
        // shown). Not one whose line changed ("addressed?"), and nothing
        // after a whole review, which saw every line: what it did not find
        // again is not kept, so a problem that comes back is new.
        let carried = if self.whole.is_some() {
            Vec::new()
        } else {
            self.since
                .earlier
                .iter()
                .zip(&m.moved)
                .enumerate()
                .filter(|(j, (_, moved))| !moved.changed && !m.same.iter().any(|&(_, b)| b == *j))
                .filter_map(|(_, (e, moved))| {
                    let path = moved.path.clone()?;
                    Some(EarlierFinding { review_id: e.review_id.clone(), finding: Finding { file: path, line: moved.line, ..e.finding.clone() } })
                })
                .collect()
        };
        // For the merge check: what the lists above lose. Nothing after a
        // whole review, whose own judgement of every line stands.
        let (still_open, unposted_changed) = if self.whole.is_some() { (Vec::new(), Vec::new()) } else { still_open(findings, &self.since, &m, changes) };
        let earlier_incomplete = self.since.incomplete && self.whole.is_none();
        let not_reviewed = self.still_left();
        FollowUp { not_reviewed, rest: self.since.rest, since: self.since.head, head: self.head, whole: self.whole, already_reported, lines_changed, earlier: earlier.len() as u32, carried, still_open, unposted_changed, earlier_incomplete }
    }
}

/// The earlier findings that still stand though the follow-up's findings,
/// `already_reported` and `carried` do not show it (`StillOpen`), and the
/// severities of those never posted whose lines changed. A finding found
/// again is taken at this review's judgement only when its line changed or
/// it is judged no less serious.
fn still_open(findings: &[Finding], since: &Since, reported: &Matched, changes: Changes) -> (Vec<StillOpen>, Vec<Severity>) {
    let mut open = Vec::new();
    let mut changed = Vec::new();
    let less = |now: &Finding, before: &Finding| now.rejected() || now.severity > before.severity;
    let again = |e: &EarlierFinding, now: &Finding, unposted| StillOpen {
        review_id: e.review_id.clone(),
        // The most serious severity is the smallest: the graver stands.
        finding: Finding { file: now.file.clone(), line: now.line, severity: now.severity.min(e.finding.severity), ..e.finding.clone() },
        unposted,
        same_as: Some(now.id.clone()),
    };
    for &(i, j) in &reported.same {
        let e = &since.earlier[j];
        if !reported.moved[j].changed && less(&findings[i], &e.finding) {
            open.push(again(e, &findings[i], false));
        }
    }
    let unposted: Vec<Finding> = since.unposted.iter().map(|e| e.finding.clone()).collect();
    let m = match_findings::match_findings(findings, &unposted, changes);
    for (j, (e, moved)) in since.unposted.iter().zip(&m.moved).enumerate() {
        match (m.same.iter().find(|&&(_, b)| b == j), &moved.path) {
            (Some(&(i, _)), _) if !moved.changed && less(&findings[i], &e.finding) => open.push(again(e, &findings[i], true)),
            // Among this review's findings, as it judges it.
            (Some(_), _) => {}
            (None, Some(path)) if !moved.changed => {
                open.push(StillOpen { review_id: e.review_id.clone(), finding: Finding { file: path.clone(), line: moved.line, ..e.finding.clone() }, unposted: true, same_as: None })
            }
            (None, _) => changed.push(e.finding.severity),
        }
    }
    (open, changed)
}

#[cfg(test)]
mod tests {
    use crate::pipeline::{draft, run_with_host, ClassifierConfig, Config, ContextSetting, Request, Source};
    use crate::platform::provider::{ChatModel, ChatReply, CliSettings, Provider};
    use crate::platform::usage::TokenUsage;
    use crate::shared::github::GitHost;
    use crate::shared::types::{Comparison, EarlierFinding, Finding, PostedReview, PullRequest, RepoInfo, ReviewPost, Severity, Since, Status};
    use anyhow::Result;
    use std::sync::Mutex;

    /// The whole pull request: the page as it is at `head2`.
    const WHOLE: &str = "diff --git a/app/page.tsx b/app/page.tsx\nnew file mode 100644\n--- /dev/null\n+++ b/app/page.tsx\n@@ -0,0 +1,5 @@\n+// header\n+export default function Page() {\n+  return <div dangerouslySetInnerHTML={{__html: q}} />;\n+}\n+const debug = true;\n";
    /// The commits since `head1`: a line put above, one added below.
    const RANGE: &str = "diff --git a/app/page.tsx b/app/page.tsx\n--- a/app/page.tsx\n+++ b/app/page.tsx\n@@ -1,3 +1,5 @@\n+// header\n export default function Page() {\n   return <div dangerouslySetInnerHTML={{__html: q}} />;\n }\n+const debug = true;\n";

    /// A pull request at `head2`; `head1` is an ancestor, `gone` is not.
    struct Host {
        compared: Mutex<Vec<String>>,
    }
    impl GitHost for Host {
        fn repository(&self, _: &str) -> Result<RepoInfo> {
            unreachable!()
        }
        fn open_pulls(&self, _: &str) -> Result<Vec<PullRequest>> {
            unreachable!()
        }
        fn pull(&self, _: &str, number: u64) -> Result<PullRequest> {
            let now = chrono::Utc::now();
            Ok(PullRequest { number, title: "Page".into(), author: "ann".into(), author_is_bot: false, draft: false, head_sha: HEAD2.into(), base_ref: "main".into(), head_ref: "f".into(), html_url: "u".into(), created_at: now, updated_at: now })
        }
        fn pull_diff(&self, _: &str, _: u64) -> Result<String> {
            Ok(WHOLE.into())
        }
        fn file_at(&self, _: &str, _: &str, _: &str) -> Result<Option<String>> {
            Ok(None)
        }
        fn post_review(&self, _: &str, _: u64, _: &ReviewPost) -> Result<PostedReview> {
            unreachable!()
        }
        fn compare(&self, _: &str, base: &str, head: &str) -> Result<Comparison> {
            self.compared.lock().unwrap().push(format!("{base}...{head}"));
            Ok(match base {
                HEAD1 => Comparison { status: "ahead".into(), diff: RANGE.into() },
                _ => Comparison { status: "diverged".into(), diff: String::new() },
            })
        }
        fn merge_base(&self, _: &str, _: &str, _: &str) -> Result<String> {
            Ok("base0".into())
        }
    }

    const HEAD1: &str = "1111111111111111111111111111111111111111";
    const HEAD2: &str = "2222222222222222222222222222222222222222";
    const GONE: &str = "9999999999999999999999999999999999999999";

    /// Finds the XSS on line 3 and the debug flag on line 5; records what
    /// it was shown.
    struct Model(Mutex<Vec<String>>);
    impl ChatModel for Model {
        fn complete_json(&self, _: &str, user: &str) -> Result<ChatReply> {
            self.0.lock().unwrap().push(user.to_string());
            let content = r#"{"findings": [
                {"file": "app/page.tsx", "line": 3, "severity": "critical", "title": "XSS through raw HTML", "comment": "q is raw HTML.", "suggestion": null},
                {"file": "app/page.tsx", "line": 5, "severity": "minor", "title": "Debug flag left on", "comment": "Remove it.", "suggestion": null}]}"#;
            Ok(ChatReply { content: Some(content.into()), usage: Some(TokenUsage { prompt_tokens: 10, completion_tokens: 10 }), cost_usd: None })
        }
    }

    fn config() -> Config {
        Config { provider: Provider::Api, cli: CliSettings::default(), llm_url: String::new(), api_key: String::new(), model: "test".into(), input_price: 1.0, output_price: 2.0, prompts_dir: "/nonexistent/prompts".into(), batch_chars: 24_000, github_api_url: "http://127.0.0.1:9".into(), github_token: None, classifier: ClassifierConfig::default(), vuln_sources: vec![], osv_url: "http://127.0.0.1:9".into(), kev_url: "http://127.0.0.1:9".into(), vuln_sources_unreadable: None, check_lines: None, context: ContextSetting { on: false, ..ContextSetting::default() }, guidelines: None, learnings: None, rules: None, summary: false, ceiling: Default::default(), jobs: Default::default() }
    }

    fn earlier(id: &str, file: &str, line: u32, title: &str) -> EarlierFinding {
        let finding = Finding { id: id.into(), file: file.into(), line, severity: Severity::Critical, title: title.into(), comment: "c".into(), suggestion: None, source: "review-changes".into(), check: None, owasp: None, cwe: None };
        EarlierFinding { review_id: "r1".into(), finding }
    }

    fn request(head: &str) -> Request {
        let since = Since { head: head.into(), earlier: vec![earlier("f-7", "app/page.tsx", 2, "XSS via raw HTML"), earlier("f-8", "app/other.ts", 9, "Unused import")], ..Since::default() };
        Request { source: Source::Pull { repo: "ann/shop".into(), number: 12, since: Some(since) }, guidelines: None, checks: false }
    }

    #[test]
    fn a_follow_up_reviews_only_the_new_commits_and_posts_only_what_is_new() {
        let host = Host { compared: Mutex::new(Vec::new()) };
        let model = Model(Mutex::new(Vec::new()));
        let r = run_with_host(&request(HEAD1), &config(), &model, &host, &mut |_| {}, &|_| {}).unwrap();
        assert_eq!(*host.compared.lock().unwrap(), [format!("{HEAD1}...{HEAD2}")]);
        // The model was shown the range, not the whole file as added.
        let shown = model.0.lock().unwrap().join("\n");
        assert!(shown.contains("+     1 | // header") && shown.contains("      3 |   return"), "{shown}");
        assert_eq!(r.review.scope, "pull request #12 of ann/shop: Page (the commits 1111111..2222222)");
        let u = r.review.follow_up.clone().unwrap();
        assert_eq!((u.since.as_str(), u.head.as_str(), u.whole.as_deref(), u.earlier), (HEAD1, HEAD2, None, 2));
        // The XSS moved from line 2 to 3: reported before. The flag is new.
        assert_eq!(u.already_reported.len(), 1);
        let same = &u.already_reported[0];
        assert_eq!((same.finding_id.as_str(), same.review_id.as_str(), same.earlier_id.as_str()), ("f-1", "r1", "f-7"));
        assert!(u.lines_changed.is_empty());
        // The earlier finding not found again is carried, where it is now.
        assert_eq!(u.carried.iter().map(|c| (c.finding.id.as_str(), c.finding.file.as_str(), c.finding.line)).collect::<Vec<_>>(), [("f-8", "app/other.ts", 9)]);
        let d = draft(&r.review);
        assert_eq!(d.comments.iter().map(|c| c.line).collect::<Vec<_>>(), [5]);
        assert!(d.body.contains("1 new finding, 1 already reported (not repeated)"), "{}", d.body);
        assert_eq!(r.review.status, Status::Complete);
    }

    #[test]
    fn an_earlier_finding_whose_line_changed_is_said_and_not_carried() {
        use crate::shared::types::{DiffFile, DiffLine, FileStatus, Hunk, LineKind};
        let line = |kind, old: Option<u32>, new: Option<u32>| DiffLine { kind, old, new, text: "x".into() };
        let hunk = Hunk { old_start: 1, new_start: 1, header: String::new(), lines: vec![line(LineKind::Context, Some(1), Some(1)), line(LineKind::Removed, Some(2), None), line(LineKind::Added, None, Some(2))] };
        let files = vec![DiffFile { path: "app/page.tsx".into(), old_path: None, status: FileStatus::Modified, binary: false, hunks: vec![hunk] }];
        let since = Since { head: HEAD1.into(), earlier: vec![earlier("f-3", "app/page.tsx", 2, "XSS via raw HTML"), earlier("f-4", "app/page.tsx", 9, "Slow loop")], ..Since::default() };
        let u = super::Pending { since, head: HEAD2.into(), whole: None, files }.finish(&[]);
        assert_eq!(u.lines_changed.iter().map(|c| c.finding.id.as_str()).collect::<Vec<_>>(), ["f-3"]);
        assert_eq!(u.carried.iter().map(|c| c.finding.id.as_str()).collect::<Vec<_>>(), ["f-4"]);
    }

    #[test]
    fn files_a_ceiling_left_out_stay_listed_until_reviewed_renamed_or_deleted() {
        use crate::shared::ceiling::RankedFile;
        use crate::shared::types::{DiffFile, FileStatus, Rest};
        use crate::tools::fetch_pull_request::Covered;
        let left = |f: &str| RankedFile { file: f.into(), why: "code".into() };
        let change = |old: Option<&str>, new: &str, status| DiffFile { path: new.into(), old_path: old.map(str::to_owned), status, binary: false, hunks: vec![] };
        let files = vec![change(Some("b.rs"), "moved/b.rs", FileStatus::Renamed), change(None, "c.rs", FileStatus::Deleted), change(None, "d.rs", FileStatus::Modified)];
        let since = Since { head: HEAD1.into(), left_out: ["a.rs", "b.rs", "c.rs", "d.rs"].map(left).to_vec(), ..Since::default() };
        let of = |since: &Since, whole: Option<&str>| super::Pending { since: since.clone(), head: HEAD2.into(), whole: whole.map(str::to_owned), files: files.clone() }.finish(&[]);
        // Untouched, renamed, deleted, and changed again (only its new lines were seen).
        let names: Vec<String> = of(&since, None).not_reviewed.into_iter().map(|f| f.file).collect();
        assert_eq!(names, ["a.rs", "moved/b.rs", "d.rs"]);
        // Its old name taken by a new file, listed first: it is where it moved to.
        let mut swapped = of(&Since { left_out: vec![left("b.rs")], ..since.clone() }, None);
        assert_eq!(swapped.not_reviewed.remove(0).file, "moved/b.rs");
        let taken = vec![change(None, "b.rs", FileStatus::Added), change(Some("b.rs"), "moved/b.rs", FileStatus::Renamed)];
        let p = super::Pending { since: since.clone(), head: HEAD2.into(), whole: None, files: taken };
        assert_eq!(p.finish(&[]).not_reviewed.iter().map(|f| f.file.as_str()).collect::<Vec<_>>(), ["a.rs", "moved/b.rs", "c.rs", "d.rs"]);
        // The whole pull request reviewed: its own ceiling says what is left.
        assert!(of(&since, Some("its history was rewritten")).not_reviewed.is_empty());
        // The rest, at the same head: those files are what it reviews.
        let rest = Since { rest: Some(Rest { files: vec!["a.rs".into()], before: 3 }), earlier: vec![earlier("f-1", "x.rs", 1, "t")], ..since };
        let mut p = super::Pending::new(Some(&rest), &Covered::Whole, HEAD1).unwrap();
        p.keep(&files);
        assert!(p.files.is_empty() && p.whole.is_none() && p.rest() == Some(["a.rs".to_string()].as_slice()));
        assert_eq!(p.found_in().collect::<Vec<_>>(), ["x.rs"]);
        let done = p.finish(&[]);
        assert!(done.not_reviewed.is_empty() && done.carried.len() == 1 && done.rest.is_some());
        // At another head it is no rest: nothing is taken for covered.
        let p = super::Pending::new(Some(&rest), &Covered::Whole, HEAD2).unwrap();
        assert!(p.rest().is_none() && p.whole.is_some());
    }

    /// The merge check on a follow-up: what the earlier review knew is kept
    /// unless its lines changed (a follow-up looks at the new commits only).
    #[test]
    fn what_still_stands_is_kept_for_the_merge_check_until_its_lines_change() {
        use crate::shared::types::{Check, CheckedBy, DiffFile, DiffLine, FileStatus, Hunk, LineKind, Verdict};
        let line = |kind, old: Option<u32>, new: Option<u32>| DiffLine { kind, old, new, text: "x".into() };
        // Line 1 put above; line 2 (old) replaced.
        let hunk = Hunk { old_start: 1, new_start: 1, header: String::new(), lines: vec![line(LineKind::Added, None, Some(1)), line(LineKind::Context, Some(1), Some(2)), line(LineKind::Removed, Some(2), None), line(LineKind::Added, None, Some(3))] };
        let files = vec![DiffFile { path: "app/page.tsx".into(), old_path: None, status: FileStatus::Modified, binary: false, hunks: vec![hunk] }];
        let since = Since {
            head: HEAD1.into(),
            earlier: vec![earlier("f-1", "app/page.tsx", 40, "SQL injection in the search query"), earlier("f-2", "app/page.tsx", 60, "Eval of user input")],
            unposted: vec![earlier("f-3", "app/page.tsx", 2, "Debug flag left on"), earlier("f-4", "app/page.tsx", 90, "Unused import")],
            incomplete: true,
            ..Since::default()
        };
        let now = |id: &str, line: u32, title: &str, severity, verdict| {
            let mut f = Finding { id: id.into(), severity, line, ..earlier("x", "app/page.tsx", line, title).finding };
            f.check = Some(Check { verdict, confidence: None, reason: String::new(), probability: None, by: CheckedBy::Chat });
            f
        };
        // f-1 found again as minor, f-2 found again and doubted.
        let found = [now("n-1", 41, "SQL injection in the search query", Severity::Minor, Verdict::Confirmed), now("n-2", 61, "Eval of user input", Severity::Critical, Verdict::Rejected)];
        let pending = |since: &Since, whole: Option<String>| super::Pending { since: since.clone(), head: HEAD2.into(), whole, files: files.clone() };
        let u = pending(&since, None).finish(&found);
        let got: Vec<(&str, u32, bool, Option<&str>)> = u.still_open.iter().map(|o| (o.finding.id.as_str(), o.finding.line, o.unposted, o.same_as.as_deref())).collect();
        assert_eq!(got, [("f-1", 41, false, Some("n-1")), ("f-2", 61, false, Some("n-2")), ("f-4", 91, true, None)]);
        assert!(u.still_open.iter().all(|o| o.finding.severity == Severity::Critical));
        // Doubted but graded graver than before: the graver severity stands
        // (and not doubted, it is this review's own finding).
        for (verdict, open) in [(Verdict::Rejected, 1), (Verdict::Confirmed, 0)] {
            let mut lower = since.clone();
            lower.earlier[0].finding.severity = Severity::Major;
            let f = [now("n-1", 41, "SQL injection in the search query", Severity::Critical, verdict)];
            let u = pending(&lower, None).finish(&f);
            let same: Vec<Severity> = u.still_open.iter().filter(|o| o.same_as.is_some()).map(|o| o.finding.severity).collect();
            assert_eq!(same, vec![Severity::Critical; open]);
        }
        // The one never posted whose line changed is gone, and said.
        assert_eq!((u.unposted_changed.as_slice(), u.earlier_incomplete), ([Severity::Critical].as_slice(), true));
        // It is never said to be reported before.
        assert_eq!((u.already_reported.len(), u.earlier), (2, 2));
        // A whole review looked at every line: its own judgement stands.
        let u = pending(&since, Some("its history was rewritten".into())).finish(&found);
        assert!(u.still_open.is_empty() && u.unposted_changed.is_empty() && !u.earlier_incomplete);
    }

    #[test]
    fn a_rewritten_history_is_reviewed_whole_and_says_so() {
        let host = Host { compared: Mutex::new(Vec::new()) };
        let model = Model(Mutex::new(Vec::new()));
        let r = run_with_host(&request(GONE), &config(), &model, &host, &mut |_| {}, &|_| {}).unwrap();
        let u = r.review.follow_up.clone().unwrap();
        assert!(u.whole.as_deref().is_some_and(|w| w.contains("history was rewritten")), "{u:?}");
        assert!(r.review.scope.ends_with("(the whole pull request again)"));
        // Lines not moved: the XSS on line 3 is near the earlier line 2 still.
        assert_eq!(u.already_reported.len(), 1);
        assert!(u.lines_changed.is_empty());
        // A whole review saw every line: nothing it did not find again is carried.
        assert!(u.carried.is_empty());
        assert!(draft(&r.review).body.contains("reviewed whole: its history was rewritten"));
        // A first review has no follow-up.
        let first = Request { source: Source::Pull { repo: "ann/shop".into(), number: 12, since: None }, guidelines: None, checks: false };
        assert!(run_with_host(&first, &config(), &model, &host, &mut |_| {}, &|_| {}).unwrap().review.follow_up.is_none());
    }
}
