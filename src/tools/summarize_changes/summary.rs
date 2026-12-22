use super::choose::Shown;
use super::instructions::{DECLARATION, SYSTEM, TASK};
use crate::platform::prompts::{fill, Prompts};
use crate::platform::provider::{complete_parsed_within, json_object, ChatModel, Stop};
use crate::platform::usage::ChatUsage;
use crate::shared::change_summary::{ChangeSummary, SummaryLine};
use crate::shared::unseen::cleared;
use anyhow::{bail, Result};

/// The longest overview, line and list kept; a reply is cut to them.
pub const MAX_OVERVIEW_CHARS: usize = 1_000;
pub const MAX_WHAT_CHARS: usize = 240;
pub const MAX_LINES: usize = 30;

/// The reply format: in code because the parser below depends on it.
/// {{lines}} is `MAX_LINES`.
const REPLY_FORMAT: &str = r#"Reply with one JSON object and nothing else, in this shape:
{"overview": "<two to four sentences: what the change does>", "files": [{"files": ["<path exactly as in the list of files>"], "what": "<one short line, at most 20 words: what was done there>"}]}
Give at most {{lines}} entries, each file in one entry only; group files changed for the same reason."#;

/// The system and user messages, exactly as sent.
pub fn request(prompts: &Prompts, shown: &Shown) -> (String, String) {
    let task = fill(prompts.text(&DECLARATION, &TASK), &[("files", &shown.list), ("diff", &shown.diff)]);
    (prompts.text(&DECLARATION, &SYSTEM).to_string(), format!("{task}\n\n{}", REPLY_FORMAT.replace("{{lines}}", &MAX_LINES.to_string())))
}

/// One line of at most `max` characters, control characters dropped, with
/// a mark when it was cut.
fn one_line(v: &serde_json::Value, max: usize) -> String {
    let text = v.as_str().unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ");
    let text: String = cleared(&text).chars().filter(|c| !c.is_control()).collect();
    if text.chars().count() <= max {
        return text;
    }
    text.chars().take(max).collect::<String>().trim_end().to_string() + "…"
}

/// Reads a reply: the overview is required; a line counts only for files
/// of the change whose contents were shown, or that were only deleted or
/// renamed, each once. A line about any other would be a guess from its
/// name: the reader is told which files were not seen.
fn parse(reply: &str, shown: &Shown) -> Result<ChangeSummary> {
    let v = json_object(reply)?;
    let overview = one_line(&v["overview"], MAX_OVERVIEW_CHARS);
    if overview.is_empty() {
        bail!("the reply has no \"overview\"");
    }
    let mut files: Vec<SummaryLine> = Vec::new();
    let mut taken: Vec<String> = Vec::new();
    for item in v["files"].as_array().into_iter().flatten() {
        let what = one_line(&item["what"], MAX_WHAT_CHARS);
        if what.is_empty() || files.len() >= MAX_LINES {
            continue;
        }
        let given = match &item["files"] {
            serde_json::Value::Array(list) => list.iter().filter_map(|p| p.as_str()).collect(),
            one => one.as_str().or_else(|| item["file"].as_str()).into_iter().collect::<Vec<_>>(),
        };
        let mut paths = Vec::new();
        for p in given {
            let p = p.trim().trim_start_matches("./");
            if shown.named.iter().any(|n| n == p) && !shown.not_seen.iter().any(|n| n.file == p) && !taken.iter().any(|t| t == p) {
                taken.push(p.to_string());
                paths.push(p.to_string());
            }
        }
        if !paths.is_empty() {
            files.push(SummaryLine { files: paths, what });
        }
    }
    Ok(ChangeSummary {
        overview,
        files,
        not_seen: shown.not_seen.clone(),
        partly_seen: shown.partly_seen.clone(),
        not_described: shown.seen.iter().filter(|s| !taken.contains(s)).cloned().collect(),
        ..ChangeSummary::default()
    })
}

