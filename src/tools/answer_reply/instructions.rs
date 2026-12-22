//! What this tool says about its instructions, and its one setting: the
//! chance from which the second look takes a withdrawal.

use crate::platform::prompts::{chance, clean, settings_items, Declaration, FileKind, InstructionFile, Prompts};

pub static SYSTEM: InstructionFile = InstructionFile { name: "system.md", placeholders: &[], built_in: include_str!("prompts/system.md"), kind: FileKind::Sent };
pub static TASK: InstructionFile = InstructionFile { name: "task.md", placeholders: &["finding", "code", "thread"], built_in: include_str!("prompts/task.md"), kind: FileKind::Sent };
/// The decision model's yes/no question, and what it is shown.
pub static QUESTION: InstructionFile = InstructionFile { name: "question.md", placeholders: &[], built_in: include_str!("prompts/question.md"), kind: FileKind::Sent };
pub static SHOWN: InstructionFile = InstructionFile { name: "shown.md", placeholders: &["finding", "code", "thread", "reason"], built_in: include_str!("prompts/shown.md"), kind: FileKind::Sent };
/// The line; never sent.
pub static SETTINGS: InstructionFile = InstructionFile { name: "settings.md", placeholders: &[], built_in: include_str!("prompts/settings.md"), kind: FileKind::Settings(validate) };

pub static DECLARATION: Declaration = Declaration { folder: "tools/answer-reply", home: "src/tools/answer_reply/prompts", files: &[&SYSTEM, &TASK, &QUESTION, &SHOWN, &SETTINGS] };

const NAME: &str = "Withdraw at";

fn parse(text: &str) -> Result<f64, String> {
    let mut line = None;
    for (key, value) in settings_items(text)? {
        if !key.eq_ignore_ascii_case(NAME) {
            return Err(format!("\"{key}\" under \"## Settings\" is not a setting (it is {NAME})"));
        }
        line = Some(chance(&value, &key)?);
    }
    let line = line.ok_or_else(|| format!("\"{NAME}\" is missing under \"## Settings\""))?;
    if line <= 0.5 {
        return Err(format!("\"{NAME}\" must be over 50%: an unsure answer never withdraws a finding"));
    }
    Ok(line)
}

fn validate(text: &str) -> Result<(), String> {
    parse(text).map(|_| ())
}

/// The chance from which a withdrawal is taken: the run's file, else the
/// committed one (the engine already replaced a file `validate` refused).
pub fn withdraw_at(prompts: &Prompts) -> f64 {
    parse(prompts.text(&DECLARATION, &SETTINGS)).unwrap_or_else(|_| {
        let text = clean(SETTINGS.built_in).expect("the committed settings file is usable");
        parse(&text).expect("the committed settings file is valid")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_is_over_a_half_or_the_file_is_refused() {
        assert_eq!(withdraw_at(&Prompts::built_in(&[&DECLARATION])), 0.8);
        assert!(parse("## Settings\n\n- Withdraw at: 50%\n").unwrap_err().contains("over 50%"));
        assert!(parse("## Settings\n\n- Withdraw: 80%\n").unwrap_err().contains("not a setting"));
        assert!(parse("## Settings\n").is_err());
    }
}
