use crate::shared::types::{DiffFile, DiffLine, FileStatus, Hunk, LineKind};
use std::collections::BTreeSet;

/// A path as git writes it after `--- ` or `+++ `: the `a/` or `b/` prefix
/// and any quotes removed; `/dev/null` is no path.
fn side_path(raw: &str) -> Option<String> {
    let raw = raw.split('\t').next().unwrap_or(raw).trim().trim_matches('"');
    if raw == "/dev/null" {
        return None;
    }
    Some(raw.strip_prefix("a/").or_else(|| raw.strip_prefix("b/")).unwrap_or(raw).to_string())
}

/// `@@ -12,7 +12,9 @@ fn name` → (12, 7, 12, 9, "fn name").
fn hunk_header(line: &str) -> Option<(u32, u32, u32, u32, String)> {
    let rest = line.strip_prefix("@@ -")?;
    let (ranges, header) = rest.split_once(" @@")?;
    let (old, new) = ranges.split_once(" +")?;
    let range = |s: &str| -> Option<(u32, u32)> {
        match s.split_once(',') {
            Some((a, b)) => Some((a.parse().ok()?, b.parse().ok()?)),
            None => Some((s.parse().ok()?, 1)),
        }
    };
    let ((os, oc), (ns, nc)) = (range(old)?, range(new)?);
    Some((os, oc, ns, nc, header.trim().to_string()))
}

/// Parses git's unified diff. Lines it does not know are ignored, so a diff
/// with a preamble (a pasted `git show`) still reads. Within a hunk the
/// header's line counts decide what is content, so a removed line that
/// starts with `-- ` is never taken for a file header.
pub fn parse(diff: &str) -> Vec<DiffFile> {
    parse_whole(diff).0
}

