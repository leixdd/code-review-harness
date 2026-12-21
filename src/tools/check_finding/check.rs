use super::instructions::{DECLARATION, SYSTEM, TASK};
use crate::platform::prompts::{fill, Prompts};
use crate::platform::provider::{complete_parsed, json_object, ChatModel};
use crate::platform::usage::ChatUsage;
use crate::shared::types::{render_hunks, Check, DiffFile, Finding, Hunk, Verdict};
use anyhow::{bail, Result};

/// Checks asked at once.
pub const AT_ONCE: usize = 4;

const REPLY_FORMAT: &str = r#"Reply with one JSON object and nothing else, in this shape:
{"verdict": "confirmed" | "rejected" | "unsure", "confidence": <how sure you are of that verdict, from 0 to 1>, "reason": "<why, in 1 to 3 sentences>"}"#;

/// The system and user messages for one finding, exactly as sent: the
/// finding in words, and the hunk it points at (of whichever part of the
/// file shows the line).
pub fn request(prompts: &Prompts, finding: &Finding, files: &[DiffFile]) -> Option<(String, String)> {
    let (file, hunk): (&DiffFile, &Hunk) = files.iter().filter(|f| f.path == finding.file).find_map(|f| f.hunk_at(finding.line).map(|h| (f, h)))?;
    let said = format!(
        "File: {}\nLine: {}\nSeverity: {}\nTitle: {}\nComment: {}",
        finding.file,
        finding.line,
        finding.severity.name(),
        finding.title,
        finding.comment
    );
    let diff = render_hunks(&file.path, file.status, &[hunk]);
    let task = fill(prompts.text(&DECLARATION, &TASK), &[("finding", &said), ("diff", diff.trim_end())]);
    Some((prompts.text(&DECLARATION, &SYSTEM).to_string(), format!("{task}\n\n{REPLY_FORMAT}")))
}

fn parse(reply: &str) -> Result<Check> {
    let v = json_object(reply)?;
    let verdict = match v["verdict"].as_str().map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("confirmed") => Verdict::Confirmed,
        Some("rejected") => Verdict::Rejected,
        Some("unsure") => Verdict::Unsure,
        other => bail!("the reply's verdict is {other:?}, not one of the three"),
    };
    let confidence = v["confidence"].as_f64().filter(|c| (0.0..=1.0).contains(c));
    let reason: String = v["reason"].as_str().unwrap_or("").trim().chars().filter(|c| !c.is_control()).take(1_000).collect();
    Ok(Check { verdict, confidence, reason })
}

fn check_one(llm: &dyn ChatModel, prompts: &Prompts, finding: &Finding, files: &[DiffFile], usage: &mut ChatUsage) -> Check {
    let not_checked = |why: String| Check { verdict: Verdict::NotChecked, confidence: None, reason: why };
    let Some((system, user)) = request(prompts, finding, files) else {
        return not_checked("The line this finding points at is not in the diff parts that were reviewed.".into());
    };
    match complete_parsed(llm, &system, &user, "check", parse, usage) {
        Ok(check) => check,
        Err(e) => not_checked(format!("The check could not be made: {e}")),
    }
}

/// Checks every finding of `source` that has no check yet, `AT_ONCE` at a
/// time, and sets its `check`. `on_done` is told after each one.
pub fn check_all(
    llm: &dyn ChatModel,
    prompts: &Prompts,
    findings: &mut [Finding],
    files: &[DiffFile],
    source: &str,
    usage: &mut ChatUsage,
    on_done: &(dyn Fn(usize, usize) + Sync),
) {
    let todo: Vec<&mut Finding> = findings.iter_mut().filter(|f| f.source == source && f.check.is_none()).collect();
    let total = todo.len();
    let mut done = 0;
    let mut todo = todo;
    for group in todo.chunks_mut(AT_ONCE) {
        let results: Vec<(Check, ChatUsage)> = std::thread::scope(|s| {
            let handles: Vec<_> = group
                .iter()
                .map(|f| {
                    let finding: &Finding = f;
                    s.spawn(move || {
                        let mut used = ChatUsage::default();
                        let check = check_one(llm, prompts, finding, files, &mut used);
                        (check, used)
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().expect("a check thread panicked")).collect()
        });
        for (finding, (check, used)) in group.iter_mut().zip(results) {
            finding.check = Some(check);
            usage.add(&used);
            done += 1;
            on_done(done, total);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::provider::ChatReply;
    use crate::shared::types::{DiffLine, FileStatus, LineKind, Severity};
    use std::sync::Mutex;

    fn files() -> Vec<DiffFile> {
        let hunk = |start: u32| Hunk {
            old_start: start,
            new_start: start,
            header: format!("fn at_{start}"),
            lines: (start..start + 3).map(|n| DiffLine { kind: LineKind::Added, old: None, new: Some(n), text: format!("code {n}") }).collect(),
        };
        vec![DiffFile { path: "a.rs".into(), old_path: None, status: FileStatus::Modified, binary: false, hunks: vec![hunk(10), hunk(50)] }]
    }

    fn finding(id: &str, line: u32, source: &str) -> Finding {
        Finding { id: id.into(), file: "a.rs".into(), line, severity: Severity::Major, title: "T".into(), comment: "C".into(), suggestion: None, source: source.into(), check: None, owasp: None, cwe: None }
    }

    struct Echo(Mutex<Vec<String>>);
    impl ChatModel for Echo {
        fn complete_json(&self, _: &str, user: &str) -> Result<ChatReply> {
            self.0.lock().unwrap().push(user.to_string());
            let content = if user.contains("Line: 51") { "not json".to_string() } else { r#"{"verdict": "Rejected", "confidence": 0.9, "reason": "handled above"}"#.to_string() };
            Ok(ChatReply { content: Some(content), usage: None, cost_usd: None })
        }
    }

    #[test]
    fn only_the_hunk_the_finding_points_at_is_shown() {
        let prompts = Prompts::built_in(&[&DECLARATION]);
        let (_, user) = request(&prompts, &finding("f-1", 51, "review-changes"), &files()).unwrap();
        assert!(user.contains("code 51") && !user.contains("code 11"));
        assert!(user.contains("Severity: major"));
        assert!(request(&prompts, &finding("f-1", 99, "review-changes"), &files()).is_none());
    }

    #[test]
    fn checks_label_and_never_remove_and_a_failed_check_is_not_checked() {
        let prompts = Prompts::built_in(&[&DECLARATION]);
        let llm = Echo(Mutex::new(Vec::new()));
        let mut findings = vec![finding("f-1", 11, "review-changes"), finding("f-2", 51, "review-changes"), finding("f-3", 12, "scan-secrets"), finding("f-4", 99, "review-changes")];
        let mut usage = ChatUsage::default();
        let seen = Mutex::new(Vec::new());
        check_all(&llm, &prompts, &mut findings, &files(), "review-changes", &mut usage, &|d, t| seen.lock().unwrap().push((d, t)));
        assert_eq!(findings.len(), 4);
        let verdicts: Vec<Option<Verdict>> = findings.iter().map(|f| f.check.as_ref().map(|c| c.verdict)).collect();
        assert_eq!(verdicts, [Some(Verdict::Rejected), Some(Verdict::NotChecked), None, Some(Verdict::NotChecked)]);
        assert_eq!(findings[0].check.as_ref().unwrap().confidence, Some(0.9));
        // One call for f-1, three attempts for f-2, none for the others.
        assert_eq!(usage.calls, 4);
        assert_eq!(*seen.lock().unwrap(), [(1, 3), (2, 3), (3, 3)]);
    }
}
