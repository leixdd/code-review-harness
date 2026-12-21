//! What this tool says about its instructions.

use crate::platform::prompts::{Declaration, InstructionFile};

pub static SYSTEM: InstructionFile = InstructionFile { name: "system.md", placeholders: &[], built_in: include_str!("prompts/system.md") };
pub static TASK: InstructionFile = InstructionFile { name: "task.md", placeholders: &["finding", "diff"], built_in: include_str!("prompts/task.md") };

pub static DECLARATION: Declaration = Declaration { folder: "tools/check-finding", home: "src/tools/check_finding/prompts", files: &[&SYSTEM, &TASK] };