/// `parse`, and the paths of the files whose new side is not simply lines
/// of text each ended by a line break: a carriage return in a line
/// (Windows line endings, which `parse` takes off), a symbolic link (its one
/// line is a target) or a submodule (a commit). Read in the same pass, so
/// a line of a file's content is never taken for a header here either.
pub fn parse_whole(diff: &str) -> (Vec<DiffFile>, BTreeSet<String>) {
    let mut files: Vec<DiffFile> = Vec::new();
    // By place in `files`: the path may still change after the mode is read.
    let mut not_plain: BTreeSet<usize> = BTreeSet::new();
    let (mut old_left, mut new_left, mut old_no, mut new_no) = (0u32, 0u32, 0u32, 0u32);
    for raw in diff.split_inclusive('\n') {
        let line = raw.strip_suffix('\n').unwrap_or(raw);
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.starts_with("diff --git ") {
            // A new file always ends a hunk, whatever its header counted.
            old_left = 0;
            new_left = 0;
        }
        if old_left > 0 || new_left > 0 {
            let at = files.len();
            let Some(hunk) = files.last_mut().and_then(|f| f.hunks.last_mut()) else { continue };
            let (kind, text) = match line.chars().next() {
                Some('+') => (LineKind::Added, &line[1..]),
                Some('-') => (LineKind::Removed, &line[1..]),
                Some(' ') => (LineKind::Context, &line[1..]),
                Some('\\') => continue,
                None => (LineKind::Context, ""),
                _ => {
                    // Not hunk content: the counts were wrong; stop the hunk.
                    old_left = 0;
                    new_left = 0;
                    continue;
                }
            };
            let (mut old, mut new) = (None, None);
            if kind != LineKind::Added {
                old = Some(old_no);
                old_no += 1;
                old_left = old_left.saturating_sub(1);
            }
            if kind != LineKind::Removed {
                new = Some(new_no);
                new_no += 1;
                new_left = new_left.saturating_sub(1);
                if raw.contains('\r') {
                    not_plain.insert(at - 1);
                }
            }
            hunk.lines.push(DiffLine { kind, old, new, text: text.to_string() });
            continue;
        }
        if let Some(rest) = line.strip_prefix("diff --git ") {
            // The path here is a fallback for files with no ---/+++ lines.
            let path = rest.rsplit_once(" b/").map(|(_, b)| b.trim_matches('"').to_string()).unwrap_or_default();
            files.push(DiffFile { path, old_path: None, status: FileStatus::Modified, binary: false, hunks: Vec::new() });
            continue;
        }
        if line.starts_with("--- ") && files.is_empty() {
            // A plain `diff -u` with no `diff --git` line.
            files.push(DiffFile { path: String::new(), old_path: None, status: FileStatus::Modified, binary: false, hunks: Vec::new() });
        }
        let at = files.len();
        let Some(file) = files.last_mut() else { continue };
        if ["index ", "new file mode ", "new mode "].iter().any(|m| line.starts_with(m)) && [" 120000", " 160000"].iter().any(|m| line.ends_with(m)) {
            not_plain.insert(at - 1);
        }
        if let Some(h) = line.starts_with("@@ -").then(|| hunk_header(line)).flatten() {
            (old_no, old_left, new_no, new_left) = (h.0, h.1, h.2, h.3);
            file.hunks.push(Hunk { old_start: h.0, new_start: h.2, header: h.4, lines: Vec::new() });
        } else if line.starts_with("new file mode") {
            file.status = FileStatus::Added;
        } else if line.starts_with("deleted file mode") {
            file.status = FileStatus::Deleted;
        } else if let Some(from) = line.strip_prefix("rename from ") {
            file.status = FileStatus::Renamed;
            file.old_path = Some(from.trim_matches('"').to_string());
        } else if let Some(to) = line.strip_prefix("rename to ") {
            file.path = to.trim_matches('"').to_string();
        } else if line.starts_with("Binary files ") || line.starts_with("GIT binary patch") {
            file.binary = true;
        } else if let Some(raw) = line.strip_prefix("--- ") {
            match side_path(raw) {
                Some(p) if file.path.is_empty() || file.status == FileStatus::Deleted => file.path = p,
                Some(_) => {}
                None => file.status = FileStatus::Added,
            }
        } else if let Some(raw) = line.strip_prefix("+++ ") {
            match side_path(raw) {
                Some(p) => file.path = p,
                None => file.status = FileStatus::Deleted,
            }
        }
    }
    let not_plain = not_plain.into_iter().map(|n| files[n].path.clone()).collect();
    files.retain(|f| !f.path.is_empty());
    (files, not_plain)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIFF: &str = "diff --git a/src/a.rs b/src/a.rs
index 1..2 100644
--- a/src/a.rs
+++ b/src/a.rs
@@ -10,3 +10,4 @@ fn main() {
 keep
--- gone
+added one
+added two
 keep 2
\\ No newline at end of file
diff --git a/img.png b/img.png
new file mode 100644
Binary files /dev/null and b/img.png differ
diff --git a/old name.txt b/new name.txt
similarity index 100%
rename from old name.txt
rename to new name.txt
diff --git a/gone.py b/gone.py
deleted file mode 100644
--- a/gone.py
+++ /dev/null
@@ -1,2 +0,0 @@
-a
-b
diff --git a/new.ts b/new.ts
new file mode 100644
--- /dev/null
+++ b/new.ts
@@ -0,0 +1 @@
+export const x = 1;
";

    #[test]
    fn files_statuses_and_line_numbers_are_read() {
        let files = parse(DIFF);
        let names: Vec<(&str, FileStatus, bool)> = files.iter().map(|f| (f.path.as_str(), f.status, f.binary)).collect();
        assert_eq!(
            names,
            [
                ("src/a.rs", FileStatus::Modified, false),
                ("img.png", FileStatus::Added, true),
                ("new name.txt", FileStatus::Renamed, false),
                ("gone.py", FileStatus::Deleted, false),
                ("new.ts", FileStatus::Added, false),
            ]
        );
        let a = &files[0];
        assert_eq!(a.hunks[0].header, "fn main() {");
        let lines: Vec<(LineKind, Option<u32>, Option<u32>, &str)> = a.hunks[0].lines.iter().map(|l| (l.kind, l.old, l.new, l.text.as_str())).collect();
        assert_eq!(
            lines,
            [
                (LineKind::Context, Some(10), Some(10), "keep"),
                (LineKind::Removed, Some(11), None, "-- gone"),
                (LineKind::Added, None, Some(11), "added one"),
                (LineKind::Added, None, Some(12), "added two"),
                (LineKind::Context, Some(12), Some(13), "keep 2"),
            ]
        );
        assert_eq!(a.new_lines().collect::<Vec<_>>(), [10, 11, 12, 13]);
        assert_eq!(files[2].old_path.as_deref(), Some("old name.txt"));
        assert_eq!(files[4].hunks[0].lines[0].new, Some(1));
        assert!(a.render().contains("+    11 | added one"));
    }

    /// Lines of content that start with "++ ", "-- ", "@@ " or a mode are
    /// content: the carriage return after them is their own file's.
    #[test]
    fn files_that_are_not_plain_lines_are_named_and_content_is_never_a_header() {
        let diff = "diff --git a/w.ts b/w.ts\n--- a/w.ts\n+++ b/w.ts\n@@ -1,3 +1,5 @@\n--- a/other.ts\n+++ b/other.ts\n+++ counter;\n new mode 120000\n@@ -9 +9 @@\n";
        // The hunk's counts say five new lines: the last above ends it early.
        let (files, _) = parse_whole(diff);
        assert_eq!((files.len(), files[0].path.as_str()), (1, "w.ts"));
        let texts: Vec<&str> = files[0].hunks[0].lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, ["-- a/other.ts", "++ b/other.ts", "++ counter;", "new mode 120000"]);

        let diff = "diff --git a/w.ts b/w.ts\n--- a/w.ts\n+++ b/w.ts\n@@ -1,2 +1,3 @@\n--- a/other.ts\n+++ b/other.ts\n+++ n;\n end\r\ndiff --git a/l b/l\nnew file mode 120000\nindex 0000000..1\n--- /dev/null\n+++ b/l\n@@ -0,0 +1 @@\n+/etc/passwd\n\\ No newline at end of file\ndiff --git a/sub b/sub\nindex 1..2 160000\n--- a/sub\n+++ b/sub\n@@ -1 +1 @@\n-Subproject commit 1\n+Subproject commit 2\ndiff --git a/was.ts b/was.ts\nindex 1..2 100644\n--- a/was.ts\n+++ b/was.ts\n@@ -1 +1 @@\n-a\r\n+b\n";
        let (files, not_plain) = parse_whole(diff);
        assert_eq!(not_plain.into_iter().collect::<Vec<_>>(), ["l", "sub", "w.ts"]);
        assert_eq!(files, parse(diff));
        assert_eq!(files[0].hunks[0].lines[3].text, "end");
        // Without the carriage return none of w.ts is unusual.
        assert!(!parse_whole(&diff.replace("end\r", "end")).1.contains("w.ts"));
    }

    #[test]
    fn text_that_is_no_diff_gives_no_files() {
        assert!(parse("hello\nworld\n").is_empty());
        assert!(parse("").is_empty());
    }
}
