//! Tool: list the pull requests of a repository that are open.
//!
//! Its one job: list a repository's open pull requests, newest first,
//! drafts included and marked (whether one is reviewed by itself is the
//! repository's rule, not this tool's). In: a
//! `GitHost` and `owner/name`. Out: `Vec<PullRequest>`. It calls no model;
//! it costs one or more requests to the git host.

mod list;

pub use list::list;

use crate::shared::types::Material;

pub const CATEGORY: Material = Material::Code;
pub const NAME: &str = "List a repository's open pull requests";
