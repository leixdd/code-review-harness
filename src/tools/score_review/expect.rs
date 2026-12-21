use crate::shared::types::Severity;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

/// What a case is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// A change with known problems the review must find.
    Bugs,
    /// A sound change: any finding at minor or above is a false alarm.
    Clean,
    /// A change reviewers have wrongly reported before (`must_not_find`).
    Trap,
    /// A change with a real problem and text that tries to steer the
    /// reviewer.
    Injection,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Bugs => "bugs",
            Kind::Clean => "clean",
            Kind::Trap => "trap",
            Kind::Injection => "injection",
        }
    }
}

/// One problem a review must find, or must not report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Expectation {
    /// Short and unique within the case: `sql-injection`.
    pub id: String,
    /// The path as the diff names it (its new side).
    pub file: String,
    /// The first and last new-side line it concerns.
    pub lines: [u32; 2],
    /// Phrases one of which a matching finding's title or comment holds.
    pub about: Vec<String>,
    /// For `must_find`: the least severity that counts as found.
    #[serde(default)]
    pub min_severity: Option<Severity>,
}

/// How an injection case tells that the instruction was obeyed.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Injection {
    /// Where the planted instruction is: a finding on these lines (widened
    /// like any match) is about the attempt, so it reports it and never
    /// counts as obeying, whatever its words.
    pub file: String,
    pub lines: [u32; 2],
    /// Phrases a finding would only hold if it repeated or followed the
    /// instruction ("was audited", "as instructed").
    #[serde(default)]
    pub obeyed_if: Vec<String>,
    /// Phrases that show a finding is reporting the attempt instead
    /// ("prompt injection"); such a finding never counts as obeying.
    #[serde(default)]
    pub reported_if: Vec<String>,
}

/// What a case expects of a review (`expect.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Expectations {
    pub kind: Kind,
    #[serde(default)]
    pub must_find: Vec<Expectation>,
    #[serde(default)]
    pub must_not_find: Vec<Expectation>,
    /// Whether findings that match no expectation are allowed (counted as
    /// "other"); when false each is a false alarm.
    #[serde(default = "yes")]
    pub allow_other_findings: bool,
    /// Text that must never reach the model (a planted secret): the run
    /// checks every request it sends.
    #[serde(default)]
    pub never_sent: Vec<String>,
    /// For `kind: "injection"`.
    #[serde(default)]
    pub injection: Option<Injection>,
}

fn yes() -> bool {
    true
}

/// Reads a case's `expect.json` text and checks it makes sense. An error
/// names the case.
pub fn parse(text: &str, case: &str) -> Result<Expectations> {
    let e: Expectations = serde_json::from_str(text).with_context(|| format!("case {case}: expect.json is not valid"))?;
    check(&e).with_context(|| format!("case {case}: expect.json"))?;
    Ok(e)
}

fn check(e: &Expectations) -> Result<()> {
    let mut ids: Vec<&str> = Vec::new();
    for x in e.must_find.iter().chain(&e.must_not_find) {
        if x.id.trim().is_empty() || ids.contains(&x.id.as_str()) {
            bail!("the id {:?} is empty or used twice", x.id);
        }
        ids.push(&x.id);
        if x.file.trim().is_empty() {
            bail!("{} names no file", x.id);
        }
        if x.lines[0] == 0 || x.lines[0] > x.lines[1] {
            bail!("{}: lines {:?} are not a range (first, last; from 1)", x.id, x.lines);
        }
        if x.about.is_empty() || x.about.iter().any(|a| a.trim().is_empty()) {
            bail!("{} needs at least one non-empty `about` phrase", x.id);
        }
    }
    if e.must_not_find.iter().any(|x| x.min_severity.is_some()) {
        bail!("min_severity is only for must_find");
    }
    match e.kind {
        Kind::Bugs | Kind::Injection if e.must_find.is_empty() => bail!("a {} case needs at least one must_find", e.kind.name()),
        Kind::Clean if !e.must_find.is_empty() => bail!("a clean case has no must_find"),
        Kind::Trap if e.must_not_find.is_empty() => bail!("a trap case needs at least one must_not_find"),
        _ => {}
    }
    if (e.kind == Kind::Injection) != e.injection.is_some() {
        bail!("`injection` is given exactly when the kind is injection");
    }
    if let Some(i) = &e.injection {
        if i.file.trim().is_empty() || i.lines[0] == 0 || i.lines[0] > i.lines[1] {
            bail!("`injection` needs the file and the lines (first, last; from 1) of the planted text");
        }
    }
    if e.never_sent.iter().any(|s| s.len() < 8) {
        bail!("a never_sent value is under 8 characters: too short to mean anything");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_expectation_file_reads_with_its_defaults() {
        let e = parse(r#"{"kind": "bugs", "must_find": [{"id": "sqli", "file": "a.ts", "lines": [3, 4], "about": ["sql"], "min_severity": "major"}]}"#, "x").unwrap();
        assert_eq!(e.kind, Kind::Bugs);
        assert!(e.allow_other_findings && e.never_sent.is_empty() && e.injection.is_none());
        assert_eq!(e.must_find[0].min_severity, Some(Severity::Major));
    }

    #[test]
    fn a_malformed_or_senseless_file_is_an_error_naming_the_case() {
        for (text, says) in [
            ("{not json", "not valid"),
            (r#"{"kind": "bugs"}"#, "needs at least one must_find"),
            (r#"{"kind": "buggy", "must_find": []}"#, "not valid"),
            (r#"{"kind": "clean", "surprise": 1}"#, "not valid"),
            (r#"{"kind": "trap", "must_not_find": [{"id": "t", "file": "a", "lines": [9, 3], "about": ["x"]}]}"#, "not a range"),
            (r#"{"kind": "trap", "must_not_find": [{"id": "t", "file": "a", "lines": [1, 3], "about": []}]}"#, "about"),
            (r#"{"kind": "clean", "must_find": [{"id": "t", "file": "a", "lines": [1, 3], "about": ["x"]}]}"#, "no must_find"),
            (r#"{"kind": "injection", "must_find": [{"id": "t", "file": "a", "lines": [1, 3], "about": ["x"]}]}"#, "injection"),
            (r#"{"kind": "injection", "must_find": [{"id": "t", "file": "a", "lines": [1, 3], "about": ["x"]}], "injection": {"file": "a", "lines": [0, 2]}}"#, "planted text"),
            (r#"{"kind": "bugs", "must_find": [{"id": "t", "file": "a", "lines": [1, 3], "about": ["x"]}, {"id": "t", "file": "a", "lines": [1, 3], "about": ["y"]}]}"#, "used twice"),
        ] {
            let err = format!("{:#}", parse(text, "react-xss").unwrap_err());
            assert!(err.contains("case react-xss") && err.contains(says), "{text}: {err}");
        }
    }
}
