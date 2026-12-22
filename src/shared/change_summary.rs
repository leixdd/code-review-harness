//! A short summary of what a change does (backlog B-16, decision 0038), as
//! a review keeps it: what the model wrote (`tools/summarize_changes`),
//! which files it was not shown, or why there is none; and the words the
//! report, the posted review and the page use for it, so all three say the
//! same. It never changes a review's status, findings or merge check.

use serde::{Deserialize, Serialize};

/// What is said beside every summary.
pub const WRITTEN_BY: &str = "Written by a model from the diff, to help you start reading. It describes the change and does not judge it: the review does that.";

/// File names listed in one sentence; the rest are counted.
const NAMED: usize = 20;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChangeSummary {
    /// Two to four sentences; empty when there is no summary (`none`).
    pub overview: String,
    /// What was done in each file or group of files, in the order the
    /// model says to read them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<SummaryLine>,
    /// Files whose changes the model was not shown, each with why.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub not_seen: Vec<NotSeen>,
    /// Files it was shown only the start of, for their size.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub partly_seen: Vec<String>,
    /// Files it was shown and wrote no line about.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub not_described: Vec<String>,
    /// The earlier head, when only the commits since then are summarised.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
    /// Why there is no summary, in words that may be posted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub none: Option<String>,
    /// There was to be one and it could not be made (`none` says why).
    pub failed: bool,
    /// More on a failure, for the review's page and report; never posted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// One line of the walkthrough. Like the summary, read with keys missing,
/// so that a stored review always loads.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SummaryLine {
    pub files: Vec<String>,
    pub what: String,
}

/// A file whose changes the model was not shown.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotSeen {
    pub file: String,
    pub why: String,
}

/// A sentence on some files, for a reader: the words, and the files named.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Note {
    pub text: String,
    pub files: Vec<String>,
    /// Files left out of the list for its length.
    pub more: usize,
}

fn note(text: String, files: Vec<&str>) -> Note {
    Note { text, more: files.len().saturating_sub(NAMED), files: files.into_iter().take(NAMED).map(str::to_owned).collect() }
}

impl ChangeSummary {
    /// No summary, for a reason that is no failure.
    pub fn none(why: &str, since: Option<String>) -> ChangeSummary {
        ChangeSummary { none: Some(why.to_string()), since, ..ChangeSummary::default() }
    }

    /// A summary that could not be made.
    pub fn failed(why: &str, detail: String, since: Option<String>) -> ChangeSummary {
        ChangeSummary { failed: true, detail: Some(detail), ..ChangeSummary::none(why, since) }
    }

    /// "Summary of the change", or of a follow-up's new commits.
    pub fn title(&self) -> String {
        match &self.since {
            Some(head) => format!("Summary of the new commits since {}", head.chars().take(7).collect::<String>()),
            None => "Summary of the change".to_string(),
        }
    }

    /// Why there is none, as a sentence; `None` when there is a summary.
    pub fn no_summary(&self) -> Option<String> {
        let of = if self.since.is_some() { "the new commits" } else { "the change" };
        self.none.as_ref().map(|why| format!("No summary of {of}: {why}."))
    }

    /// What the summary leaves out, a note per reason; empty when it saw
    /// and described every file, and when there is no summary.
    pub fn notes(&self) -> Vec<Note> {
        if self.none.is_some() {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut reasons: Vec<&str> = Vec::new();
        for n in &self.not_seen {
            if !reasons.contains(&n.why.as_str()) {
                reasons.push(&n.why);
            }
        }
        for why in reasons {
            out.push(note(format!("Not seen by the summary ({why})"), self.not_seen.iter().filter(|n| n.why == why).map(|n| n.file.as_str()).collect()));
        }
        if !self.partly_seen.is_empty() {
            out.push(note("Seen only in part (too large)".into(), self.partly_seen.iter().map(String::as_str).collect()));
        }
        if !self.not_described.is_empty() {
            out.push(note("Seen, with no line of their own".into(), self.not_described.iter().map(String::as_str).collect()));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_say_what_it_is_of_and_what_it_did_not_see() {
        let s = ChangeSummary {
            overview: "Adds search.".into(),
            not_seen: vec![
                NotSeen { file: "a.lock".into(), why: "a lock file".into() },
                NotSeen { file: "b.rs".into(), why: "too large".into() },
                NotSeen { file: "c.lock".into(), why: "a lock file".into() },
            ],
            partly_seen: (0..25).map(|n| format!("{n}.rs")).collect(),
            ..ChangeSummary::default()
        };
        assert_eq!((s.title().as_str(), s.no_summary()), ("Summary of the change", None));
        let n = s.notes();
        assert_eq!((n[0].text.as_str(), n[0].files.join(" ")), ("Not seen by the summary (a lock file)", "a.lock c.lock".into()));
        assert_eq!((n.len(), n[1].files.len(), n[2].files.len(), n[2].more), (3, 1, 20, 5));
        let f = ChangeSummary::failed("the model gave no usable answer", "HTTP 500".into(), Some("0123456789abcdef".into()));
        assert_eq!(f.title(), "Summary of the new commits since 0123456");
        assert_eq!(f.no_summary().unwrap(), "No summary of the new commits: the model gave no usable answer.");
        assert!(f.notes().is_empty() && f.failed);
        // One stored by a later build with more keys, or with fewer, still loads.
        assert_eq!(serde_json::from_str::<ChangeSummary>(r#"{"overview": "x", "later": 1}"#).unwrap().overview, "x");
        let fewer: ChangeSummary = serde_json::from_str(r#"{"files": [{"what": "w"}, {"files": ["a"]}], "not_seen": [{"file": "b"}, {"why": "y"}]}"#).unwrap();
        assert_eq!((fewer.files.len(), fewer.not_seen[0].file.as_str(), fewer.not_seen[1].why.as_str()), (2, "b", "y"));
    }
}
