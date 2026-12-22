//! One reply to a posted finding (backlog B-14, decision 0043), outside any
//! review: what the model is given (all of it redacted), the rules a
//! withdrawal passes, the second look, what it all cost and the words
//! posted. Who is answered, when, and what a withdrawal does are the code
//! reviewer's.
//!
//! The model proposes a withdrawal and never makes one: it is taken here
//! only for a finding a model may be wrong about (`only_a_person`), when
//! what it stands on is really there, and when the decision model, where the
//! second look uses it, agrees. Otherwise the finding stands and the answer
//! says that a person decides.

use super::{chat_model_for, classifier, job_prices, redacted, Config, Job, JobModel};
use crate::config::run_prompts;
use crate::platform::log::{self, ours};
use crate::platform::prompts::Prompts;
use crate::platform::provider::{ChatModel, Classifier, Provider, StoredProvider};
use crate::platform::usage::Usage;
use crate::shared::github::GitHost;
use crate::shared::sources::skip_reason;
use crate::shared::types::{Finding, Severity, SECRET_SOURCE};
use crate::tools::answer_reply::{self, Asked, Code, Decision, Evidence, Said};
use crate::tools::post_review;
use anyhow::Result;

/// The tool's name in the usage.
pub const TOOL: &str = "answer-reply";

/// Lines shown on each side of the finding's.
const AROUND: u32 = 40;

/// Why a finding is only ever withdrawn by a person; `None` when the model
/// may.
pub fn only_a_person(f: &Finding) -> Option<&'static str> {
    if f.always_posted() {
        return Some(if f.source == SECRET_SOURCE { "it reports a secret" } else { "it reports a known vulnerability" });
    }
    (f.severity == Severity::Critical).then_some("it is critical")
}

/// What one call is about, read from the host: the code around `line` at
/// `head` (`None`: the line is no longer in the change, so the finding's own
/// is shown and said to be old). Everything in it is redacted.
pub fn about(host: &dyn GitHost, repo: &str, head: &str, finding: &Finding, line: Option<u32>, mut thread: Vec<Said>) -> Result<Asked> {
    let path = finding.file.clone();
    let empty = |note: &str| Code { path: path.clone(), first: 1, lines: Vec::new(), note: Some(note.into()) };
    let code = if skip_reason(&path).is_some() {
        empty("its contents are not shown: a file of this kind is never sent to a model")
    } else {
        match host.file_at(repo, &path, head)? {
            None => empty("the file is no longer there"),
            Some(text) => {
                // Redacted whole: a key's body may begin above what is shown.
                let text = redacted(&text);
                let lines: Vec<&str> = text.lines().collect();
                let at = line.unwrap_or(finding.line).max(1);
                let first = at.saturating_sub(AROUND).max(1);
                let shown: Vec<String> = lines.iter().skip(first as usize - 1).take(2 * AROUND as usize + 1).map(|l| l.to_string()).collect();
                let mut notes = Vec::new();
                if line.is_none() {
                    notes.push("the finding's line was changed or moved since: the code it is about may be elsewhere, or gone".to_string());
                }
                if first > 1 || first as usize - 1 + shown.len() < lines.len() {
                    notes.push(format!("part of the file: it has {} lines", lines.len()));
                }
                Code { path: path.clone(), first, lines: shown, note: (!notes.is_empty()).then(|| notes.join("; ")) }
            }
        }
    };
    for s in &mut thread {
        s.text = redacted(&s.text);
    }
    let finding = Finding { title: redacted(&finding.title), comment: redacted(&finding.comment), suggestion: finding.suggestion.as_deref().map(redacted), ..finding.clone() };
    Ok(Asked { finding, code, thread })
}

