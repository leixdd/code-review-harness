//! What this tool says about its instructions, and its one setting: the
//! chance from which a finding is the same kind as a dismissed one.

use crate::platform::prompts::{chance, clean, settings_items, Declaration, FileKind, InstructionFile, Prompts};

/// The decision model's yes/no question.
pub static QUESTION: InstructionFile = InstructionFile { name: "question.md", placeholders: &[], built_in: include_str!("prompts/question.md"), kind: FileKind::Sent };
/// What it is shown: the new finding and what the team turned down.
pub static SHOWN: InstructionFile = InstructionFile { name: "shown.md", placeholders: &["finding", "dismissed"], built_in: include_str!("prompts/shown.md"), kind: FileKind::Sent };
/// The line; never sent.
pub static SETTINGS: InstructionFile = InstructionFile { name: "settings.md", placeholders: &[], built_in: include_str!("prompts/settings.md"), kind: FileKind::Settings(validate) };

pub static DECLARATION: Declaration = Declaration { folder: "tools/match-learnings", home: "src/tools/match_learnings/prompts", files: &[&QUESTION, &SHOWN, &SETTINGS] };

const NAME: &str = "Same kind at";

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
        return Err(format!("\"{NAME}\" must be over 50%: an unsure answer never holds a finding back"));
    }
    Ok(line)
}

fn validate(text: &str) -> Result<(), String> {
    parse(text).map(|_| ())
}

/// The chance from which a finding is the same kind: the run's file, else
/// the committed one (the engine already replaced a file `validate` refused).
pub fn same_at(prompts: &Prompts) -> f64 {
    parse(prompts.text(&DECLARATION, &SETTINGS)).unwrap_or_else(|_| {
        let text = clean(SETTINGS.built_in).expect("the committed settings file is usable");
        parse(&text).expect("the committed settings file is valid")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_is_strict_and_a_file_that_would_hold_back_the_unsure_is_refused() {
        assert_eq!(same_at(&Prompts::built_in(&[&DECLARATION])), 0.85);
        assert_eq!(parse("## Settings\n\n- Same kind at: 0.9\n"), Ok(0.9));
        assert!(parse("## Settings\n\n- Same kind at: 50%\n").unwrap_err().contains("over 50%"));
        assert!(parse("## Settings\n\n- Same kind at: 85\n").is_err());
        assert!(parse("## Settings\n\n- Same at: 85%\n").unwrap_err().contains("not a setting"));
        assert!(parse("## Settings\n").is_err());
    }
}
