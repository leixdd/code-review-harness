// Why a file is not sent for review, by its path alone: one rule with the
// context beyond the diff (`shared::sources`).
use crate::shared::globs::Globs;
use crate::shared::sources::skip_reason;
use crate::shared::types::{DiffFile, DiffLine, FileStatus, Hunk, Skipped};

/// The default size of one batch, in characters of rendered diff (about
/// 6,000 tokens): small enough that a model reads every line with care.
pub const DEFAULT_BATCH_CHARS: usize = 24_000;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Plan {
    /// Each batch is sent to the reviewer in one request.
    pub batches: Vec<Vec<DiffFile>>,
    pub skipped: Vec<Skipped>,
}

/// Cuts a hunk into pieces of at most `budget` characters, by lines. Each
/// piece keeps the hunk's header (marked as a part) and starts at its own
/// first line; a single line over the budget ends up alone in a piece.
fn cut(hunk: Hunk, budget: usize) -> Vec<Hunk> {
    let header = hunk.header.clone();
    let room = budget.saturating_sub(header.len() + 32);
    let (mut old_at, mut new_at) = (hunk.old_start, hunk.new_start);
    let mut groups: Vec<(u32, u32, Vec<DiffLine>)> = Vec::new();
    let mut size = 0;
    for line in hunk.lines {
        let chars = line.text.len() + 12;
        if groups.is_empty() || size + chars > room {
            groups.push((old_at, new_at, Vec::new()));
            size = 0;
        }
        size += chars;
        if line.old.is_some() {
            old_at += 1;
        }
        if line.new.is_some() {
            new_at += 1;
        }
        groups.last_mut().expect("a group was just pushed").2.push(line);
    }
    let total = groups.len();
    groups
        .into_iter()
        .enumerate()
        .map(|(n, (old_start, new_start, lines))| Hunk { old_start, new_start, header: format!("{header} (part {} of {total})", n + 1).trim().to_string(), lines })
        .collect()
}