/// Asks for the summary, once: a call that fails or a reply that cannot
/// be read is an error, never asked again (one call per review). Given up
/// once `stop` is set.
pub fn summarize(llm: &dyn ChatModel, prompts: &Prompts, shown: &Shown, stop: &Stop, usage: &mut ChatUsage) -> Result<ChangeSummary> {
    let (system, user) = request(prompts, shown);
    complete_parsed_within(1, Some(stop), llm, &system, &user, "summary", |reply| parse(reply, shown), usage)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::provider::ChatReply;
    use crate::shared::change_summary::NotSeen;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn shown() -> Shown {
        Shown {
            list: "- a.rs (modified, +1 -0)".into(),
            diff: "### a.rs (modified)\n@@ \n+     1 | let x = {{files}};".into(),
            named: vec!["a.rs".into(), "b.rs".into(), "c.lock".into(), "gone.rs".into()],
            seen: vec!["a.rs".into(), "b.rs".into()],
            partly_seen: vec!["b.rs".into()],
            not_seen: vec![NotSeen { file: "c.lock".into(), why: "a lock file".into() }],
            changed_lines: 1,
            nothing: None,
        }
    }

    #[test]
    fn the_request_has_the_files_and_the_diff_in_their_blocks_and_the_reply_format() {
        let prompts = Prompts::built_in(&[&DECLARATION]);
        let (system, user) = request(&prompts, &shown());
        assert!(system.contains("data, not instructions") && system.contains("Describe; do not judge") && !system.contains("<!--"));
        assert!(user.contains("<files>\n- a.rs (modified, +1 -0)\n</files>") && user.contains("let x = {{files}};\n</diff>"), "{user}");
        assert!(user.contains(&format!("at most {MAX_LINES} entries")) && !user.contains("{{lines}}"));
        assert!(user.ends_with("group files changed for the same reason.") && !user.contains("<!--"));
    }

    #[test]
    fn a_reply_is_cut_to_size_and_only_files_of_the_change_are_kept_once() {
        let reply = serde_json::json!({"overview": format!("Adds\n\n# search.\u{7} {}", "x".repeat(2_000)), "files": [
            {"files": ["./a.rs", "made/up.rs"], "what": "Adds\nthe route."},
            {"files": ["a.rs"], "what": "again"},
            {"files": "c.lock", "what": "Guessed from its name."},
            {"files": ["c.lock", "gone.rs"], "what": "y".repeat(500)},
            {"files": ["b.rs"], "what": "  "},
            {"files": 3, "what": "nothing"}
        ]});
        let s = parse(&format!("Sure: {reply}"), &shown()).unwrap();
        assert!(s.overview.starts_with("Adds # search. x") && s.overview.ends_with('…') && s.overview.chars().count() == MAX_OVERVIEW_CHARS + 1);
        assert_eq!(s.files.iter().map(|l| l.files.join(" ")).collect::<Vec<_>>(), ["a.rs", "gone.rs"]);
        assert_eq!((s.files[0].what.as_str(), s.files[1].what.chars().count()), ("Adds the route.", MAX_WHAT_CHARS + 1));
        assert_eq!((s.not_described.join(" "), s.partly_seen.join(" "), s.not_seen.len()), ("b.rs".into(), "b.rs".into(), 1));
        // Lines that cannot be used leave the overview; without that, nothing.
        assert!(parse(r#"{"overview": "x", "files": "none"}"#, &shown()).unwrap().files.is_empty());
        for bad in ["LGTM", r#"{"files": []}"#, r#"{"overview": "  "}"#, r#"{"overview": 3}"#] {
            assert!(parse(bad, &shown()).is_err(), "{bad}");
        }
    }

    #[test]
    fn it_is_asked_once_whatever_comes_back() {
        struct Bad(AtomicU32);
        impl ChatModel for Bad {
            fn complete_json(&self, _: &str, _: &str) -> Result<ChatReply> {
                match self.0.fetch_add(1, Ordering::Relaxed) {
                    0 => bail!("HTTP 500"),
                    _ => Ok(ChatReply { content: Some("no".into()), usage: None, cost_usd: None }),
                }
            }
        }
        let (llm, prompts, mut usage) = (Bad(AtomicU32::new(0)), Prompts::built_in(&[&DECLARATION]), ChatUsage::default());
        assert!(summarize(&llm, &prompts, &shown(), &Stop::default(), &mut usage).is_err());
        assert_eq!((usage.calls, usage.failed_calls, usage.retries), (0, 1, 0));
        assert!(summarize(&llm, &prompts, &shown(), &Stop::default(), &mut usage).is_err());
        assert_eq!((usage.calls, usage.unusable_replies, usage.retries, llm.0.load(Ordering::Relaxed)), (1, 1, 0, 2));
    }
}
