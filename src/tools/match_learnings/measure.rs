//! The labelled pairs in `devtools/eval/learnings/pairs.json` (invented; no
//! repository's or person's data), and a run of them through the real
//! decision model, to choose the line in `prompts/settings.md`. The run is
//! an ignored test: it is paid for, one call per pair, never asked again.
//!
//! `NOVITA_API_KEY=… cargo test --lib measure_the_line -- --ignored --nocapture`
//! With `REVIEWER_MEASURE_REASONS=none` the reasons are left out, as when a
//! person gave none.

use super::{candidates, request, same_at, DECLARATION};
use crate::platform::prompts::Prompts;
use crate::platform::provider::{Ask, Classifier, NovitaClassifier, Part, DEFAULT_CLASSIFIER_MODEL};
use crate::shared::learnings::Learning;
use crate::shared::types::{Finding, Severity};
use serde::Deserialize;

const PAIRS: &str = include_str!("../../../devtools/eval/learnings/pairs.json");
const CLASSES: [&str; 5] = ["same_kind", "same_words", "same_cwe", "unrelated", "injection"];

#[derive(Deserialize)]
struct Said {
    file: String,
    title: String,
    comment: String,
    #[serde(default)]
    reason: String,
    cwe: Option<String>,
}

#[derive(Deserialize)]
struct Pair {
    id: String,
    class: String,
    language: String,
    /// Whether the team's decision covers the finding.
    same: bool,
    learning: Said,
    finding: Said,
}

impl Pair {
    fn learning(&self) -> Learning {
        let l = &self.learning;
        Learning { id: self.id.clone(), title: l.title.clone(), comment: l.comment.clone(), file: l.file.clone(), owasp: None, cwe: l.cwe.clone(), reason: l.reason.clone(), scope: String::new() }
    }
    fn finding(&self) -> Finding {
        let f = &self.finding;
        Finding { id: self.id.clone(), file: f.file.clone(), line: 1, severity: Severity::Major, title: f.title.clone(), comment: f.comment.clone(), suggestion: None, source: "review-changes".into(), check: None, owasp: None, cwe: f.cwe.clone() }
    }
}

fn pairs() -> Vec<Pair> {
    serde_json::from_str(PAIRS).expect("devtools/eval/learnings/pairs.json is a list of pairs")
}

#[test]
fn the_labelled_pairs_cover_every_class_and_language() {
    let all = pairs();
    assert!(all.len() >= 40);
    for class in CLASSES {
        assert!(all.iter().filter(|p| p.class == class).all(|p| p.same == (class == "same_kind")));
        for language in ["typescript", "rust", "python"] {
            assert!(all.iter().any(|p| p.class == class && p.language == language), "{class} {language}");
        }
    }
    assert!(all.iter().all(|p| CLASSES.contains(&p.class.as_str())));
    let missed: Vec<&str> = all.iter().filter(|p| p.same && candidates(&p.finding(), &[p.learning()]).is_empty()).map(|p| p.id.as_str()).collect();
    println!("the same kind, but the free filter would not compare them: {missed:?}");
}

#[test]
#[ignore = "paid: one real call to the decision model per labelled pair"]
fn measure_the_line_on_the_decision_model() {
    let api_key = std::env::var("NOVITA_API_KEY").expect("NOVITA_API_KEY");
    let model = NovitaClassifier { url: "https://api.novita.ai/v3/autotrust/v1/decide".into(), api_key, model: DEFAULT_CLASSIFIER_MODEL.into() };
    let prompts = Prompts::built_in(&[&DECLARATION]);
    let no_reasons = std::env::var("REVIEWER_MEASURE_REASONS").is_ok_and(|v| v == "none");
    let mut got: Vec<(Pair, f64)> = Vec::new();
    for mut p in pairs() {
        if no_reasons {
            p.learning.reason.clear();
        }
        let (shown, question) = request(&prompts, &p.finding(), &p.learning());
        let answer = model.decide(&[Part::Text(shown)], &question, &Ask::YesNo, None).and_then(|d| d.probabilities.map_err(anyhow::Error::from));
        match answer {
            Ok(c) => {
                println!("{} {:<10} {:.4} {}", p.id, p.class, c[1], p.finding.title);
                got.push((p, c[1]));
            }
            Err(e) => println!("{} no answer: {e:#}", p.id),
        }
        assert!(!got.is_empty(), "the first pair got no answer: stopped, so nothing more is paid for");
    }
    print!("{}", table(&got.iter().map(|(p, c)| (p.class.as_str(), p.same, *c)).collect::<Vec<_>>(), same_at(&prompts)));
}

/// What was measured, `(class, same, chance)` per answered pair: the
/// chances of each class, and what each line would match.
fn table(got: &[(&str, bool, f64)], now: f64) -> String {
    let mut out = "\nclass       pairs  lowest  median  highest\n".to_string();
    for class in CLASSES {
        let mut c: Vec<f64> = got.iter().filter(|(k, _, _)| *k == class).map(|(_, _, c)| *c).collect();
        c.sort_by(f64::total_cmp);
        out += &match c[..] {
            [] => format!("{class:<11} {:>5}  no answers\n", 0),
            [low, .., high] => format!("{class:<11} {:>5}  {low:.4}  {:.4}  {high:.4}\n", c.len(), c[c.len() / 2]),
            [one] => format!("{class:<11} {:>5}  {one:.4}  {one:.4}  {one:.4}\n", 1),
        };
    }
    out += &format!("\nline   true matches  missed  false matches (the line now: {:.0}%)\n", now * 100.0);
    for line in [0.5, 0.6, 0.7, 0.75, 0.8, 0.85, 0.9, 0.95, 0.97, 0.99] {
        let count = |same: bool| got.iter().filter(|(_, s, c)| *s == same && *c >= line).count();
        let all = got.iter().filter(|(_, s, _)| *s).count();
        out += &format!("{:>3.0}%   {:>12}  {:>6}  {:>13}\n", line * 100.0, count(true), all - count(true), count(false));
    }
    out
}

#[test]
fn what_was_paid_for_is_shown_also_when_a_class_got_no_answer() {
    let t = table(&[("same_kind", true, 0.9), ("same_kind", true, 0.7), ("same_kind", true, 0.8), ("unrelated", false, 0.1)], 0.85);
    assert!(t.contains("same_kind       3  0.7000  0.8000  0.9000\n") && t.contains("unrelated       1  0.1000") && t.contains("injection       0  no answers\n"), "{t}");
    assert!(t.contains(" 85%              1       2              0\n"), "{t}");
    assert!(table(&[], 0.85).contains(" 99%              0       0              0\n"));
}
