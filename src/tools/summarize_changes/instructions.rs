//! What this tool says about its instructions: its files, their required
//! placeholders and the committed text.

use crate::platform::prompts::{Declaration, FileKind, InstructionFile};

pub static SYSTEM: InstructionFile = InstructionFile { name: "system.md", placeholders: &[], built_in: include_str!("prompts/system.md"), kind: FileKind::Sent };
pub static TASK: InstructionFile = InstructionFile { name: "task.md", placeholders: &["files", "diff"], built_in: include_str!("prompts/task.md"), kind: FileKind::Sent };

pub static DECLARATION: Declaration = Declaration { folder: "tools/summarize-changes", home: "src/tools/summarize_changes/prompts", files: &[&SYSTEM, &TASK] };