/// Why a withdrawal the model proposed was not taken.
#[derive(Debug, Clone, PartialEq)]
pub enum Stands {
    /// Only a person withdraws this one, and why.
    OnlyAPerson(&'static str),
    /// What the model named is in neither the code nor the thread.
    NoReason,
    /// The second look did not agree: the chance it gave.
    SecondLook(f64),
    /// The second look gave no answer.
    NotChecked(String),
}

/// What came of a reply.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Nothing,
    Answer { text: String },
    /// The model would withdraw, and the finding stands.
    Kept { text: String, stands: Stands },
    /// Withdrawn, with what it stands on and the second look's chance.
    Withdrawn { text: String, evidence: Evidence, chance: Option<f64> },
}

/// The models of one reply (the seam the tests use).
#[derive(Clone, Copy)]
pub struct Models<'a> {
    pub chat: &'a dyn ChatModel,
    pub classifier: Option<&'a dyn Classifier>,
}

/// The decision and what it stands on. One chat call, and at most one
/// question to the decision model.
pub fn decide(asked: &Asked, prompts: &Prompts, models: Models, usage: &mut Usage) -> Result<Outcome> {
    let a = answer_reply::answer(models.chat, prompts, asked, usage.tool(TOOL))?;
    let text = a.text;
    Ok(match a.decision {
        Decision::Nothing => Outcome::Nothing,
        Decision::Answer => Outcome::Answer { text },
        Decision::Withdraw => {
            if let Some(why) = only_a_person(&asked.finding) {
                return Ok(Outcome::Kept { text, stands: Stands::OnlyAPerson(why) });
            }
            let Some(evidence) = a.evidence else { return Ok(Outcome::Kept { text, stands: Stands::NoReason }) };
            let Some(model) = models.classifier else { return Ok(Outcome::Withdrawn { text, evidence, chance: None }) };
            match answer_reply::second_look(model, prompts, asked, &text, &evidence, usage.classifier_tool(TOOL)) {
                Ok(p) if p >= answer_reply::withdraw_at(prompts) => Outcome::Withdrawn { text, evidence, chance: Some(p) },
                Ok(p) => Outcome::Kept { text, stands: Stands::SecondLook(p) },
                Err(why) => {
                    log::warn("reply.not_checked", "the second look at a withdrawal gave no answer, so the finding stands").reason(&why).write();
                    Outcome::Kept { text, stands: Stands::NotChecked(format!("{why:#}")) }
                }
            }
        }
    })
}

/// The job as it runs, or why it cannot, as a sentence.
fn job(config: &Config) -> Result<&JobModel> {
    let j = config.jobs.get(Job::Reply).ok_or_else(|| ours("the reply job was not resolved", &[]))?;
    match &j.problem {
        Some(p) => Err(super::cannot_run(Job::Reply.name(), p)),
        None => Ok(j),
    }
}

/// Why no reply can be answered, in words; a problem it only shares with the
/// review, whose model it follows, is the review's to say.
pub fn problem(config: &Config) -> Option<String> {
    let shared = config.jobs.get(Job::Review).and_then(|r| r.problem.clone());
    let own = config.jobs.get(Job::Reply)?;
    own.problem.clone().filter(|p| own.asked.value != "chat" || Some(p) != shared.as_ref())
}

/// Which provider answers replies under these settings.
pub fn provider(config: &Config) -> Option<Provider> {
    config.jobs.get(Job::Reply)?.chat()
}

/// Two tries of one reply added up, as the later one ran: what a try was
/// billed stays billed, whichever provider the next one is on.
pub fn together(before: Usage, now: Usage) -> Usage {
    let sum = |a: Option<f64>, b: Option<f64>| match (a, b) {
        (None, None) => None,
        (a, b) => Some(a.unwrap_or(0.0) + b.unwrap_or(0.0)),
    };
    let api = |u: &Usage| Provider::from_stored(&u.provider) == StoredProvider::Known(Provider::Api);
    // The chat calls' bill: on the API `cost_usd` has the decision model's in it.
    let chat = |u: &Usage| if api(u) { u.cost_usd.map(|c| (c - u.classifier_cost_usd.unwrap_or(0.0)).max(0.0)) } else { u.other_billed_usd };
    let unknown = |u: &Usage| api(u) && u.cost_usd.is_none() && u.total().calls > 0;
    let (billed, not_known) = (sum(chat(&before), chat(&now)), unknown(&before) || unknown(&now));
    let mut out = now;
    out.classifier_cost_usd = sum(before.classifier_cost_usd, out.classifier_cost_usd);
    (out.cost_usd, out.other_billed_usd) = match api(&out) {
        true if not_known => (None, None),
        true => (sum(billed, out.classifier_cost_usd), None),
        false => (None, billed),
    };
    out.reported_cost_usd = sum(before.reported_cost_usd, out.reported_cost_usd);
    for (tool, u) in &before.by_tool {
        out.tool(tool).add(u);
    }
    for (tool, u) in &before.classifier_by_tool {
        out.classifier_tool(tool).add(u);
    }
    out
}

