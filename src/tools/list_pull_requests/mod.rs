//! Tool: list the pull requests of a repository that are open for review.
//!
//! Its one job: say which of a repository's pull requests a reviewer
//! should see: the open ones that are not drafts, newest first. In: a
//! `GitHost` and `owner/name`. Out: `Vec<PullRequest>`. It calls no model;
//! it costs one or more requests to the git host.

mod list;

pub use list::{list, open_for_review};

use crate::shared::types::Material;

pub const CATEGORY: Material = Material::Code;
pub const NAME: &str = "List a repository's pull requests open for review";
