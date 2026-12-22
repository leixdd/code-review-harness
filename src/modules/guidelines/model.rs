//! The guidelines module's JSON and pure logic: what a default file or a
//! repository's stored guidelines look like over the API, the checks on a
//! repository's name and on the stacks a preview names. The checks on a
//! text are the configuration's (`config::guidelines::check_text`), so the
//! module and a run never disagree on what can be sent.

use super::db::Stored;
use crate::config::guidelines::{as_sent, check_text, DefaultFile, MAX_CHARS};
use crate::platform::prompts::text_fingerprint;
use crate::shared::types::Stack;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// A text to save.
#[derive(Debug, Deserialize)]
pub struct NewText {
    pub text: String,
}

/// A default file as the API answers it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DefaultView {
    pub name: String,
    /// The heading it is sent under.
    pub label: String,
    /// The file's text as the server's files have it (comments left out).
    pub built_in: String,
    /// The override as stored, or `null`.
    pub text: Option<String>,
    pub overridden: bool,
    /// Whether the text a review is told differs from the file's.
    pub differs: bool,
    pub updated_at: Option<DateTime<Utc>>,
    /// Who stored it; `null`: not recorded.
    pub updated_by: Option<String>,
    /// The fingerprint of the text a review is told now (as recorded in a
    /// review's `guidelines.texts`), and of the file's.
    pub fingerprint: String,
    pub built_in_fingerprint: String,
    pub limit_chars: usize,
}

pub fn default_view(d: &DefaultFile, built_in: &str, stored: Option<&Stored>) -> DefaultView {
    let sent = stored.and_then(|s| as_sent(Some(d.name), &s.text));
    let in_force = sent.clone().unwrap_or_else(|| built_in.to_string());
    DefaultView {
        name: d.name.to_string(),
        label: d.label.clone(),
        built_in: built_in.to_string(),
        text: stored.map(|s| s.text.clone()),
        overridden: sent.is_some(),
        differs: in_force != built_in,
        updated_at: stored.map(|s| s.updated_at),
        updated_by: stored.and_then(|s| s.updated_by.clone()),
        fingerprint: text_fingerprint(&in_force),
        built_in_fingerprint: text_fingerprint(built_in),
        limit_chars: MAX_CHARS,
    }
}

/// What saving `raw` over the default file `name` does: refused with a
/// sentence, stored, or (the same text as the file's) the override removed.
#[derive(Debug, PartialEq)]
pub enum Save {
    Store,
    SameAsBuiltIn,
}

pub fn save_default(name: &str, raw: &str, built_in: &str) -> Result<Save, String> {
    let text = check_text(Some(name), raw)?;
    Ok(if text == built_in { Save::SameAsBuiltIn } else { Save::Store })
}

/// A repository's stored guidelines as the API answers them.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RepositoryView {
    pub repository: String,
    /// Whether it is connected in the code reviewer; `null` when that is
    /// not known (the code reviewer is off).
    pub connected: Option<bool>,
    pub text: Option<String>,
    pub stored: bool,
    pub updated_at: Option<DateTime<Utc>>,
    /// Who stored it; `null`: not recorded.
    pub updated_by: Option<String>,
    pub fingerprint: Option<String>,
    pub limit_chars: usize,
}

pub fn repository_view(repository: &str, connected: Option<bool>, stored: Option<&Stored>) -> RepositoryView {
    RepositoryView {
        repository: stored.map(|s| s.key.clone()).unwrap_or_else(|| repository.to_string()),
        connected,
        text: stored.map(|s| s.text.clone()),
        stored: stored.is_some(),
        updated_at: stored.map(|s| s.updated_at),
        updated_by: stored.and_then(|s| s.updated_by.clone()),
        fingerprint: stored.and_then(|s| as_sent(None, &s.text)).map(|t| text_fingerprint(&t)),
        limit_chars: MAX_CHARS,
    }
}

/// `owner/name` as GitHub spells a repository: letters, digits, `_`, `.`,
/// `-`; nothing that could be a path or an option.
pub fn repository_ok(name: &str) -> bool {
    let part = |p: &str| !p.is_empty() && p.len() <= 100 && p != "." && p != ".." && !p.starts_with('-') && p.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'));
    matches!(name.split_once('/'), Some((o, n)) if part(o) && part(n))
}

/// The stacks a preview names (`react,nextjs`), or a sentence naming the
/// known ones.
pub fn stacks(list: Option<&str>) -> Result<Vec<Stack>, String> {
    let mut out = Vec::new();
    for raw in list.unwrap_or("").split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let Some(s) = Stack::ALL.iter().find(|s| s.name() == raw.to_ascii_lowercase()) else {
            let known: Vec<&str> = Stack::ALL.iter().map(|s| s.name()).collect();
            return Err(format!("\"{raw}\" is not a stack the reviewer knows; the stacks are: {}.", known.join(", ")));
        };
        if !out.contains(s) {
            out.push(*s);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::guidelines::default_file;

    fn stored(text: &str) -> Stored {
        Stored { key: "react".into(), text: text.into(), updated_at: Utc::now(), updated_by: None }
    }

    #[test]
    fn a_default_file_says_whether_it_is_overridden_and_differs() {
        let d = default_file("react").unwrap();
        let v = default_view(&d, "- Built.", None);
        assert_eq!((v.overridden, v.differs, v.text.clone(), v.fingerprint == v.built_in_fingerprint), (false, false, None, true));
        let v = default_view(&d, "- Built.", Some(&stored("<!-- mine -->\n- Ours.")));
        assert_eq!((v.overridden, v.differs, v.text.as_deref()), (true, true, Some("<!-- mine -->\n- Ours.")));
        assert_ne!(v.fingerprint, v.built_in_fingerprint);
        assert_eq!(save_default("react", " - Built. ", "- Built."), Ok(Save::SameAsBuiltIn));
        assert_eq!(save_default("react", "- Other.", "- Built."), Ok(Save::Store));
        assert!(save_default("owasp", "", "- Built.").unwrap_err().contains("cannot be switched off"));
    }

    #[test]
    fn names_and_stacks_are_checked() {
        for ok in ["ann/shop", "a-b/c.d_e"] {
            assert!(repository_ok(ok), "{ok}");
        }
        for bad in ["ann", "ann/", "/shop", "ann/shop/x", "../etc", "ann/..", "a b/c", "ann/-x;rm", "ann/-x", "-x/shop", "ann/--help"] {
            assert!(!repository_ok(bad), "{bad}");
        }
        assert_eq!(stacks(Some("React, nextjs,react")).unwrap(), [Stack::React, Stack::NextJs]);
        assert_eq!(stacks(None).unwrap(), []);
        assert!(stacks(Some("cobol")).unwrap_err().starts_with("\"cobol\" is not a stack"));
    }
}