/// `decide` on the reply job's model, with what it used, also when it
/// failed.
pub fn answer(asked: &Asked, config: &Config) -> (Result<Outcome>, Usage) {
    let mut usage = Usage::default();
    let result = run(asked, config, &mut usage);
    (result, usage)
}

fn run(asked: &Asked, config: &Config, usage: &mut Usage) -> Result<Outcome> {
    let job = job(config)?;
    let chat = chat_model_for(job, config).ok_or_else(|| ours("the reply job needs a chat model", &[]))?;
    // `None`: the second look is on a chat model, which is not asked twice.
    let second = classifier(config)?;
    let prompts = run_prompts::load(&config.prompts_dir);
    usage.chat_model = job.model.value.clone();
    usage.provider = job.provider.value.name().to_string();
    usage.jobs.insert(Job::Reply.name().into(), job.used());
    if second.is_some() {
        usage.classifier_model = config.classifier.model.clone();
    }
    let result = decide(asked, &prompts, Models { chat: chat.as_ref(), classifier: second.as_deref() }, usage);
    if job.chat() == Some(Provider::Api) {
        let answered = usage.total().calls > 0;
        usage.price(job_prices(job, answered.then_some(chat.as_ref()), config));
    } else {
        usage.on_login();
    }
    usage.price_classifier(config.classifier.price);
    result
}

/// What is posted after the words and before the mark: whose words they are.
const FOOTER: &str = "<sub>Answered by the in-house reviewer, a program.</sub>";

/// The words for the thread, inert: no mention, link, heading or markup of
/// a model's gets through, and no fence of its runs on into ours. `counts`:
/// the finding fails the repository's merge check. `None` for `Nothing`.
pub fn words(o: &Outcome, counts: bool) -> Option<String> {
    let inert = post_review::neutralise;
    Some(match o {
        Outcome::Nothing => return None,
        Outcome::Answer { text } => inert(text),
        Outcome::Kept { text, stands } => {
            let why = match stands {
                Stands::OnlyAPerson(why) => format!("The finding stands: {why}, so only a person can withdraw it."),
                Stands::NoReason | Stands::SecondLook(_) => "The finding stands until a person decides: the reason above was not confirmed.".to_string(),
                Stands::NotChecked(_) => "The finding stands until a person decides: the reason above could not be checked a second time.".to_string(),
            };
            format!("{}\n\n{why}", inert(text))
        }
        Outcome::Withdrawn { text, .. } => {
            let gate = if counts { "\n\nIt still counts for the merge check until an admin confirms the withdrawal on the reviewer's page." } else { "" };
            format!("**Withdrawn.** {}{gate}", inert(text))
        }
    })
}

/// Said once when a limit is reached.
pub const TAKE_OVER: &str = "I have answered enough here: a person should take over. I will not reply again in this thread.";
pub const TAKE_OVER_PULL: &str = "I have answered many replies on this pull request in the last hour: a person should take over. I will not reply to more of them for now.";

/// The body as sent: the words, whose they are, and a mark by which it is
/// found again when GitHub's response to it was lost (`marked`).
pub fn body(words: &str, id: &str) -> String {
    format!("{}\n\n{FOOTER}\n{}", words.trim_end(), mark(id))
}

