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
    pub kind: FileKind,
}

/// What kind of file an `InstructionFile` is.
#[derive(Debug, Clone, Copy)]
pub enum FileKind {
    /// Sent to a model once its placeholders are filled in.
    Sent,
    /// A tool's `## Settings` (its thresholds), read by the tool and never
    /// sent. The function is the tool's own reader: a file it refuses falls
    /// back to the built-in text, and the problem is reported, as for a
    /// sent file.
    Settings(fn(&str) -> Result<(), String>),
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
    /// Files whose text the caller replaced for this run (`set_override`:
    /// the guidelines an owner edited on the server), by logical path. In
    /// the fingerprint like any file. Empty in runs from before.
    #[serde(default)]
    pub overridden: Vec<String>,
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
        Prompts { texts, used: PromptsUsed { dir: String::new(), found: false, fingerprint, from_folder: vec![], built_in: names, problems: vec![], overridden: vec![] } }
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
                    Ok(raw) => match clean(&raw).and_then(|t| check(&t, file).map(|()| t)).and_then(|t| validate(&t, file).map(|()| t)) {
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

    /// Replaces one file's text for this run with `text` (already checked
    /// and cleaned by its owner), records it as overridden and computes the
    /// fingerprint again, so a run told something else never shares a
    /// fingerprint with one told the file.
    pub fn set_override(&mut self, tool: &Declaration, file: &InstructionFile, text: String) {
        let logical = tool.path(file);
        if !self.used.overridden.contains(&logical) {
            self.used.overridden.push(logical.clone());
        }
        // One source per file in the record: it is no longer the folder's or built in.
        self.used.built_in.retain(|p| p != &logical);
        self.used.from_folder.retain(|p| p != &logical);
        self.texts.insert(logical, text);
        self.used.fingerprint = fingerprint(&self.texts);
    }

    /// Whether this run's text of a file is an override (`set_override`).
    pub fn is_overridden(&self, tool: &Declaration, file: &InstructionFile) -> bool {
        self.used.overridden.contains(&tool.path(file))
    }
}

/// The fingerprint of one text: the first 8 hex digits of FNV-1a over it.
pub fn text_fingerprint(text: &str) -> String {
    fingerprint(&BTreeMap::from([(String::new(), text.to_string())]))
}

/// A fingerprint with one more named text folded in: for a text a run
/// sends that is not one of its files (guidelines stored for a repository).
pub fn fingerprint_with(base: &str, name: &str, text: &str) -> String {
    fingerprint(&BTreeMap::from([(String::new(), base.to_string()), (name.to_string(), text.to_string())]))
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

fn validate(text: &str, file: &InstructionFile) -> Result<(), String> {
    match file.kind {
        FileKind::Sent => Ok(()),
        FileKind::Settings(read) => read(text),
    }
}

// ---------- Settings files ----------

/// The heading a settings file's values sit under.
pub const SETTINGS: &str = "Settings";

/// The `Name: value` items of a settings file (comments already left out):
/// a `## Settings` heading and a bullet list under it. Above the heading
/// nothing is read; any other `##` heading, a second one or a line under it
/// that is no bullet is an error. Bold and code marks are dropped.
pub fn settings_items(text: &str) -> Result<Vec<(String, String)>, String> {
    let mut lines: Option<Vec<&str>> = None;
    for line in text.lines() {
        if let Some(h) = line.strip_prefix("## ") {
            let h = h.trim().trim_end_matches('#').trim().trim_matches('*').trim().trim_end_matches(':').trim();
            if !h.eq_ignore_ascii_case(SETTINGS) {
                return Err(format!("the heading \"## {h}\" is not one the reviewer reads (it reads \"## {SETTINGS}\")"));
            }
            if lines.is_some() {
                return Err(format!("the heading \"## {SETTINGS}\" appears twice"));
            }
            lines = Some(Vec::new());
        } else if let Some(l) = lines.as_mut() {
            l.push(line);
        }
    }
    let lines = lines.ok_or_else(|| format!("the section \"## {SETTINGS}\" is missing"))?;
    let mut items = Vec::new();
    for line in lines.iter().map(|l| l.trim()).filter(|l| !l.is_empty()) {
        let Some(item) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) else {
            return Err(format!("\"{line}\" under \"## {SETTINGS}\" is not a bullet (\"- Name: value\")"));
        };
        let item = item.replace("**", "").replace('`', "");
        let Some((key, value)) = item.split_once(':') else {
            return Err(format!("\"{}\" under \"## {SETTINGS}\" should be \"Name: value\"", item.trim()));
        };
        let key = key.trim().to_string();
        // Given twice, neither can be trusted to be the one meant.
        if items.iter().any(|(k, _): &(String, String)| k.eq_ignore_ascii_case(&key)) {
            return Err(format!("\"{key}\" is given twice under \"## {SETTINGS}\""));
        }
        items.push((key, value.trim().to_string()));
    }
    Ok(items)
}

/// A chance from 0 to 1, written one of two ways only: a percentage with
/// its sign (`70%`, `70 %`, `12.5%`, from 0% to 100%) or a decimal
/// fraction with a point (`0.7`, from 0.0 to 1.0). A bare number such as
/// `70` or `1` is refused: it could mean either.
pub fn chance(value: &str, key: &str) -> Result<f64, String> {
    let v = value.trim();
    let wrong = || format!("\"{key}: {value}\" is not a chance: write a percentage such as 70% or a fraction such as 0.7");
    let plain_number = |n: &str| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit() || c == '.') && n.matches('.').count() <= 1 && !n.starts_with('.') && !n.ends_with('.');
    let p = match v.strip_suffix('%') {
        Some(n) if plain_number(n.trim()) => n.trim().parse::<f64>().map_err(|_| wrong())? / 100.0,
        None if plain_number(v) && v.contains('.') => v.parse::<f64>().map_err(|_| wrong())?,
        _ => return Err(wrong()),
    };
    if !p.is_finite() || !(0.0..=1.0).contains(&p) {
        return Err(format!("\"{key}: {value}\" must be from 0% to 100%"));
    }
    Ok(p)
}

