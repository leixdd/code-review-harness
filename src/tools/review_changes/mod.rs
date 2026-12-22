//! Tool: review a batch of changes with the chat model.
//!
//! Its one job: put one batch of a diff, with the review guidelines, to the
//! chat model and bring back findings that each point at a line the diff
//! shows. In: a batch of files, the guidelines text, and unchanged code
//! from the repository as context when there is some. Out: findings (file,
//! line, severity, title, comment, suggestion), the exact fixes proposed
//! with them when those are asked for, and how many proposals were
//! dropped for pointing nowhere. One chat call per batch (asked again, up
//! to three times, when the reply is empty or unreadable). Its instructions
//! are in `prompts/`.

mod instructions;
mod review;

pub use instructions::{CONTEXT, DECLARATION, EXACT_FIX, SYSTEM, TASK};
pub use review::{request, request_with_context, review, review_with_context, Reviewed, MAX_FINDINGS_PER_BATCH, SOURCE};

use crate::shared::types::Material;

pub const CATEGORY: Material = Material::Code;
pub const NAME: &str = "Review a batch of changes with the chat model";
