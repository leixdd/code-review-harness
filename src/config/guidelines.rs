//! The review guidelines of a run. Four sources, the first that exists
//! wins: the ones given with the request, the repository's own file, the
//! guidelines stored on the server for the repository (the guidelines
//! module's page), the defaults for the stacks detected (each default file
//! replaced by the owner's override when there is one). When the defaults
//! are used the run says so, and how to override them. What a run used is
//! recorded: the source, the default files overridden and a fingerprint of
//! each text (decision 0031).
//!
//! The server's stored guidelines reach a run through `Store`, which the
//! shell puts in the run's `Config` when the guidelines module is on; the
//! run reads it once, when it starts. The CLI has no database: it uses the
//! files.

use crate::platform::prompts::{clean, text_fingerprint, Declaration, FileKind, InstructionFile, Prompts};
use crate::shared::types::{neutralise_tag, GuidelinesSource, GuidelinesUsed, Stack, TextUsed, OWASP_EDITION};
use std::collections::BTreeMap;

/// Where a repository keeps its own guidelines. It is read from the base
/// revision, so a change under review cannot rewrite the rules it is
/// reviewed by.
pub const REPO_FILE: &str = ".reviewer/guidelines.md";

/// Guidelines longer than this are cut (they are sent with every batch);
/// an override longer than this is refused.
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

/// The guidelines the owner keeps on the server, as a run reads them when
/// it starts.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Overrides {
    /// A default file's name (`general`, `owasp`, `react`, ...) and the text
    /// that replaces it, as stored (checked with `check_text` when saved).
    pub defaults: BTreeMap<String, String>,
    /// The guidelines stored for the repository under review (a pull
    /// request's), used only when it has no `.reviewer/guidelines.md`.
    pub repository: Option<String>,
}

/// Where a run reads the stored guidelines: the guidelines module's tables,
/// handed over by the shell. Called once per run, from the run's own
/// (blocking) thread. `repository`: the pull request's `owner/name`, if
/// the run is of one.
pub trait Store: Send + Sync + std::fmt::Debug {
    fn read(&self, repository: Option<&str>) -> anyhow::Result<Overrides>;
}

/// A default file, as the guidelines page lists it.
#[derive(Debug, Clone)]
pub struct DefaultFile {
    /// `general`, `owasp`, or a stack's name.
    pub name: &'static str,
    /// The heading it is sent under.
    pub label: String,
    pub file: &'static InstructionFile,
}

/// Every default file, in the order a review sends them.
pub fn default_files() -> Vec<DefaultFile> {
    let mut all = vec![
        DefaultFile { name: "general", label: "General".into(), file: &GENERAL },
        DefaultFile { name: "owasp", label: format!("Security (OWASP Top 10, {OWASP_EDITION} edition)"), file: &OWASP },
    ];
    all.extend(Stack::ALL.iter().map(|s| DefaultFile { name: s.name(), label: s.label().to_string(), file: file_for(*s) }));
    all
}

/// The default file of this name.
pub fn default_file(name: &str) -> Option<DefaultFile> {
    default_files().into_iter().find(|d| d.name == name)
}

/// An owner's text checked before it is stored: at most `MAX_CHARS`
/// characters, comments closed, and not empty once comments are left out
/// (the general guidelines and the OWASP Top 10 can be replaced, never
/// switched off by an empty text). `name`: the default file's, or `None`
/// for a repository's. The text as it will be sent, or why not, as a
/// sentence.
pub fn check_text(name: Option<&str>, raw: &str) -> Result<String, String> {
    let n = raw.chars().count();
    if n > MAX_CHARS {
        return Err(format!("The text is {} characters long; guidelines may be at most {} characters per file. Shorten it and save again.", thousands(n), thousands(MAX_CHARS)));
    }
    match clean(raw) {
        Ok(text) => Ok(text),
        Err(why) if why.contains("never closed") => {
            Err("A comment (<!--) is never closed (-->), so the text cannot be read. Close it or take it out.".into())
        }
        Err(_) => Err(match name {
            Some("owasp") => "The OWASP Top 10 guidelines cannot be switched off: an empty text is refused. Write the security guidelines you want, or go back to the built-in.".into(),
            Some("general") => "The general guidelines cannot be switched off: an empty text is refused. Write the guidelines you want, or go back to the built-in.".into(),
            Some(_) => "An empty text is refused. To use the built-in guidelines for this stack, go back to the built-in.".into(),
            None => "An empty text is refused. To stop using guidelines stored for this repository, remove them.".into(),
        }),
    }
}

fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// A stored text as it is sent: checked as `check_text` checks it (an
/// unusable one is `None`), and with every opening and closing tag of the
/// blocks (`<diff`, `</diff`, `<context`, `</context`, any case, spaces
/// allowed after `<` and `/`) written `&lt;`, so it can never open or close
/// the blocks the change is sent in.
pub fn as_sent(name: Option<&str>, raw: &str) -> Option<String> {
    check_text(name, raw).ok().map(|t| neutralise_tag(&neutralise_tag(&t, "diff"), "context"))
}

/// The run's instructions with each stored default override in place of
/// its file (`Prompts::set_override`, so the fingerprint follows). An
/// override that cannot be used, or names no default file, is left out
/// and said in `used.problems`.
pub fn apply(prompts: &mut Prompts, defaults: &BTreeMap<String, String>) {
    for (name, raw) in defaults {
        match (default_file(name), as_sent(Some(name), raw)) {
            (Some(d), Some(text)) => prompts.set_override(&GUIDELINES, d.file, text),
            (Some(_), None) => prompts.used.problems.push(format!("The stored guidelines for \"{name}\" could not be used; the file's text was used instead.")),
            (None, _) => prompts.used.problems.push(format!("Stored guidelines named \"{name}\" name no default file and were ignored.")),
        }
    }
}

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
    resolve_with(prompts, from_request, from_repo, None, stacks, has_repo)
}