/// `on`/`off` (also yes/no, true/false).
pub fn on_off(value: &str, key: &str) -> Result<bool, String> {
    match value.trim().to_lowercase().as_str() {
        "on" | "yes" | "true" => Ok(true),
        "off" | "no" | "false" => Ok(false),
        _ => Err(format!("\"{key}: {value}\" should be on or off")),
    }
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

    static TASK: InstructionFile = InstructionFile { name: "task.md", placeholders: &["diff"], built_in: "Review this:\n{{diff}}", kind: FileKind::Sent };
    static TOOL: Declaration = Declaration { folder: "tools/do-thing", home: "src/tools/do_thing/prompts", files: &[&TASK] };

    fn only_level(text: &str) -> Result<(), String> {
        for (k, v) in settings_items(text)? {
            if k != "Level" {
                return Err(format!("\"{k}\" is not a setting"));
            }
            chance(&v, &k)?;
        }
        Ok(())
    }
    static SETTINGS_FILE: InstructionFile = InstructionFile { name: "settings.md", placeholders: &[], built_in: "## Settings\n\n- Level: 50%", kind: FileKind::Settings(only_level) };
    static WITH_SETTINGS: Declaration = Declaration { folder: "tools/do-thing", home: "src/tools/do_thing/prompts", files: &[&TASK, &SETTINGS_FILE] };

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
    fn an_override_replaces_a_files_text_and_changes_the_fingerprint() {
        static F: InstructionFile = InstructionFile { name: "a.md", placeholders: &[], built_in: "Built in.", kind: FileKind::Sent };
        static D: Declaration = Declaration { folder: "guidelines", home: "nowhere", files: &[&F] };
        let mut p = Prompts::built_in(&[&D]);
        let before = p.used.fingerprint.clone();
        assert!(!p.is_overridden(&D, &F));
        p.set_override(&D, &F, "Edited.".into());
        assert_eq!((p.text(&D, &F), p.is_overridden(&D, &F), p.used.overridden.clone()), ("Edited.", true, vec!["guidelines/a.md".to_string()]));
        assert!(p.used.built_in.is_empty() && p.used.from_folder.is_empty());
        assert_ne!(p.used.fingerprint, before);
        // The same text as built in reads as the same instructions.
        p.set_override(&D, &F, "Built in.".into());
        assert_eq!(p.used.fingerprint, before);
        assert_eq!(text_fingerprint("x").len(), 8);
        assert_ne!(fingerprint_with(&before, "repository", "x"), fingerprint_with(&before, "repository", "y"));
        // Read from a record written before the field existed.
        let old: PromptsUsed = serde_json::from_str(r#"{"dir":"","found":false,"fingerprint":"ab","from_folder":[],"built_in":[],"problems":[]}"#).unwrap();
        assert!(old.overridden.is_empty());
    }

    #[test]
    fn a_comment_only_edit_does_not_change_the_fingerprint() {
        let dir = temp("comment");
        std::fs::write(dir.join("tools/do-thing/task.md"), "<!-- hello -->\nReview this:\n{{diff}}").unwrap();
        assert_eq!(Prompts::load(&dir, &[&TOOL]).used.fingerprint, Prompts::built_in(&[&TOOL]).used.fingerprint);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_settings_file_is_read_by_its_owner_and_a_refused_one_falls_back() {
        assert_eq!(settings_items("Intro\n## Settings\n\n- **Level**: `60%`\n* B: on\n").unwrap(), [("Level".to_string(), "60%".to_string()), ("B".into(), "on".into())]);
        assert!(settings_items("- Level: 1").unwrap_err().contains("missing"));
        assert!(settings_items("## Other\n- Level: 1").unwrap_err().contains("not one the reviewer reads"));
        assert!(settings_items("## Settings\n- A: 1\n## Settings\n").unwrap_err().contains("twice"));
        assert!(settings_items("## Settings\nLevel 1").unwrap_err().contains("not a bullet"));
        assert!(settings_items("## Settings\n- Level 1").unwrap_err().contains("Name: value"));
        // A percentage with its sign, or a fraction with a point; nothing else.
        assert_eq!((chance("70%", "k"), chance("0.7", "k"), chance("70 %", "k"), chance("12.5%", "k")), (Ok(0.7), Ok(0.7), Ok(0.7), Ok(0.125)));
        assert_eq!((chance("0%", "k"), chance("100%", "k"), chance("0.0", "k"), chance("1.0", "k")), (Ok(0.0), Ok(1.0), Ok(0.0), Ok(1.0)));
        for bad in ["1", "2", "70", "0", "100.5%", "1.01", "-1", "-0.5", "-5%", ".7", "7.", "0.7%%", "1e-1", "inf", "NaN", "lots", "", "%"] {
            assert!(chance(bad, "k").is_err(), "{bad:?} was accepted");
        }
        assert!(chance("70", "k").unwrap_err().contains("percentage such as 70% or a fraction such as 0.7"));
        assert!(settings_items("## Settings\n- Level: 1%\n- level: 2%").unwrap_err().contains("given twice"));
        assert_eq!((on_off("ON", "k"), on_off("no", "k")), (Ok(true), Ok(false)));
        assert!(on_off("maybe", "k").is_err());

        let dir = temp("settings");
        std::fs::write(dir.join("tools/do-thing/task.md"), "Review this:\n{{diff}}").unwrap();
        std::fs::write(dir.join("tools/do-thing/settings.md"), "<!-- mine -->\n## Settings\n- Level: 65%").unwrap();
        let p = Prompts::load(&dir, &[&WITH_SETTINGS]);
        assert!(p.used.problems.is_empty(), "{:?}", p.used.problems);
        assert_eq!(p.text(&WITH_SETTINGS, &SETTINGS_FILE), "## Settings\n- Level: 65%");
        // A changed threshold changes the fingerprint: it changes the results.
        assert_ne!(p.used.fingerprint, Prompts::built_in(&[&WITH_SETTINGS]).used.fingerprint);
        for bad in ["## Settings\n- Level: 150%", "## Settings\n- Depth: 3", "- Level: 50%", "## Settings\n- Level: 50", "## Settings\n- Level: 50%\n- Level: 60%"] {
            std::fs::write(dir.join("tools/do-thing/settings.md"), bad).unwrap();
            let p = Prompts::load(&dir, &[&WITH_SETTINGS]);
            assert_eq!(p.text(&WITH_SETTINGS, &SETTINGS_FILE), SETTINGS_FILE.built_in, "{bad}");
            assert_eq!(p.used.problems.len(), 1, "{bad}");
            assert!(p.used.problems[0].starts_with("tools/do-thing/settings.md could not be used"), "{:?}", p.used.problems);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
