//! What this tool says about its instructions: the chat check's files, the
//! decision check's question and what it is shown, and its settings.

use super::settings::validate;
use crate::platform::prompts::{Declaration, FileKind, InstructionFile};

pub static SYSTEM: InstructionFile = InstructionFile { name: "system.md", placeholders: &[], built_in: include_str!("prompts/system.md"), kind: FileKind::Sent };
pub static TASK: InstructionFile = InstructionFile { name: "task.md", placeholders: &["finding", "diff"], built_in: include_str!("prompts/task.md"), kind: FileKind::Sent };
/// The decision model's yes/no question.
pub static QUESTION: InstructionFile = InstructionFile { name: "question.md", placeholders: &[], built_in: include_str!("prompts/question.md"), kind: FileKind::Sent };
/// What the decision model is shown: the finding and its hunk.
pub static SHOWN: InstructionFile = InstructionFile { name: "shown.md", placeholders: &["finding", "diff"], built_in: include_str!("prompts/shown.md"), kind: FileKind::Sent };
/// The context beyond the diff for one finding, sent only when there is
/// some: after the diff (chat), at the end of what the decision model is shown.
pub static CONTEXT: InstructionFile = InstructionFile { name: "context.md", placeholders: &["context"], built_in: include_str!("prompts/context.md"), kind: FileKind::Sent };
/// The exact fix proposed with the finding, sent only when there is one:
/// after the context.
pub static FIX: InstructionFile = InstructionFile { name: "fix.md", placeholders: &["fix"], built_in: include_str!("prompts/fix.md"), kind: FileKind::Sent };
/// The decision check's lines; never sent.
pub static SETTINGS: InstructionFile = InstructionFile { name: "settings.md", placeholders: &[], built_in: include_str!("prompts/settings.md"), kind: FileKind::Settings(validate) };

pub static DECLARATION: Declaration =
    Declaration { folder: "tools/check-finding", home: "src/tools/check_finding/prompts", files: &[&SYSTEM, &TASK, &QUESTION, &SHOWN, &SETTINGS, &CONTEXT, &FIX] };
