//! Tool: fetch a diff from a git checkout.
//!
//! Its one job: turn "this repository, against this base" into unified diff
//! text. In: a checkout's path, a base branch or commit, optionally a head.
//! Out: the diff and what was compared, in words. It calls no model and
//! costs nothing. With a head it compares `base...head` (what the head
//! added since it left the base); without one, the working tree against
//! the point it left the base, so uncommitted edits to tracked files are
//! included and untracked files are not.

mod diff;

pub use diff::{fetch, Fetched, MAX_DIFF_BYTES};

use crate::shared::types::Material;

pub const CATEGORY: Material = Material::Code;
pub const NAME: &str = "Fetch a diff from a git checkout";
