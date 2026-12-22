//! Layer 1, shared: plain data every tool may use, running git, a git
//! host's API, the sources of known vulnerabilities, and where a
//! repository's files come from (`sources`) and its names and definitions
//! (`symbols`), name patterns (`globs`), what a team turned down
//! (`learnings`), comparing short texts by their words (`words`), and what
//! a merge check says of a review (`merge_check`), and the thread under a
//! line comment (`threads`).

pub mod change_summary;
pub mod git;
pub mod github;
pub mod globs;
pub mod learnings;
pub mod merge_check;
pub mod sources;
pub mod symbols;
pub mod threads;
pub mod types;
pub mod vulns;
pub mod words;
