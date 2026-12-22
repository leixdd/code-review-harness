//! Tool: split a unified diff into parts a model can review.
//!
//! Its one job: parse git's unified diff into files and hunks with line
//! numbers, leave out what should not or cannot be reviewed (binary,
//! deleted, generated and lock files, files that usually hold secrets), and
//! group the rest into batches under a size budget, splitting a large file
//! by hunk. For a review with a ceiling it also puts the files in order of
//! risk (`rank`). In: diff text, a budget in characters. Out: batches and the
//! skipped files with the reason for each. It calls no model.

mod parse;
mod plan;
mod rank;

pub use parse::{parse, parse_whole};
pub use plan::{plan, Plan, DEFAULT_BATCH_CHARS};
pub use rank::{rank, Facts};

use crate::shared::types::Material;

pub const CATEGORY: Material = Material::Code;
pub const NAME: &str = "Split a unified diff into reviewable batches";