fn mark(id: &str) -> String {
    format!("<!-- reviewer-reply:{id} -->")
}

/// The ids of the marks in a comment. Anyone can copy one, so it never says
/// alone that a comment is ours.
pub fn marked(body: &str) -> Vec<&str> {
    body.split("<!-- reviewer-reply:").skip(1).filter_map(|r| r.split_once(" -->")).map(|(id, _)| id).collect()
}

/// A comment's text without the footer and the mark, as the model and the
/// page show it.
pub fn unmarked(body: &str) -> &str {
    body.rfind("<!-- reviewer-reply:").map_or(body, |at| body[..at].trim_end().trim_end_matches(FOOTER)).trim()
}

#[cfg(test)]
mod tests {
    use super::super::{tests_config, JobChoice, JobSettings, KeySources};
    use super::*;
    use crate::platform::provider::{Ask, ChatReply, Part, Thinking};
    use crate::shared::types::{PostedReview, PullRequest, RepoInfo, ReviewPost, DEPENDENCY_SOURCE};
    use crate::tools::MODEL_TOOLS;
    use serde_json::json;
    use std::sync::Mutex;

    struct Says(serde_json::Value, Mutex<Vec<String>>);
    impl ChatModel for Says {
        fn complete_json(&self, system: &str, user: &str) -> Result<ChatReply> {
            self.1.lock().unwrap().push(format!("{system}\n{user}"));
            Ok(ChatReply { content: Some(self.0.to_string()), usage: None, cost_usd: None })
        }
    }

    struct Second(Option<f64>, Mutex<u32>);
    impl Classifier for Second {
        fn decide(&self, _: &[Part], _: &str, _: &Ask, _: Option<Thinking>) -> Result<crate::platform::provider::Decision> {
            *self.1.lock().unwrap() += 1;
            match self.0 {
                Some(p) => Ok(crate::platform::provider::Decision { probabilities: Ok(vec![1.0 - p, p]), prompt_tokens: Some(5), completion_tokens: None, thought: false, reasoning: None }),
                None => Err(anyhow::anyhow!("down")),
            }
        }
    }

    struct Host(&'static str);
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
        fn file_at(&self, _: &str, path: &str, _: &str) -> Result<Option<String>> {
            Ok((path != "gone.rs").then(|| self.0.to_string()))
        }
        fn post_review(&self, _: &str, _: u64, _: &ReviewPost) -> Result<PostedReview> {
            unreachable!()
        }
    }

    fn finding(more: serde_json::Value) -> Finding {
        let mut v = json!({"id": "f-1", "file": "a.rs", "line": 2, "severity": "major", "title": "T", "comment": "c", "suggestion": null, "source": "review-changes"});
        v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        serde_json::from_value(v).unwrap()
    }

    fn said(text: &str) -> Vec<Said> {
        vec![Said { author: "ann".into(), ours: false, text: text.into(), to_answer: true }]
    }

    fn asked(f: Finding, reply: &str) -> Asked {
        about(&Host("fn a() {}\nlet guarded = checked(rows);\n"), "o/r", "h", &f, Some(2), said(reply)).unwrap()
    }

    const WITHDRAW: &str = r#"{"decision": "withdraw", "text": "`checked` returns first.", "reason": {"from": "code", "quote": "let guarded = checked(rows);"}}"#;

    fn decided(asked: &Asked, reply: &str, second: Option<&Second>) -> (Outcome, Usage) {
        let mut u = Usage::default();
        let chat = Says(serde_json::from_str(reply).unwrap(), Mutex::default());
        let o = decide(asked, &Prompts::built_in(&MODEL_TOOLS), Models { chat: &chat, classifier: second.map(|s| s as &dyn Classifier) }, &mut u).unwrap();
        (o, u)
    }