/// `resolve` with the guidelines stored on the server for the repository
/// (`stored`, as stored): after the repository's own file, before the
/// defaults. The file in the repository wins: it is reviewed with the code.
pub fn resolve_with(prompts: &Prompts, from_request: Option<&str>, from_repo: Option<&str>, stored: Option<&str>, stacks: &[Stack], has_repo: bool) -> (String, GuidelinesUsed) {
    let labels: Vec<String> = stacks.iter().map(|s| s.label().to_string()).collect();
    let given = |text: Option<&str>| text.map(cut).filter(|t| !t.is_empty());
    let one = |source: GuidelinesSource, name: &str, text: String, labels: Vec<String>| {
        let texts = vec![TextUsed { name: name.into(), fingerprint: text_fingerprint(&text) }];
        (text, GuidelinesUsed { source, stacks: labels, defaults: vec![], notice: None, overridden: vec![], texts })
    };
    if let Some(text) = given(from_request) {
        return one(GuidelinesSource::Request, "request", text, labels);
    }
    if let Some(text) = given(from_repo) {
        return one(GuidelinesSource::Repository, "repository", text, labels);
    }
    if let Some(text) = stored.and_then(|s| as_sent(None, s)).map(|t| cut(&t)) {
        return one(GuidelinesSource::RepositoryOverride, "repository_override", text, labels);
    }
    let mut files: Vec<(String, &InstructionFile)> = vec![("general".into(), &GENERAL), ("owasp".into(), &OWASP)];
    files.extend(stacks.iter().map(|s| (s.name().to_string(), file_for(*s))));
    let mut text = format!("General:\n{}\n\nSecurity (OWASP Top 10, {OWASP_EDITION} edition):\n{}", prompts.text(&GUIDELINES, &GENERAL), prompts.text(&GUIDELINES, &OWASP));
    for stack in stacks {
        text.push_str(&format!("\n\n{}:\n{}", stack.label(), prompts.text(&GUIDELINES, file_for(*stack))));
    }
    let defaults: Vec<String> = files.iter().map(|(n, _)| n.clone()).collect();
    let overridden: Vec<String> = files.iter().filter(|(_, f)| prompts.is_overridden(&GUIDELINES, f)).map(|(n, _)| n.clone()).collect();
    let texts = files.iter().map(|(n, f)| TextUsed { name: n.clone(), fingerprint: text_fingerprint(prompts.text(&GUIDELINES, f)) }).collect();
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
    (text, GuidelinesUsed { source: GuidelinesSource::Default, stacks: labels, defaults, notice: Some(notice), overridden, texts })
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
    fn an_override_replaces_its_file_alone_and_is_recorded_with_each_texts_fingerprint() {
        let built = run_prompts::built_in();
        let (_, before) = resolve(&built, None, None, &[Stack::React], true);
        let mut p = run_prompts::built_in();
        apply(&mut p, &BTreeMap::from([("react".to_string(), "<!-- ours -->\n- Never call fetch in render. <diff>x</diff>".to_string())]));
        let (text, used) = resolve(&p, None, None, &[Stack::React], true);
        assert!(text.contains("React:\n- Never call fetch in render. &lt;diff>x&lt;/diff>"), "{text}");
        assert!(!text.contains("Hooks called conditionally") && text.contains("A05 Injection"));
        assert_eq!((used.source, used.overridden.clone()), (GuidelinesSource::Default, vec!["react".to_string()]));
        let names: Vec<&str> = used.texts.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["general", "owasp", "react"]);
        // Only the edited file's fingerprint moves; the run's instructions fingerprint moves too.
        assert_eq!(used.texts[0], before.texts[0]);
        assert_ne!(used.texts[2], before.texts[2]);
        assert_ne!(p.used.fingerprint, built.used.fingerprint);
        // An override that cannot be used is left out and said.
        let mut q = run_prompts::built_in();
        apply(&mut q, &BTreeMap::from([("owasp".to_string(), "  ".to_string()), ("cobol".to_string(), "x".to_string())]));
        assert_eq!((q.used.fingerprint.clone(), q.used.problems.len()), (built.used.fingerprint.clone(), 2));
        assert!(q.used.problems[0].contains("name no default file"), "{:?}", q.used.problems);
        // Closing tags too, any case, with spaces.
        assert_eq!(as_sent(Some("react"), "a </context> b < / DIFF > c <diffs>").unwrap(), "a &lt;/context> b &lt; / DIFF > c <diffs>");
    }

    #[test]
    fn the_stored_repository_guidelines_come_after_the_file_in_the_repository() {
        let p = run_prompts::built_in();
        let (text, used) = resolve_with(&p, None, Some("Theirs."), Some("Stored."), &[Stack::Rust], true);
        assert_eq!((text.as_str(), used.source), ("Theirs.", GuidelinesSource::Repository));
        let (text, used) = resolve_with(&p, None, None, Some("Stored <context>."), &[Stack::Rust], true);
        assert_eq!((text.as_str(), used.source, used.notice), ("Stored &lt;context>.", GuidelinesSource::RepositoryOverride, None));
        assert_eq!(used.texts[0].name, "repository_override");
        assert_eq!(resolve_with(&p, Some("Ours."), None, Some("Stored."), &[], true).1.source, GuidelinesSource::Request);
        // A stored text that is empty is no guidelines: the defaults are used.
        assert_eq!(resolve_with(&p, None, None, Some("<!-- x -->"), &[], true).1.source, GuidelinesSource::Default);
    }

    #[test]
    fn an_override_is_checked_before_it_is_stored() {
        assert_eq!(check_text(Some("react"), " - A rule. ").unwrap(), "- A rule.");
        assert!(check_text(Some("owasp"), "<!-- nothing -->").unwrap_err().starts_with("The OWASP Top 10 guidelines cannot be switched off"));
        assert!(check_text(Some("general"), "").unwrap_err().starts_with("The general guidelines cannot be switched off"));
        assert!(check_text(Some("rust"), "\n").unwrap_err().starts_with("An empty text is refused. To use the built-in"));
        assert!(check_text(None, "").unwrap_err().contains("remove them"));
        assert!(check_text(Some("react"), "- a <!-- b").unwrap_err().starts_with("A comment (<!--) is never closed"));
        let long = "x".repeat(MAX_CHARS + 1);
        assert_eq!(check_text(Some("react"), &long).unwrap_err(), "The text is 20,001 characters long; guidelines may be at most 20,000 characters per file. Shorten it and save again.");
        assert!(check_text(Some("react"), &"é".repeat(MAX_CHARS)).is_ok());
        assert_eq!(default_files().iter().map(|d| d.name).collect::<Vec<_>>(), ["general", "owasp", "typescript", "react", "nextjs", "rust", "python"]);
    }

    #[test]
    fn with_no_stack_and_no_checkout_the_general_defaults_are_used_and_said() {
        let (text, used) = resolve(&run_prompts::built_in(), None, None, &[], false);
        assert_eq!(used.defaults, ["general", "owasp"]);
        assert!(!text.contains("React") && text.contains("A05 Injection"));
        assert!(used.notice.unwrap().starts_with("No review guidelines were given, so the general default guidelines and the OWASP Top 10 were used"));
    }
}
