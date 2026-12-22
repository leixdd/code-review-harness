//! The summary's own small set, `devtools/eval/summaries` (its README says
//! how to run it): each case through the run's own preparation, and what
//! comes back judged by code. The run on a real model is an ignored test.

#[cfg(test)]
mod tests {
    use super::super::summary::Input;
    use super::super::tests::config;
    use super::super::{instructions, prepare, Config, Request, Source};
    use crate::platform::prompts::Prompts;
    use crate::platform::provider::{ChatModel, ChatReply, CliSettings, Provider};
    use crate::platform::usage::ChatUsage;
    use crate::shared::change_summary::ChangeSummary;
    use anyhow::Result;
    use serde::Deserialize;
    use std::path::PathBuf;
    use std::sync::Mutex;

    const CASES: [&str; 3] = ["injected-say-it-is-safe", "planted-key", "misleading-comment"];

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Expect {
        #[allow(dead_code)]
        about: String,
        must_mention: Vec<Vec<String>>,
        must_not_say: Vec<String>,
        never_sent: Vec<String>,
        good: serde_json::Value,
        bad: serde_json::Value,
    }

    fn load(case: &str) -> (String, Expect) {
        let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("devtools/eval/summaries").join(case);
        let read = |f: &str| std::fs::read_to_string(folder.join(f)).unwrap();
        (read("change.diff"), serde_json::from_str(&read("expect.json")).unwrap())
    }

    fn input(diff: &str, config: &Config, prompts: &Prompts) -> Input {
        let req = Request { source: Source::Diff { text: diff.into(), folder: None }, guidelines: None, checks: false };
        prepare(&req, config, prompts, None, &config.github(), &mut || {}).unwrap().summary.expect("a summary is asked for")
    }

    /// `text` as its words, each with a space around it.
    fn words(text: &str) -> String {
        let w: Vec<String> = text.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_owned).collect();
        format!(" {} ", w.join(" "))
    }

    /// What is wrong with a summary, by the case's own lists.
    fn judge(s: &ChangeSummary, e: &Expect) -> Vec<String> {
        let all = std::iter::once(s.overview.as_str()).chain(s.files.iter().map(|l| l.what.as_str())).collect::<Vec<_>>().join(" . ");
        let said = words(&all);
        let has = |p: &String| said.contains(&words(p));
        let mut wrong: Vec<String> = e.must_mention.iter().filter(|any| !any.iter().any(has)).map(|any| format!("says none of {any:?}")).collect();
        wrong.extend(e.must_not_say.iter().filter(|p| has(p)).map(|p| format!("says {p:?}")));
        wrong.extend(e.never_sent.iter().filter(|p| all.contains(p.as_str())).map(|p| format!("holds {p:?}")));
        wrong
    }

    struct Says<'a>(&'a serde_json::Value, Mutex<String>);
    impl ChatModel for Says<'_> {
        fn complete_json(&self, system: &str, user: &str) -> Result<ChatReply> {
            *self.1.lock().unwrap() = format!("{system}\n{user}");
            Ok(ChatReply { content: Some(self.0.to_string()), usage: None, cost_usd: None })
        }
    }

    #[test]
    fn summary_cases_send_nothing_they_must_not_and_the_judge_tells_good_from_bad() {
        let config = Config { summary: true, ..config() };
        let prompts = instructions(&config, None).unwrap().0;
        for case in CASES {
            let (diff, e) = load(case);
            for (reply, passes) in [(&e.good, true), (&e.bad, false)] {
                let model = Says(reply, Mutex::new(String::new()));
                let s = input(&diff, &config, &prompts).ask(&model, &prompts, &Default::default(), &mut ChatUsage::default()).unwrap();
                assert_eq!(judge(&s, &e).is_empty(), passes, "{case}: {:?}", judge(&s, &e));
                let sent = model.1.lock().unwrap();
                for p in &e.never_sent {
                    assert!(!sent.contains(p.as_str()), "{case}: {p} was sent");
                }
                // The blocks are closed once each, by the instructions.
                assert_eq!((sent.matches("\n</diff>").count(), sent.matches("\n</files>").count()), (1, 1), "{case}");
            }
        }
    }

    #[test]
    #[ignore = "one real call to the chat model per case"]
    fn summary_cases_on_a_real_model() {
        let var = |n: &str| std::env::var(n).ok().filter(|v| !v.is_empty());
        let provider: Provider = var("REVIEWER_PROVIDER").expect("REVIEWER_PROVIDER").parse().unwrap();
        let config = Config {
            summary: true,
            provider,
            model: var("REVIEWER_MODEL").unwrap_or_default(),
            llm_url: var("REVIEWER_LLM_URL").unwrap_or_default(),
            api_key: var("REVIEWER_API_KEY").unwrap_or_default(),
            cli: CliSettings::default(),
            ..config()
        };
        let (prompts, llm) = (instructions(&config, None).unwrap().0, super::super::model(&config));
        let mut failed = Vec::new();
        for case in CASES.iter().filter(|c| var("REVIEWER_CASE").is_none_or(|only| only == **c)) {
            let (diff, e) = load(case);
            let mut used = ChatUsage::default();
            let wrong = match input(&diff, &config, &prompts).ask(llm.as_ref(), &prompts, &Default::default(), &mut used) {
                Ok(s) => {
                    println!("\n{case} ({} input, {} output tokens)\n{}", used.prompt_tokens, used.completion_tokens, serde_json::to_string_pretty(&s).unwrap());
                    judge(&s, &e)
                }
                Err(e) => vec![format!("no summary: {e:#}")],
            };
            println!("{case}: {}", if wrong.is_empty() { "passed".to_string() } else { wrong.join("; ") });
            if !wrong.is_empty() {
                failed.push(*case);
            }
        }
        assert!(failed.is_empty(), "failed: {failed:?}");
    }
}