/// Groups the files into batches of at most `budget` characters. A file
/// over the budget is split by hunk into parts, and a hunk over it by
/// lines; only a single line over it is skipped, with the reason. Order is
/// kept. A file whose path `ignore` matches (the repository's rule) is
/// skipped by design, with the pattern named.
pub fn plan(files: Vec<DiffFile>, budget: usize, ignore: &Globs) -> Plan {
    let budget = budget.max(2_000);
    let mut out = Plan::default();
    let mut current: Vec<DiffFile> = Vec::new();
    let mut size = 0usize;
    let push = |part: DiffFile, out: &mut Plan, current: &mut Vec<DiffFile>, size: &mut usize| {
        let chars = part.chars();
        if !current.is_empty() && *size + chars > budget {
            out.batches.push(std::mem::take(current));
            *size = 0;
        }
        *size += chars;
        current.push(part);
    };
    for file in files {
        let skip = |reason: &str| Skipped { file: file.path.clone(), reason: reason.to_string(), by_design: true };
        if let Some(pattern) = ignore.first_match(&file.path) {
            out.skipped.push(skip(&format!("ignored by this repository's review rules ({pattern})")));
        } else if file.binary {
            out.skipped.push(skip("a binary file"));
        } else if file.status == FileStatus::Deleted {
            out.skipped.push(skip("deleted: nothing new to review"));
        } else if let Some(reason) = skip_reason(&file.path) {
            out.skipped.push(skip(reason));
        } else if file.hunks.is_empty() {
            out.skipped.push(skip("no changed lines (renamed or its mode changed)"));
        } else if file.chars() <= budget {
            push(file, &mut out, &mut current, &mut size);
        } else {
            let mut part = DiffFile { hunks: Vec::new(), ..file.clone() };
            for hunk in file.hunks {
                // A change larger than one request (a long new file is one
                // hunk) is cut into pieces by lines, each reviewed on its own.
                let pieces = if hunk.chars() > budget { cut(hunk, budget) } else { vec![hunk] };
                for hunk in pieces {
                    if hunk.chars() > budget {
                        out.skipped.push(Skipped {
                            file: file.path.clone(),
                            reason: format!("line {} is too long to review in one request", hunk.new_start),
                            by_design: false,
                        });
                        continue;
                    }
                    if !part.hunks.is_empty() && part.chars() + hunk.chars() > budget {
                        let mut next = part.clone();
                        next.hunks.clear();
                        let done = std::mem::replace(&mut part, next);
                        push(done, &mut out, &mut current, &mut size);
                    }
                    part.hunks.push(hunk);
                }
            }
            if !part.hunks.is_empty() {
                push(part, &mut out, &mut current, &mut size);
            }
        }
    }
    if !current.is_empty() {
        out.batches.push(current);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::types::LineKind;

    fn file(path: &str, hunks: usize, lines: usize) -> DiffFile {
        let hunk = |n: usize| Hunk {
            old_start: 1,
            new_start: (n * 1000 + 1) as u32,
            header: String::new(),
            lines: (0..lines).map(|i| DiffLine { kind: LineKind::Added, old: None, new: Some((n * 1000 + i + 1) as u32), text: "x".repeat(88) }).collect(),
        };
        DiffFile { path: path.into(), old_path: None, status: FileStatus::Modified, binary: false, hunks: (0..hunks).map(hunk).collect() }
    }

    #[test]
    fn what_should_not_be_sent_is_skipped_with_its_reason() {
        let mut files = vec![file("src/a.rs", 1, 3)];
        for p in ["Cargo.lock", "web/package-lock.json", ".env", "config/.env.production", "certs/server.pem", "app/dist/x.js", "a.min.js", "node_modules/x/i.js"] {
            files.push(file(p, 1, 3));
        }
        files.push(file(".env.example", 1, 3));
        files.push(DiffFile { binary: true, ..file("logo.png", 0, 0) });
        files.push(DiffFile { status: FileStatus::Deleted, ..file("old.rs", 1, 2) });
        files.push(file("moved.rs", 0, 0));
        let plan = plan(files, DEFAULT_BATCH_CHARS, &Globs::none());
        let sent: Vec<&str> = plan.batches.iter().flatten().map(|f| f.path.as_str()).collect();
        assert_eq!(sent, ["src/a.rs", ".env.example"]);
        assert_eq!(plan.skipped.len(), 11);
        assert!(plan.skipped.iter().find(|s| s.file == ".env").unwrap().reason.contains("secrets"));
    }

    #[test]
    fn batches_stay_under_the_budget_and_a_large_file_is_split_by_hunk() {
        // Each hunk is 10 lines of 100 characters: about 1,000.
        let plan = plan(vec![file("a.rs", 1, 10), file("b.rs", 1, 10), file("big.rs", 5, 10), file("huge.rs", 1, 40)], 2_500, &Globs::none());
        for batch in &plan.batches {
            assert!(batch.iter().map(DiffFile::chars).sum::<usize>() <= 2_500);
        }
        let big_hunks: usize = plan.batches.iter().flatten().filter(|f| f.path == "big.rs").map(|f| f.hunks.len()).sum();
        assert_eq!(big_hunks, 5);
        assert!(plan.batches.len() >= 3);
        // The 40-line change is cut by lines: nothing is skipped, every line
        // is still there, in order, each piece numbered from its own line.
        assert!(plan.skipped.is_empty(), "{:?}", plan.skipped);
        let huge: Vec<&Hunk> = plan.batches.iter().flatten().filter(|f| f.path == "huge.rs").flat_map(|f| &f.hunks).collect();
        assert!(huge.len() >= 2);
        let lines: Vec<u32> = huge.iter().flat_map(|h| h.lines.iter().filter_map(|l| l.new)).collect();
        assert_eq!(lines, (1..=40).collect::<Vec<u32>>());
        for h in &huge {
            assert_eq!(Some(h.new_start), h.lines[0].new);
            assert!(h.header.contains("part "), "{}", h.header);
        }
    }

    #[test]
    fn only_a_single_line_too_long_for_a_request_is_skipped() {
        let mut f = file("min.rs", 1, 3);
        f.hunks[0].lines[1].text = "x".repeat(5_000);
        let plan = plan(vec![f], 2_500, &Globs::none());
        assert_eq!(plan.skipped.len(), 1);
        assert!(plan.skipped[0].reason.contains("line 2 is too long") && !plan.skipped[0].by_design, "{:?}", plan.skipped);
        let kept: Vec<u32> = plan.batches.iter().flatten().flat_map(|f| &f.hunks).flat_map(|h| h.lines.iter().filter_map(|l| l.new)).collect();
        assert_eq!(kept, [1, 3]);
    }

    #[test]
    fn a_file_a_rule_ignores_is_listed_as_skipped_by_design_with_its_pattern() {
        let ignore = Globs::checked(&["generated/**".into(), "*.gen.ts".into()], crate::shared::globs::Kind::Path, "path to ignore").unwrap();
        let plan = plan(vec![file("src/a.rs", 1, 3), file("generated/x/b.rs", 1, 3), file("src/c.gen.ts", 1, 3)], DEFAULT_BATCH_CHARS, &ignore);
        let sent: Vec<&str> = plan.batches.iter().flatten().map(|f| f.path.as_str()).collect();
        assert_eq!(sent, ["src/a.rs"]);
        let skipped: Vec<(&str, &str, bool)> = plan.skipped.iter().map(|s| (s.file.as_str(), s.reason.as_str(), s.by_design)).collect();
        assert_eq!(skipped, [
            ("generated/x/b.rs", "ignored by this repository's review rules (generated/**)", true),
            ("src/c.gen.ts", "ignored by this repository's review rules (*.gen.ts)", true),
        ]);
    }
}
