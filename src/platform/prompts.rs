//! The prompt engine. Every instruction a model is given is a Markdown file
//! that lives with the tool that owns it (`src/tools/<tool>/prompts/`). A
//! tool declares its files next to its code (a `Declaration`); the engine
//! reads them at the start of every run, so an edit applies to the next
//! run without a rebuild. A file that is missing or unusable falls back to
//! the text compiled in, for that file only, and the problem is reported:
//! a run never fails because of the instructions. The engine knows no tool
//! by name.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The default `--prompts-dir`, relative to the working directory.
pub const DEFAULT_DIR: &str = "prompts";

/// One instruction file of a tool.
#[derive(Debug)]
pub struct InstructionFile {
    /// `system.md`, `task.md`.
    pub name: &'static str,
    /// The `{{name}}` placeholders it must hold; any other is an error.
    pub placeholders: &'static [&'static str],
    /// The committed file, compiled in with `include_str!`.
    pub built_in: &'static str,
}

/// What an owner of instruction files says about them: a tool that talks
/// to a model, or the configuration (the default guidelines).
#[derive(Debug)]
pub struct Declaration {
    /// Its logical folder: `tools/<verb-noun>` for a tool, named for the job
    /// it does (`tools/review-changes`), or the configuration's own
    /// (`guidelines`). Its files are `<folder>/<file>` in a copy.
    pub folder: &'static str,
    /// Where its files live in the source tree: `src/tools/<tool>/prompts`.
    pub home: &'static str,
    pub files: &'static [&'static InstructionFile],
}

impl Declaration {
    pub fn path(&self, file: &InstructionFile) -> String {
        format!("{}/{}", self.folder, file.name)
    }
}

/// Which instructions a run used, for its record.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PromptsUsed {
    pub dir: String,
    /// Whether any file was read from a folder (else all built in).
    pub found: bool,
    /// The first 8 hex digits of FNV-1a over each used file's path and
    /// text (comments left out).
    pub fingerprint: String,
    pub from_folder: Vec<String>,
    pub built_in: Vec<String>,
    pub problems: Vec<String>,
}

/// The instructions of one run.
#[derive(Debug, Clone)]
pub struct Prompts {
    texts: BTreeMap<String, String>,
    pub used: PromptsUsed,
}

impl Prompts {
    /// The committed files, as compiled in.
    pub fn built_in(tools: &[&Declaration]) -> Prompts {
        let mut texts = BTreeMap::new();
        let mut names = Vec::new();
        for tool in tools {
            for file in tool.files {
                let text = clean(file.built_in).expect("a committed instruction file is usable");
                names.push(tool.path(file));
                texts.insert(tool.path(file), text);
            }
        }
        let fingerprint = fingerprint(&texts);
        Prompts { texts, used: PromptsUsed { dir: String::new(), found: false, fingerprint, from_folder: vec![], built_in: names, problems: vec![] } }
    }

    /// Reads each file from `dir`: from `dir/tools/<folder>/<file>` when
    /// `dir` holds a copy (a `tools/` folder in it), else from the tool's
    /// own folder in the source tree `dir` sits in (`dir/../<home>/<file>`).
    /// Away from both, everything is built in, silently.
    pub fn load(dir: &Path, tools: &[&Declaration]) -> Prompts {
        let copy = dir.join("tools").is_dir();
        let mut texts = BTreeMap::new();
        let mut used = PromptsUsed { dir: dir.display().to_string(), ..PromptsUsed::default() };
        for tool in tools {
            for file in tool.files {
                let logical = tool.path(file);
                let on_disk: PathBuf = if copy {
                    dir.join(&logical)
                } else {
                    dir.parent().unwrap_or(Path::new("")).join(tool.home).join(file.name)
                };
                let from_file = match std::fs::read_to_string(&on_disk) {
                    Ok(raw) => match clean(&raw).and_then(|t| check(&t, file).map(|()| t)) {
                        Ok(text) => Some(text),
                        Err(why) => {
                            used.problems.push(format!("{logical} could not be used ({why}); the built-in text was used instead."));
                            None
                        }
                    },
                    Err(_) if copy => {
                        used.problems.push(format!("{logical} is missing from the copy; the built-in text was used instead."));
                        None
                    }
                    Err(_) => None,
                };
                match from_file {
                    Some(text) => {
                        used.from_folder.push(logical.clone());
                        texts.insert(logical, text);
                    }
                    None => {
                        used.built_in.push(logical.clone());
                        texts.insert(logical, clean(file.built_in).expect("a committed instruction file is usable"));
                    }
                }
            }
        }
        used.found = !used.from_folder.is_empty();
        used.fingerprint = fingerprint(&texts);
        Prompts { texts, used }
    }

    /// The text of one of a tool's files, as this run uses it.
    pub fn text(&self, tool: &Declaration, file: &InstructionFile) -> &str {
        self.texts.get(&tool.path(file)).map(String::as_str).unwrap_or(file.built_in)
    }
}

