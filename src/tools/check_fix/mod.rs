//! Tool: decide whether an exact fix may be offered with one click.
//!
//! Its one job: say of a replacement a model proposed for a finding's
//! lines, or a person edited, whether it may be posted as a block the
//! author applies with one click, or why not (decision 0042). In: the
//! proposal, the finding's file and line, the files as reviewed (already
//! redacted), and a function that says whether lines hold a secret. Out:
//! an `ExactFix`, its original lines taken from the diff, or a
//! `FixDropped`. It calls no model and executes nothing; a fix it drops
//! costs the finding nothing.

mod check;
mod paths;

pub use check::{check, check_text, unfit_files, MAX_FIX_CHARS, MAX_FIX_LINES};

use crate::shared::types::Material;

pub const CATEGORY: Material = Material::Code;
pub const NAME: &str = "Decide whether an exact fix may be offered";
