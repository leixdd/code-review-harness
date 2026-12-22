//! The learnings module's JSON and pure logic: what may be sent, the
//! checks on it, a learning as the API answers it and as a run reads it.

use super::db::Row;
use super::{Applied, Found};
use crate::shared::learnings::{check_scope, Learning, MAX_REASON};
use crate::shared::types::{cwe_id, owasp_id, Finding};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const MAX_TITLE: usize = 300;
pub const MAX_COMMENT: usize = 4_000;
const MAX_FILE: usize = 1_000;

/// The tool whose findings can be turned down: the reviewer. What the
/// secret and dependency scans find is never held back.
const REVIEWER: &str = "review-changes";

/// What `POST /api/learnings` takes: a finding of a review (`review_id`,
/// `finding_id`; its text is read on the server), or one typed by hand
/// (`repository`, `title`, and optionally `comment`, `owasp`, `cwe`).
#[derive(Debug, Default, Deserialize)]
pub struct NewLearning {
    pub review_id: Option<Uuid>,
    pub finding_id: Option<String>,
    pub repository: Option<String>,
    pub title: Option<String>,
    pub comment: Option<String>,
    pub owasp: Option<String>,
    pub cwe: Option<String>,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub scope: String,
}

/// What `PUT /api/learnings/{id}` takes: each optional, at least one.
#[derive(Debug, Default, Deserialize)]
pub struct Change {
    pub reason: Option<String>,
    pub scope: Option<String>,
    pub enabled: Option<bool>,
}

/// A checked learning, ready to be stored.
#[derive(Debug, Clone, PartialEq)]
pub struct New {
    pub repository: String,
    pub title: String,
    pub comment: String,
    pub file: String,
    pub severity: Option<String>,
    pub tool: Option<String>,
    pub owasp: Option<String>,
    pub cwe: Option<String>,
    pub reason: String,
    pub scope: String,
    /// The review and the finding it was made from.
    pub from: Option<(Uuid, String)>,
}

/// A learning as the API answers it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct View {
    pub id: Uuid,
    pub repository: String,
    pub title: String,
    pub comment: String,
    pub file: String,
    pub severity: Option<String>,
    pub tool: Option<String>,
    pub owasp: Option<String>,
    pub cwe: Option<String>,
    pub reason: String,
    pub scope: String,
    pub enabled: bool,
    pub review_id: Option<Uuid>,
    pub finding_id: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// Findings it held back in the finished reviews, and critical ones it
    /// only labelled; `null` while the code reviewer is off.
    pub held_back: Option<i64>,
    pub labelled: Option<i64>,
    /// When it last did either, and in which review.
    pub last_applied_at: Option<DateTime<Utc>>,
    pub last_review_id: Option<Uuid>,
}

/// `applied`: what the learnings did, `None` when that is not known.
pub fn view(r: Row, applied: Option<&[Applied]>) -> View {
    let id = r.id.to_string();
    let did = applied.and_then(|a| a.iter().find(|a| a.learning == id));
    let count = |n: Option<i64>| applied.map(|_| n.unwrap_or(0));
    View {
        id: r.id,
        repository: r.repository,
        title: r.title,
        comment: r.comment,
        file: r.file,
        severity: r.severity,
        tool: r.tool,
        owasp: r.owasp,
        cwe: r.cwe,
        reason: r.reason,
        scope: r.scope,
        enabled: r.enabled,
        review_id: r.review_id,
        finding_id: r.finding_id,
        created_at: r.created_at,
        updated_at: r.updated_at,
        held_back: count(did.map(|a| a.held_back)),
        labelled: count(did.map(|a| a.labelled)),
        last_applied_at: did.map(|a| a.last_at),
        last_review_id: did.map(|a| a.last_review),
    }
}

/// A learning as a run reads it.
pub fn learning(r: Row) -> Learning {
    Learning { id: r.id.to_string(), title: r.title, comment: r.comment, file: r.file, owasp: r.owasp, cwe: r.cwe, reason: r.reason, scope: r.scope }
}

pub fn repository_ok(name: &str) -> bool {
    let part = |p: &str| (1..=100).contains(&p.len()) && p != "." && p != ".." && p.chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c));
    name.split_once('/').is_some_and(|(o, n)| part(o) && part(n))
}

pub fn reason(raw: &str) -> Result<String, String> {
    let text = raw.trim();
    // Postgres holds no NUL.
    if text.contains('\0') {
        return Err("The reason holds a character that cannot be stored.".into());
    }
    match text.chars().count() {
        n if n > MAX_REASON => Err(format!("The reason is {n} characters long; it may be at most {MAX_REASON}.")),
        _ => Ok(text.to_string()),
    }
}

