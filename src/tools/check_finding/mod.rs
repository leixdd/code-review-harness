//! Tool: check a finding against the code it points at.
//!
//! Its one job: take a second, sceptical look at one finding and label it
//! confirmed, unsure or rejected. Two ways, chosen by the pipeline
//! (`CheckWith`): the decision model (one yes/no question, the chance that
//! the finding is real, the verdict from the lines in `prompts/settings.md`,
//! its reasoning when it was unsure) or the chat model (a verdict, its
//! confidence and its reason in its own words). In: a finding and the file
//! part it points at, and unchanged code from the repository as context
//! when there is some (`prompts/context.md`). Out: a `Check`. Four at a time. It only labels: a
//! finding is never removed because of it, and a check that cannot be made
//! is `not_checked`. Its instructions are in `prompts/`.

mod check;
mod decide;
mod instructions;
mod settings;

pub use check::{check_all, check_all_with, check_all_with_context, request, request_with_context, CheckUsage, CheckWith, Contexts, AT_ONCE};
pub use decide::{decision_request, decision_request_with_context, numeric_reason, verdict, DecisionRequest, DECISION_ATTEMPTS};
pub use instructions::{CONTEXT, DECLARATION, QUESTION, SETTINGS, SHOWN, SYSTEM, TASK};
pub use settings::{built_in as built_in_settings, lines_problem, settings, with_lines, DecisionSettings};

use crate::shared::types::Material;

pub const CATEGORY: Material = Material::Code;
pub const NAME: &str = "Check a finding against the code it points at";
