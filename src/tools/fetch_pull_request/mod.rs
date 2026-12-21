//! Tool: fetch a pull request to review from a git host.
//!
//! Its one job: turn "pull request #12 of owner/name" into what a review
//! needs: its unified diff, the head commit the diff is of, what was
//! compared in words, and the repository's own guidelines and root
//! `package.json` read at the base branch (never the head, so a change
//! cannot rewrite the rules it is reviewed by). For a follow-up review,
//! given an earlier head (a full commit id), the diff is only the commits
//! since it when the head descends from it (`GitHost::compare`) and the
//! base branch was not merged in since (`GitHost::merge_base` the same at
//! both heads), else the whole pull request with the reason (`Covered`).
//! In: a `GitHost`, `owner/name`, the number, where a repository keeps
//! its guidelines, and maybe an earlier head. Out: `FetchedPull`. It calls
//! no model; it costs four requests to the git host, and for a follow-up
//! five (history rewritten: the comparison's status, then the whole diff),
//! seven (the range: the status, two merge bases, the range's diff) or
//! eight (the base merged in: the same, then the whole diff).

mod fetch;

pub use fetch::{fetch, Covered, FetchedPull};

use crate::shared::types::Material;

pub const CATEGORY: Material = Material::Code;
pub const NAME: &str = "Fetch a pull request from a git host";
