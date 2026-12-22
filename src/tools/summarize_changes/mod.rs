//! Tool: summarise a change for the person about to read it.
//!
//! Its one job: say in a few sentences what a change does, and in one short
//! line per file or group of files what was done there, in the order to
//! read them. In: the change's files, already redacted by the caller, and
//! the paths the repository ignores. `choose` puts them in order (most
//! changed lines first; deleted, then generated and lock files last, by
//! name only) within one request's budget and keeps account of what was
//! left out; `summarize` asks the chat model once, never again. Out: a
//! `ChangeSummary`; an error when no usable answer came. It judges
//! nothing and no finding depends on it. One chat call. Its instructions
//! are in `prompts/`.

mod choose;
mod instructions;
mod summary;

pub use choose::{choose, Shown, BUDGET_CHARS};
pub use instructions::{DECLARATION, SYSTEM, TASK};
pub use summary::{request, summarize, MAX_LINES, MAX_OVERVIEW_CHARS, MAX_WHAT_CHARS};

use crate::shared::types::Material;

pub const CATEGORY: Material = Material::Text;
pub const NAME: &str = "Summarise what a change does, file by file";
