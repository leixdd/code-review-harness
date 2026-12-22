//! Tool: say which new findings are the same kind as one a person turned
//! down in this repository ("we do not flag this here").
//!
//! Its one job: compare each finding of the reviewer with the repository's
//! learnings. First a filter with no model: a learning is a candidate when
//! its scope holds the finding's path and they share words or a tag, at
//! most `MAX_COMPARED` per finding. Then the decision model is asked one
//! yes/no question per finding and candidate; the same kind only at or above
//! the line in `prompts/settings.md`, and the learning with the highest
//! chance is the one named. With no decision model, only
//! the same title and tags count. In: findings, learnings (both already
//! redacted by the caller). Out: `LearningsApplied`. It removes nothing,
//! never holds back a critical finding, a secret or a known vulnerability,
//! and a question that gets no answer holds nothing back. No candidates, no
//! calls, no cost. Its instructions are in `prompts/`.

mod compare;
mod instructions;
#[cfg(test)]
mod measure;

pub use compare::{candidates, compare_all, eligible, request, ATTEMPTS, AT_ONCE, MAX_COMPARED};
pub use instructions::{same_at, DECLARATION, QUESTION, SETTINGS, SHOWN};

use crate::shared::types::Material;

pub const CATEGORY: Material = Material::Code;
pub const NAME: &str = "Compare findings with what the team dismissed";
