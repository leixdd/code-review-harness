//! Tool: fetch a pull request to review from a git host.
//!
//! Its one job: turn "pull request #12 of owner/name" into what a review
//! needs: its unified diff, the head commit the diff is of, what was
//! compared in words, and the repository's own guidelines and root
//! `package.json` read at the base branch (never the head, so a change
//! cannot rewrite the rules it is reviewed by). In: a `GitHost`,
//! `owner/name`, the number, and where a repository keeps its guidelines. Out: `FetchedPull`. It calls no model; it
//! costs four requests to the git host.

mod fetch;

pub use fetch::{fetch, FetchedPull};

use crate::shared::types::Material;

pub const CATEGORY: Material = Material::Code;
pub const NAME: &str = "Fetch a pull request from a git host";
