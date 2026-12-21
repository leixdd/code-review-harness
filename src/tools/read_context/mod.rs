//! Tool: read the unchanged code a batch of changes needs.
//!
//! Its one job: from a repository's index (`shared::symbols`, built by
//! `index_repository`) and its files, choose the unchanged code a reviewer
//! would open beside a batch of the diff: the definition each hunk is in
//! when the hunk does not show all of it, the definition of each name an
//! added line uses when exactly one definition matches (or exactly one in
//! the same file or folder), and the files that import a dependency a
//! manifest in the batch adds. Pieces are deduplicated, ordered by file
//! then line, numbered, and kept within a budget (the closest to the change
//! win; how many were left out is said). Files the diff would leave out
//! (secrets, lock files, vendored code) are never read. In: a batch, the
//! index, the files, a budget in characters. Out: a `Context` whose lines
//! the run redacts like the diff before any model sees them. It calls no
//! model (decision 0027).

mod context;
mod deps;

pub use context::{context, for_finding, names, Context, Piece, DEFAULT_BUDGET_CHARS, FINDING_BUDGET_CHARS};

use crate::shared::types::Material;

pub const CATEGORY: Material = Material::Code;
pub const NAME: &str = "Read the unchanged code a batch of changes needs";
