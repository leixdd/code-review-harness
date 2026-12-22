//! Tool: post a finished review to its pull request as comments.
//!
//! Its one job: turn a `Review` into the words of one pull request review
//! (`draft`: a summary, and one comment on the line of each finding the
//! check did not reject and no rule holds back, at most 30) and send it (`send`: one review that
//! only comments; never approves or requests changes). `hold_back` says
//! which findings the repository's rules keep out of it, and why; the
//! summary says how many (`held_back_line`). Nothing the model
//! or the repository wrote can mention a person or inject HTML: mentions
//! are broken and `<` escaped. When the host refuses the line comments
//! (a line it does not show), it is sent again without one-click blocks,
//! if it had any, and then with every comment in the summary instead. In: a `Review`; then a `GitHost`, `owner/name`, the
//! number, the reviewed commit and the draft (as drafted or as a person
//! edited it). Out: `Draft`; `Posted`. It calls no
//! model; it costs one to three requests to the git host.

mod draft;
mod section;
mod send;

pub use draft::{draft, held_back_line, hold_back, neutralise, with_held_back, Draft, DraftComment, DraftFix, HeldComment, MAX_INLINE};
pub use section::{Section, MAX_SECTION_CHARS};
pub use send::{send, Posted};

use crate::shared::types::Material;

pub const CATEGORY: Material = Material::Code;
pub const NAME: &str = "Post a review to its pull request as comments";
