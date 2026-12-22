//! The conversation under one line comment of a pull request, as a git host
//! gives it (decision 0043): a comment, and the thread it is in. Plain data;
//! asking for it is `shared::github`'s. All text in it was written by
//! whoever can comment: untrusted, as a diff is.

use chrono::{DateTime, Utc};

/// A line comment on a pull request.
#[derive(Debug, Clone, PartialEq)]
pub struct ReviewComment {
    /// The host's id of it.
    pub id: i64,
    /// The first comment of the thread, when this one answers it.
    pub in_reply_to: Option<i64>,
    pub pull: u64,
    pub path: String,
    /// The line it was written on.
    pub line: Option<u32>,
    pub body: String,
    pub author: String,
    pub author_is_bot: bool,
    /// What the author is to the repository, in GitHub's words (`OWNER`,
    /// `MEMBER`, `COLLABORATOR`, `CONTRIBUTOR`, `NONE`, ...).
    pub association: String,
    pub html_url: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl ReviewComment {
    /// Whether the host says its author can write to the repository.
    pub fn from_a_writer(&self) -> bool {
        writes(&self.association)
    }
}

/// The associations of people who can write to a repository.
pub fn writes(association: &str) -> bool {
    matches!(association, "OWNER" | "MEMBER" | "COLLABORATOR")
}

/// One message of a thread.
#[derive(Debug, Clone, PartialEq)]
pub struct ThreadMessage {
    pub id: i64,
    pub author: String,
    pub author_is_bot: bool,
    pub body: String,
}

/// A thread now.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Thread {
    pub resolved: bool,
    /// Its line at the pull request's head now; `None` once the line is no
    /// longer in the change ("outdated").
    pub line: Option<u32>,
    /// The last messages, the oldest first.
    pub messages: Vec<ThreadMessage>,
}

/// What was new among a repository's line comments.
#[derive(Debug, Clone, PartialEq)]
pub enum Heard {
    /// Nothing since the last time it was asked with this tag.
    Unchanged,
    /// The comments written or edited since, the oldest change first, and
    /// the tag to ask with next time.
    New(Vec<ReviewComment>, Option<String>),
}