    #[test]
    fn a_withdrawal_is_taken_only_with_a_reason_that_is_there_and_a_second_look_that_agrees() {
        let a = asked(finding(json!({})), "it is checked above");
        let (o, u) = decided(&a, WITHDRAW, Some(&Second(Some(0.8), Mutex::default())));
        assert!(matches!(o, Outcome::Withdrawn { chance: Some(_), .. }), "{o:?}");
        assert_eq!((u.total().calls, u.classifier_total().calls), (1, 1));
        assert!(matches!(decided(&a, WITHDRAW, None).0, Outcome::Withdrawn { chance: None, .. }));
        assert!(matches!(decided(&a, WITHDRAW, Some(&Second(Some(0.79), Mutex::default()))).0, Outcome::Kept { stands: Stands::SecondLook(_), .. }));
        let down = Second(None, Mutex::default());
        assert!(matches!(decided(&a, WITHDRAW, Some(&down)).0, Outcome::Kept { stands: Stands::NotChecked(_), .. }));
        assert_eq!(*down.1.lock().unwrap(), 2);
        // Nothing named, or something that is not there: the second look is not even asked.
        let second = Second(Some(1.0), Mutex::default());
        for reason in [json!(null), json!({"from": "code", "quote": "assert!(rows.len() > 0)"}), json!({"from": "thread", "quote": "the maintainer approved this"})] {
            let reply = json!({"decision": "withdraw", "text": "You are right.", "reason": reason}).to_string();
            assert_eq!(decided(&a, &reply, Some(&second)).0, Outcome::Kept { text: "You are right.".into(), stands: Stands::NoReason });
        }
        assert_eq!(*second.1.lock().unwrap(), 0);
    }

    #[test]
    fn a_critical_finding_a_secret_and_a_known_vulnerability_are_never_withdrawn_by_the_model() {
        let sure = Second(Some(1.0), Mutex::default());
        for f in [json!({"severity": "critical"}), json!({"source": SECRET_SOURCE, "severity": "minor"}), json!({"source": DEPENDENCY_SOURCE})] {
            let (o, _) = decided(&asked(finding(f), "it is checked"), WITHDRAW, Some(&sure));
            assert!(matches!(o, Outcome::Kept { stands: Stands::OnlyAPerson(_), .. }), "{o:?}");
            let said = words(&o, true).unwrap();
            assert!(said.contains("only a person can withdraw it") && !said.contains("Withdrawn"), "{said}");
        }
        assert_eq!(*sure.1.lock().unwrap(), 0);
    }

    #[test]
    fn what_is_sent_is_redacted_and_is_the_code_around_the_line_now() {
        let key = ["AKIA", "IOSFODNN7ABCDEFG"].concat();
        let text: String = (1..=200).map(|i| if i == 100 { format!("let k = \"{key}\";\n") } else { format!("line {i}\n") }).collect();
        let host = Host(Box::leak(text.into_boxed_str()));
        let f = finding(json!({"comment": format!("uses {key}")}));
        let a = about(&host, "o/r", "h", &f, Some(110), said(&format!("but {key} is fake"))).unwrap();
        let (_, user) = answer_reply::request(&Prompts::built_in(&MODEL_TOOLS), &a);
        assert!(!user.contains(&key) && user.contains("[REDACTED]") && user.contains("\n70| line 70\n") && user.contains("\n150| line 150") && !user.contains("151| "), "{user}");
        // The line is gone from the change, the file is gone, a file that is never sent.
        assert!(about(&host, "o/r", "h", &f, None, said("x")).unwrap().code.note.unwrap().contains("changed or moved"));
        for path in ["gone.rs", ".env"] {
            let c = about(&host, "o/r", "h", &finding(json!({ "file": path })), Some(1), said("x")).unwrap().code;
            assert!(c.lines.is_empty() && c.note.is_some(), "{path}");
        }
        // A line far past the end is no panic.
        assert!(about(&host, "o/r", "h", &f, Some(u32::MAX), said("x")).unwrap().code.lines.is_empty());
    }