/// A file's text as sent: `<!-- -->` comments removed (a line holding only
/// a comment goes altogether), a BOM and CRLF normalised, the ends trimmed.
pub fn clean(raw: &str) -> Result<String, String> {
    let raw = raw.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let mut out = String::new();
    let mut rest = raw.as_str();
    while let Some(start) = rest.find("<!--") {
        let Some(len) = rest[start..].find("-->") else { return Err("a comment is never closed".into()) };
        out.push_str(&rest[..start]);
        rest = &rest[start + len + 3..];
        // A line that held only the comment leaves no blank line behind.
        if out.is_empty() || out.ends_with('\n') {
            rest = rest.strip_prefix('\n').unwrap_or(rest);
        }
    }
    out.push_str(rest);
    let text = out.trim().to_string();
    if text.is_empty() {
        return Err("it is empty".into());
    }
    Ok(text)
}

/// The `{{name}}` placeholders in a text, in order.
fn placeholders(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let Some(len) = rest[start..].find("}}") else { break };
        found.push(rest[start + 2..start + len].trim().replace('\\', ""));
        rest = &rest[start + len + 2..];
    }
    found
}

fn check(text: &str, file: &InstructionFile) -> Result<(), String> {
    let found = placeholders(text);
    for wanted in file.placeholders {
        if !found.iter().any(|f| f == wanted) {
            return Err(format!("the placeholder {{{{{wanted}}}}} is missing"));
        }
    }
    for f in &found {
        if !file.placeholders.contains(&f.as_str()) {
            return Err(format!("the placeholder {{{{{f}}}}} is not one this file knows"));
        }
    }
    Ok(())
}

/// Fills every `{{name}}` in one pass, so a value that itself holds
/// `{{...}}` (code under review may) is never filled again.
pub fn fill(text: &str, values: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let Some(len) = rest[start..].find("}}") else { break };
        out.push_str(&rest[..start]);
        let name = rest[start + 2..start + len].trim().replace('\\', "");
        match values.iter().find(|(n, _)| *n == name) {
            Some((_, value)) => out.push_str(value),
            None => out.push_str(&rest[start..start + len + 2]),
        }
        rest = &rest[start + len + 2..];
    }
    out.push_str(rest);
    out
}

fn fingerprint(texts: &BTreeMap<String, String>) -> String {
    let mut h: u32 = 0x811c_9dc5;
    let mut eat = |bytes: &[u8]| {
        for b in bytes {
            h ^= u32::from(*b);
            h = h.wrapping_mul(0x0100_0193);
        }
    };
    for (path, text) in texts {
        eat(path.as_bytes());
        eat(&[0]);
        eat(text.as_bytes());
        eat(&[0]);
    }
    format!("{h:08x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    static TASK: InstructionFile = InstructionFile { name: "task.md", placeholders: &["diff"], built_in: "Review this:\n{{diff}}" };
    static TOOL: Declaration = Declaration { folder: "tools/do-thing", home: "src/tools/do_thing/prompts", files: &[&TASK] };

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("reviewer-prompts-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("tools/do-thing")).unwrap();
        dir
    }

    #[test]
    fn comments_go_and_placeholders_are_filled_once() {
        assert_eq!(clean("<!-- note -->\nA <!-- x -->B\r\n").unwrap(), "A B");
        assert!(clean("<!-- open").is_err());
        assert!(clean("<!-- only -->").is_err());
        assert_eq!(fill("a {{x}} b {{ y }} {{z}}", &[("x", "{{y}}"), ("y", "2")]), "a {{y}} b 2 {{z}}");
    }

    #[test]
    fn an_edited_copy_is_used_and_a_broken_file_falls_back_and_says_so() {
        let dir = temp("copy");
        std::fs::write(dir.join("tools/do-thing/task.md"), "<!-- mine -->\nLook hard:\n{{diff}}").unwrap();
        let p = Prompts::load(&dir, &[&TOOL]);
        assert_eq!(p.text(&TOOL, &TASK), "Look hard:\n{{diff}}");
        assert!(p.used.found && p.used.problems.is_empty());
        assert_ne!(p.used.fingerprint, Prompts::built_in(&[&TOOL]).used.fingerprint);

        std::fs::write(dir.join("tools/do-thing/task.md"), "No placeholder").unwrap();
        let p = Prompts::load(&dir, &[&TOOL]);
        assert_eq!(p.text(&TOOL, &TASK), TASK.built_in);
        assert_eq!(p.used.problems.len(), 1);
        assert_eq!(p.used.fingerprint, Prompts::built_in(&[&TOOL]).used.fingerprint);

        std::fs::write(dir.join("tools/do-thing/task.md"), "{{diff}} {{other}}").unwrap();
        assert_eq!(Prompts::load(&dir, &[&TOOL]).used.problems.len(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn away_from_any_folder_everything_is_built_in_silently() {
        let p = Prompts::load(Path::new("/nonexistent/prompts"), &[&TOOL]);
        assert!(!p.used.found && p.used.problems.is_empty());
        assert_eq!(p.used.built_in, ["tools/do-thing/task.md"]);
    }

    #[test]
    fn a_comment_only_edit_does_not_change_the_fingerprint() {
        let dir = temp("comment");
        std::fs::write(dir.join("tools/do-thing/task.md"), "<!-- hello -->\nReview this:\n{{diff}}").unwrap();
        assert_eq!(Prompts::load(&dir, &[&TOOL]).used.fingerprint, Prompts::built_in(&[&TOOL]).used.fingerprint);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
