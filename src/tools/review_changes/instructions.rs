//! What this tool says about its instructions: its files, their required
//! placeholders and the committed text.

use crate::platform::prompts::{Declaration, FileKind, InstructionFile};

pub static SYSTEM: InstructionFile = InstructionFile { name: "system.md", placeholders: &[], built_in: include_str!("prompts/system.md"), kind: FileKind::Sent };
pub static TASK: InstructionFile = InstructionFile { name: "task.md", placeholders: &["guidelines", "diff"], built_in: include_str!("prompts/task.md"), kind: FileKind::Sent };

/// The context beyond the diff, sent only when there is some.
pub static CONTEXT: InstructionFile = InstructionFile { name: "context.md", placeholders: &["context"], built_in: include_str!("prompts/context.md"), kind: FileKind::Sent };

pub static DECLARATION: Declaration = Declaration { folder: "tools/review-changes", home: "src/tools/review_changes/prompts", files: &[&SYSTEM, &TASK, &CONTEXT] };