fn clipped(text: &str, max: usize) -> String {
    text.trim().chars().filter(|c| *c != '\0').take(max).collect()
}

/// Why a finding cannot be turned down, if it cannot.
pub fn refused(f: &Finding) -> Option<&'static str> {
    (f.source != REVIEWER).then_some("A secret or a known vulnerability is never held back, so it cannot be dismissed for the repository. Fix it, or leave it out when posting.")
}

/// A finding turned down. Its text is the review's, never the request's.
/// Each error is a sentence.
pub fn from_finding(review: Uuid, found: Found, finding: Finding, n: &NewLearning) -> Result<New, String> {
    let Some(repository) = found.repository else {
        return Err("This review is not of a pull request, so there is no repository to remember this for.".into());
    };
    if let Some(why) = refused(&finding) {
        return Err(why.into());
    }
    let title = clipped(&finding.title, MAX_TITLE);
    Ok(New {
        repository,
        title: if title.is_empty() { "(no title)".into() } else { title },
        comment: clipped(&finding.comment, MAX_COMMENT),
        file: clipped(&finding.file, MAX_FILE),
        severity: Some(finding.severity.name().to_string()),
        tool: Some(finding.source),
        // Stored ids are checked again: the review's JSON is not trusted.
        owasp: finding.owasp.as_deref().and_then(owasp_id),
        cwe: finding.cwe.as_deref().and_then(cwe_id),
        reason: reason(&n.reason)?,
        scope: check_scope(&n.scope)?,
        from: Some((review, finding.id)),
    })
}

/// One typed by hand for `repository` (already found among the connected).
pub fn by_hand(repository: String, n: &NewLearning) -> Result<New, String> {
    let long = |what: &str, text: &str, max: usize| match text.chars().count() {
        _ if text.contains('\0') => Err(format!("The {what} holds a character that cannot be stored.")),
        c if c > max => Err(format!("The {what} is {c} characters long; it may be at most {max}.")),
        _ => Ok(text.to_string()),
    };
    let title = long("title", n.title.as_deref().unwrap_or_default().trim(), MAX_TITLE)?;
    if title.is_empty() {
        return Err("Give a title: the kind of finding not to report, in a few words.".into());
    }
    let given = |t: &Option<String>| t.as_deref().map(str::trim).filter(|t| !t.is_empty()).map(str::to_owned);
    let owasp = given(&n.owasp).map(|t| owasp_id(&t).ok_or("The OWASP category must be one of the Top 10's ids, such as A05.")).transpose()?;
    let cwe = given(&n.cwe).map(|t| cwe_id(&t).ok_or("The CWE must be an id such as CWE-79.")).transpose()?;
    Ok(New {
        repository,
        title,
        comment: long("comment", n.comment.as_deref().unwrap_or_default().trim(), MAX_COMMENT)?,
        file: String::new(),
        severity: None,
        tool: None,
        owasp,
        cwe,
        reason: reason(&n.reason)?,
        scope: check_scope(&n.scope)?,
        from: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_findings_tags_are_stored_as_the_table_takes_them() {
        let f = |owasp: &str| Finding { id: "f-1".into(), file: "a.ts".into(), line: 1, severity: crate::shared::types::Severity::Major, title: "T".into(), comment: "c".into(), suggestion: None, source: REVIEWER.into(), check: None, owasp: Some(owasp.into()), cwe: Some("CWE-89".into()) };
        let new = |owasp: &str| from_finding(Uuid::nil(), Found { repository: Some("a/b".into()), finding: None }, f(owasp), &NewLearning::default()).unwrap();
        // The edition is added, or the tag is left out: never a value the table refuses.
        assert_eq!((new("A05").owasp.as_deref(), new("A05:2025").owasp.as_deref(), new("A05:2017").owasp), (Some("A05:2025"), Some("A05:2025"), None));
    }

    #[test]
    fn a_change_and_a_hand_typed_one_are_checked() {
        assert!(repository_ok("ann/shop.js") && !repository_ok("ann") && !repository_ok("ann/..") && !repository_ok("a/b/c") && !repository_ok("a b/c"));
        assert_eq!(reason("  x \n"), Ok("x".into()));
        assert!(reason(&"é".repeat(501)).unwrap_err().contains("501 characters"));
        assert!(reason("a\0b").is_err());
        let n = |title: &str| NewLearning { title: Some(title.into()), ..Default::default() };
        assert_eq!(by_hand("a/b".into(), &n(" T ")).unwrap().title, "T");
        assert!(by_hand("a/b".into(), &n(&"x".repeat(301))).unwrap_err().contains("at most 300"));
        assert!(by_hand("a/b".into(), &NewLearning { owasp: Some("A99".into()), ..n("T") }).is_err());
    }
}
