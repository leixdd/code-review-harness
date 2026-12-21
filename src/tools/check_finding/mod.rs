//! Tool: check a finding against the code it points at.
//!
//! Its one job: take a second, sceptical look at one finding with the chat
//! model and label it confirmed, unsure or rejected, with the checker's
//! confidence and its reason in its own words. In: a finding and the file
//! part it points at. Out: a `Check`. One chat call per finding, four at a
//! time. It only labels: a finding is never removed because of it, and a
//! check that cannot be made is `not_checked`. Its instructions are in
//! `prompts/`.

mod check;
mod instructions;

pub use check::{check_all, request, AT_ONCE};
pub use instructions::{DECLARATION, SYSTEM, TASK};

use crate::shared::types::Material;

pub const CATEGORY: Material = Material::Code;
pub const NAME: &str = "Check a finding against the code it points at";
