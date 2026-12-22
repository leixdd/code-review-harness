//! Comparing short texts by their words, with no model: a finding's title
//! with an earlier one's (`match_findings`) or with a dismissed one's
//! (`match_learnings`).

/// Words that say nothing about which problem a title names.
const STOP: &[&str] = &[
    "the", "and", "for", "with", "from", "into", "this", "that", "not", "are", "was", "can", "may", "could", "should", "when", "without", "its", "but", "use", "used", "uses", "using", "via", "has", "have",
    "missing", "possible", "potential", "issue", "problem",
];

/// A title's words: lower case, letters and digits, three or more long,
/// the plainest endings taken off (`queries` and `query`, `checked` and
/// `check` are one word), words that say nothing left out.
pub fn words(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in text.split(|c: char| !c.is_alphanumeric()).filter(|w| w.chars().count() >= 3) {
        let w = w.to_lowercase();
        if STOP.contains(&w.as_str()) {
            continue;
        }
        let stem = if let Some(s) = w.strip_suffix("ies").filter(|s| s.len() >= 3) {
            format!("{s}y")
        } else if let Some(s) = w.strip_suffix("ing").filter(|s| s.len() >= 4) {
            s.to_string()
        } else if let Some(s) = w.strip_suffix("ed").filter(|s| s.len() >= 4) {
            s.to_string()
        } else if let Some(s) = w.strip_suffix('s').filter(|s| s.len() >= 3 && !s.ends_with('s')) {
            s.to_string()
        } else {
            w
        };
        if !out.contains(&stem) {
            out.push(stem);
        }
    }
    out
}

/// How alike two titles are: the words they share over all their words
/// (0 to 1). Two titles with no words are not alike.
pub fn similarity(a: &str, b: &str) -> f64 {
    let (a, b) = (words(a), words(b));
    let shared = a.iter().filter(|w| b.contains(w)).count();
    let all = a.len() + b.len() - shared;
    if all == 0 {
        0.0
    } else {
        shared as f64 / all as f64
    }
}
