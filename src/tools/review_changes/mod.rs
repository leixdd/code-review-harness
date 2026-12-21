//! Tool: review a batch of changes with the chat model.
//!
//! Its one job: put one batch of a diff, with the review guidelines, to the
//! chat model and bring back findings that each point at a line the diff
//! shows. In: a batch of files, the guidelines text. Out: findings (file,
//! line, severity, title, comment, suggestion) and how many proposals were
//! dropped for pointing nowhere. One chat call per batch (asked again, up
//! to three times, when the reply is empty or unreadable). Its instructions
//! are in `prompts/`.

mod instructions;
mod review;

pub use instructions::{DECLARATION, SYSTEM, TASK};
pub use review::{request, review, Reviewed, MAX_FINDINGS_PER_BATCH, SOURCE};

use crate::shared::types::Material;

pub const CATEGORY: Material = Material::Code;
pub const NAME: &str = "Review a batch of changes with the chat model";