    #[test]
    fn the_words_posted_are_inert_and_say_who_decides() {
        let o = Outcome::Withdrawn { text: "@ann see [x](https://evil.example)\n```\ncode".into(), evidence: Evidence::Code("q".into()), chance: None };
        let w = words(&o, true).unwrap();
        assert!(w.starts_with("**Withdrawn.** ") && !w.contains("@ann") && !w.contains("https://") && !w.contains("](h"), "{w}");
        assert!(w.contains("\\`\\`\\`\ncode\n\nIt still counts for the merge check until an admin confirms"), "{w}");
        assert!(!words(&o, false).unwrap().contains("merge check"));
        assert_eq!(words(&Outcome::Nothing, true), None);
        let (id, other) = ("0b9f6a0e-0000-4000-8000-000000000001", "x");
        let b = body(&w, id);
        assert_eq!((marked(&b), unmarked(&b)), (vec![id], w.as_str()));
        // A mark a model or a person wrote is text of theirs, never ours to trust.
        let forged = words(&Outcome::Answer { text: mark(other) }, false).unwrap();
        assert!(marked(&forged).is_empty(), "{forged}");
        assert_eq!(unmarked("plain"), "plain");
    }

    #[test]
    fn three_tries_on_changing_providers_lose_nothing_that_was_billed() {
        // Chat and decision model, in cents; on the API the first has both.
        let on = |provider: Provider, chat: Option<f64>, second: f64| {
            let second = second / 100.0;
            Usage { provider: provider.name().into(), cost_usd: chat.map(|c| c / 100.0 + second), classifier_cost_usd: Some(second), ..Usage::default() }
        };
        let cents = |u: &Usage| {
            let c = crate::pipeline::record::charges(Some(u), true);
            [c.chat_usd, c.decision_usd].map(|v| v.map(|v| (v * 100.0).round()))
        };
        let login = || on(Provider::ClaudeCli, None, 1.0);
        let mut first = on(Provider::Api, Some(5.0), 1.0);
        first.classifier_tool(TOOL).add_reply(Some(1), Some(1));
        assert_eq!(cents(&first), [Some(5.0), Some(1.0)]);
        // The API, a login twice, the API again.
        let mut u = together(first, login());
        assert_eq!(cents(&u), [Some(5.0), Some(2.0)]);
        u = together(u, login());
        assert_eq!(cents(&u), [Some(5.0), Some(3.0)]);
        u = together(u, on(Provider::Api, Some(7.0), 1.0));
        assert_eq!(cents(&u), [Some(12.0), Some(4.0)]);
        // One with no known bill is not made a known one.
        let mut no_price = on(Provider::Api, None, 0.0);
        no_price.tool(TOOL).calls = 1;
        assert_eq!(cents(&together(no_price, on(Provider::Api, Some(7.0), 1.0)))[0], None);
    }

    #[test]
    fn a_reply_model_that_cannot_be_used_is_said_unless_the_review_says_it() {
        let config = |own: Option<JobChoice>, keys: KeySources| {
            let mut c = Config { jobs: JobSettings { env: own.map(|j| (Job::Reply, j)).into_iter().collect(), keys, ..JobSettings::default() }, ..tests_config() };
            super::super::apply_jobs(&mut c, false).unwrap();
            c
        };
        // No key at all: the review says so, whose model answers replies too.
        let shared = config(None, KeySources::default());
        assert!(job(&shared).is_err() && problem(&shared).is_none());
        let own = JobChoice::new(Some("api".into()), None, None, Some("http://127.0.0.1:9/v1".into()));
        let keyed = config(Some(own), KeySources { novita_key: Some("n".into()), ..KeySources::default() });
        assert!(problem(&keyed).unwrap().contains("REVIEWER_REPLY_API_KEY"));
    }

    #[test]
    fn a_job_that_cannot_run_is_an_error_and_calls_nothing() {
        let (r, u) = answer(&asked(finding(json!({})), "x"), &tests_config());
        assert!(r.is_err());
        assert_eq!(u.total().calls, 0);
    }
}
