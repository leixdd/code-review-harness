//! Tool: answer one reply to a finding posted on a pull request.
//!
//! Its one job: given a finding, the code around it now and the thread under
//! it, decide whether to answer, to withdraw the finding or to say nothing,
//! with a short text. In: an `Asked`, already redacted by the caller. Out:
//! an `Answered`; a withdrawal carries what the model quoted, checked here to
//! be in the code or in a person's message, or `None` when it was not. One
//! chat call, and one yes/no question to the decision model for a
//! withdrawal (`second_look`). What is done with the decision, which
//! findings may be withdrawn at all and the words posted are the caller's.
//! Everything shown is untrusted: marked blocks, closing markers
//! neutralised. Its instructions are in `prompts/`.

mod answer;
mod instructions;

pub use answer::{answer, request, second_look, second_request, Answered, Asked, Code, Decision, Evidence, Said, MAX_ANSWER_CHARS, MAX_MESSAGES};
pub use instructions::{withdraw_at, DECLARATION, QUESTION, SETTINGS, SHOWN, SYSTEM, TASK};

use crate::shared::types::Material;

pub const CATEGORY: Material = Material::Text;
pub const NAME: &str = "Answer a reply to a finding, or withdraw it";
