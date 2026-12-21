//! The review guidelines of a run. Three sources, the first that exists
//! wins: the ones given with the request, the repository's own file, the
//! built-in defaults for the stacks detected. When the defaults are used
//! the run says so, and how to override them.

use crate::platform::prompts::{Declaration, FileKind, InstructionFile, Prompts};
use crate::shared::types::{GuidelinesSource, GuidelinesUsed, Stack, OWASP_EDITION};

/// Where a repository keeps its own guidelines. It is read from the base
/// revision, so a change under review cannot rewrite the rules it is
/// reviewed by.
pub const REPO_FILE: &str = ".reviewer/guidelines.md";

/// Guidelines longer than this are cut (they are sent with every batch).
pub const MAX_CHARS: usize = 20_000;

macro_rules! file {
    ($name:literal) => {
        InstructionFile { name: concat!($name, ".md"), placeholders: &[], built_in: include_str!(concat!("guidelines/", $name, ".md")), kind: FileKind::Sent }
    };
}

pub static GENERAL: InstructionFile = file!("general");
/// The OWASP Top 10, which every review gets after the general ones.
pub static OWASP: InstructionFile = file!("owasp");
static TYPESCRIPT: InstructionFile = file!("typescript");
static REACT: InstructionFile = file!("react");
static NEXTJS: InstructionFile = file!("nextjs");
static RUST: InstructionFile = file!("rust");
static PYTHON: InstructionFile = file!("python");

pub static GUIDELINES: Declaration =
    Declaration { folder: "guidelines", home: "src/config/guidelines", files: &[&GENERAL, &OWASP, &TYPESCRIPT, &REACT, &NEXTJS, &RUST, &PYTHON] };

fn file_for(stack: Stack) -> &'static InstructionFile {
    match stack {
        Stack::TypeScript => &TYPESCRIPT,
        Stack::React => &REACT,
        Stack::NextJs => &NEXTJS,
        Stack::Rust => &RUST,
        Stack::Python => &PYTHON,
    }
}

fn cut(text: &str) -> String {
    let text = text.trim();
    if text.chars().count() > MAX_CHARS {
        text.chars().take(MAX_CHARS).collect()
    } else {
        text.to_string()
    }
}

fn list(items: &[&str]) -> String {
    match items {
        [] => String::new(),
        [one] => one.to_string(),
        [most @ .., last] => format!("{} and {last}", most.join(", ")),
    }
}

/// The guidelines text for the run, and where it came from.
/// `from_request`: given with the request. `from_repo`: the repository's
/// own file, when there is a checkout and it has one. `has_repo`: whether
/// there is a checkout at all (a pasted diff has none).
pub fn resolve(prompts: &Prompts, from_request: Option<&str>, from_repo: Option<&str>, stacks: &[Stack], has_repo: bool) -> (String, GuidelinesUsed) {
    let labels: Vec<String> = stacks.iter().map(|s| s.label().to_string()).collect();
    let given = |text: Option<&str>| text.map(cut).filter(|t| !t.is_empty());
    if let Some(text) = given(from_request) {
        return (text, GuidelinesUsed { source: GuidelinesSource::Request, stacks: labels, defaults: vec![], notice: None });
    }
    if let Some(text) = given(from_repo) {
        return (text, GuidelinesUsed { source: GuidelinesSource::Repository, stacks: labels, defaults: vec![], notice: None });
    }
    let mut text = format!("General:\n{}\n\nSecurity (OWASP Top 10, {OWASP_EDITION} edition):\n{}", prompts.text(&GUIDELINES, &GENERAL), prompts.text(&GUIDELINES, &OWASP));
    let mut defaults = vec!["general".to_string(), "owasp".to_string()];
    for stack in stacks {
        text.push_str(&format!("\n\n{}:\n{}", stack.label(), prompts.text(&GUIDELINES, file_for(*stack))));
        defaults.push(stack.name().to_string());
    }
    let label_refs: Vec<&str> = labels.iter().map(String::as_str).collect();
    let used = if stacks.is_empty() {
        "the general default guidelines and the OWASP Top 10 were used (no known stack was detected)".to_string()
    } else {
        format!("the default guidelines for {} were used, with the general ones and the OWASP Top 10", list(&label_refs))
    };
    let notice = if has_repo {
        format!("This repository has no review guidelines of its own, so {used}. To override them, add {REPO_FILE} to the repository's base branch, or give guidelines with the request.")
    } else {
        format!("No review guidelines were given, so {used}. To override them, give guidelines with the request.")
    };
    (text, GuidelinesUsed { source: GuidelinesSource::Default, stacks: labels, defaults, notice: Some(notice) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::run_prompts;

    #[test]
    fn the_request_wins_then_the_repository_then_the_defaults() {
        let p = run_prompts::built_in();
        let stacks = [Stack::TypeScript, Stack::React, Stack::NextJs];
        let (text, used) = resolve(&p, Some(" Ours. "), Some("Theirs."), &stacks, true);
        assert_eq!((text.as_str(), used.source, used.notice), ("Ours.", GuidelinesSource::Request, None));
        let (text, used) = resolve(&p, Some("  "), Some("Theirs."), &stacks, true);
        assert_eq!((text.as_str(), used.source), ("Theirs.", GuidelinesSource::Repository));
        assert_eq!(used.stacks, ["JavaScript/TypeScript", "React", "Next.js"]);

        let (text, used) = resolve(&p, None, None, &stacks, true);
        assert_eq!(used.source, GuidelinesSource::Default);
        assert_eq!(used.defaults, ["general", "owasp", "typescript", "react", "nextjs"]);
        assert!(text.contains("Server actions and route handlers") && text.contains("Hooks called conditionally") && text.starts_with("General:"));
        // The OWASP Top 10 comes after the general ones, before the stacks.
        let at = |s: &str| text.find(s).unwrap_or_else(|| panic!("{s} is missing"));
        assert!(at("General:") < at("Security (OWASP Top 10, 2025 edition):") && at("A01 Broken Access Control") < at("A10 Mishandling of Exceptional Conditions"));
        assert!(at("A10 Mishandling of Exceptional Conditions") < at("JavaScript/TypeScript:"));
        // The file names the ten categories of the edition the tags use, in order.
        for (n, name) in crate::shared::types::OWASP_TOP_10 {
            assert!(text.contains(&format!("- {n} {name}:")), "{n} {name}");
        }
        assert!(!text.contains("<!--"));
        assert_eq!(
            used.notice.unwrap(),
            "This repository has no review guidelines of its own, so the default guidelines for JavaScript/TypeScript, React and Next.js were used, with the general ones and the OWASP Top 10. To override them, add .reviewer/guidelines.md to the repository's base branch, or give guidelines with the request."
        );
    }

    #[test]
    fn with_no_stack_and_no_checkout_the_general_defaults_are_used_and_said() {
        let (text, used) = resolve(&run_prompts::built_in(), None, None, &[], false);
        assert_eq!(used.defaults, ["general", "owasp"]);
        assert!(!text.contains("React") && text.contains("A05 Injection"));
        assert!(used.notice.unwrap().starts_with("No review guidelines were given, so the general default guidelines and the OWASP Top 10 were used"));
    }
}
