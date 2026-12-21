use crate::shared::types::{DiffFile, DiffLine, FileStatus, Hunk, LineKind};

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
    let mut files: Vec<DiffFile> = Vec::new();
    let (mut old_left, mut new_left, mut old_no, mut new_no) = (0u32, 0u32, 0u32, 0u32);
    for line in diff.lines() {
        if line.starts_with("diff --git ") {
            // A new file always ends a hunk, whatever its header counted.
            old_left = 0;
            new_left = 0;
        }
        if old_left > 0 || new_left > 0 {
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
        let Some(file) = files.last_mut() else { continue };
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
    files.retain(|f| !f.path.is_empty());
    files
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

    #[test]
    fn text_that_is_no_diff_gives_no_files() {
        assert!(parse("hello\nworld\n").is_empty());
        assert!(parse("").is_empty());
    }
}
