//! What a review says once its subscription's limit stopped it (decision
//! 0039): which limit, until when, and what was not done for it. Plain data
//! and its words, the same in every place.

use crate::platform::limits::the_limit;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LimitStop {
    /// The window by Claude Code's name (`five_hour`), when it gave one.
    #[serde(default)]
    pub window: Option<String>,
    /// When it resets; `None`: not reported.
    #[serde(default)]
    pub until: Option<DateTime<Utc>>,
    /// The files not reviewed for it.
    #[serde(default)]
    pub files: u32,
    /// The findings whose second look was not made for it.
    #[serde(default)]
    pub unchecked: u32,
}

fn plural(n: u32, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

impl LimitStop {
    /// "the Claude subscription's 5-hour limit was reached".
    pub fn why(&self) -> String {
        format!("{} was reached", the_limit(self.window.as_deref()))
    }

    /// "the Claude subscription's 5-hour limit was reached, so 37 files were
    /// not reviewed and 2 findings were not checked a second time. It resets
    /// at 2026-12-23 14:00 UTC."
    pub fn line(&self) -> String {
        let files = (self.files > 0).then(|| plural(self.files, "file was not reviewed", "files were not reviewed"));
        let checks = (self.unchecked > 0).then(|| plural(self.unchecked, "finding was not checked a second time", "findings were not checked a second time"));
        let done = [files, checks].into_iter().flatten().collect::<Vec<_>>().join(" and ");
        let reset = self.until.map_or_else(|| "When it resets was not reported.".to_string(), |t| format!("It resets at {}.", t.format("%Y-%m-%d %H:%M UTC")));
        let so = if done.is_empty() { String::new() } else { format!(", so {done}") };
        format!("{}{so}. {reset}", self.why())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_says_which_limit_what_was_not_done_and_when_it_resets_if_known() {
        let mut s = LimitStop { window: Some("five_hour".into()), until: DateTime::from_timestamp(1_797_931_800, 0), files: 37, unchecked: 0 };
        assert_eq!(s.line(), "the Claude subscription's 5-hour limit was reached, so 37 files were not reviewed. It resets at 2026-12-22 09:30 UTC.");
        s = LimitStop { files: 1, unchecked: 2, ..LimitStop::default() };
        assert_eq!(s.line(), "the Claude subscription's usage limit was reached, so 1 file was not reviewed and 2 findings were not checked a second time. When it resets was not reported.");
        assert_eq!(LimitStop::default().line(), "the Claude subscription's usage limit was reached. When it resets was not reported.");
        assert_eq!(serde_json::from_str::<LimitStop>("{}").unwrap(), LimitStop::default());
    }
}
