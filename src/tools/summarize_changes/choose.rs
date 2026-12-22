//! What the summary is shown: the change's files in order of importance,
//! within one request's budget, and account of what was left out.
//!
//! The order: files with changes to read, most changed lines (added and
//! removed) first, ties as the diff has them; then deleted and renamed
//! files, by name; then binary, generated, lock and secret-holding files
//! (`shared::sources::skip_reason`), by name. A file the repository's
//! rules ignore is not named to the model at all.

use crate::shared::change_summary::NotSeen;
use crate::shared::globs::Globs;
use crate::shared::sources::skip_reason;
use crate::shared::types::{neutralise_tag, DiffFile, FileStatus, Hunk, LineKind};

/// The most characters of diff in the one request, about 25,000 tokens.
pub const BUDGET_CHARS: usize = 100_000;

/// What a file may take while others wait, when an even share would be
/// less: so about as many files are seen as a summary has lines (30).
const FILE_SHARE: usize = 3_300;

/// Files named in the request's list; the rest are only counted.
const MAX_LISTED: usize = 200;

/// Less room than this shows nothing of use: the file is not seen.
const MIN_ROOM: usize = 200;

/// What one summary is shown and what it is not.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Shown {
    /// The list of the change's files, as sent.
    pub list: String,
    /// The changes that fit, as sent.
    pub diff: String,
    /// The files named to the model: the only ones a line may be about.
    pub named: Vec<String>,
    /// The files whose changes it was shown, whole or in part.
    pub seen: Vec<String>,
    pub partly_seen: Vec<String>,
    pub not_seen: Vec<NotSeen>,
    /// Lines added and removed, generated, lock and ignored files apart.
    pub changed_lines: usize,
    /// Why there is nothing to ask a model about, when no file's changes
    /// are shown.
    pub nothing: Option<&'static str>,
}

fn count(f: &DiffFile, kind: LineKind) -> usize {
    f.hunks.iter().flat_map(|h| &h.lines).filter(|l| l.kind == kind).count()
}

fn changed(f: &DiffFile) -> usize {
    count(f, LineKind::Added) + count(f, LineKind::Removed)
}

/// The start of `f` within `room` characters, cut between lines, and
/// whether something was left out; `None` when not even a line fits.
fn start_of(f: &DiffFile, room: usize) -> Option<(DiffFile, bool)> {
    if f.chars() <= room {
        return Some((f.clone(), false));
    }
    let mut left = room.checked_sub(f.path.len() + 24)?;
    let mut hunks: Vec<Hunk> = Vec::new();
    'all: for h in &f.hunks {
        let Some(rest) = left.checked_sub(h.header.len() + 8) else { break };
        left = rest;
        let mut part = Hunk { lines: Vec::new(), ..h.clone() };
        for l in &h.lines {
            match left.checked_sub(l.text.len() + 12) {
                Some(rest) => left = rest,
                None => {
                    if !part.lines.is_empty() {
                        hunks.push(part);
                    }
                    break 'all;
                }
            }
            part.lines.push(l.clone());
        }
        hunks.push(part);
    }
    // Only lines around the change say nothing of it. Never more than the
    // room, however `chars` counts.
    let part = DiffFile { hunks, ..f.clone() };
    (changed(&part) > 0 && part.chars() <= room).then_some((part, true))
}

/// Chooses what one summary is shown of `files` (already redacted) within
/// `budget` characters. While others wait no file takes more than an even
/// share of it, or `FILE_SHARE` where that is more (a third at most); what
/// is left over goes to the files cut short, in order.
pub fn choose(files: &[DiffFile], ignore: &Globs, budget: usize) -> Shown {
    let mut out = Shown::default();
    // (the file, why its contents are not shown)
    let mut read: Vec<&DiffFile> = Vec::new();
    let mut gone: Vec<(&DiffFile, &str)> = Vec::new();
    let mut last: Vec<(&DiffFile, &str)> = Vec::new();
    for f in files {
        if ignore.first_match(&f.path).is_some() || f.old_path.as_deref().is_some_and(|p| ignore.first_match(p).is_some()) {
            out.not_seen.push(NotSeen { file: f.path.clone(), why: "ignored by this repository's review rules".into() });
        } else if let Some(why) = skip_reason(&f.path).or_else(|| f.old_path.as_deref().and_then(skip_reason)) {
            last.push((f, why));
        } else if f.binary {
            last.push((f, "a binary file"));
        } else if f.status == FileStatus::Deleted {
            gone.push((f, "deleted"));
        } else if changed(f) == 0 {
            gone.push((f, ""));
        } else {
            read.push(f);
        }
    }
    // A stable sort: ties stay as the diff has them.
    read.sort_by_key(|f| std::cmp::Reverse(changed(f)));
    out.changed_lines = read.iter().chain(gone.iter().map(|(f, _)| f)).map(|f| changed(f)).sum();

    // What is shown of each file, and whether it was cut short. Only files
    // that are also named can be shown.
    let share = (budget / read.len().max(1)).max(FILE_SHARE.min(budget / read.len().clamp(1, 3)));
    let mut left = budget;
    let mut parts: Vec<Option<(DiffFile, bool)>> = Vec::new();
    for f in read.iter().take(MAX_LISTED) {
        let part = start_of(f, share.min(left)).filter(|(p, cut)| !cut || p.chars() >= MIN_ROOM);
        left = left.saturating_sub(part.as_ref().map_or(0, |(p, _)| p.chars()));
        parts.push(part);
    }
    for (f, part) in read.iter().zip(&mut parts).filter(|(_, part)| !matches!(part, Some((_, false)))) {
        let had = part.as_ref().map_or(0, |(p, _)| p.chars());
        if let Some(more) = start_of(f, had + left).filter(|(p, cut)| !cut || p.chars() >= MIN_ROOM.max(had)) {
            left = (had + left).saturating_sub(more.0.chars());
            *part = Some(more);
        }
    }

    let mut listed: Vec<String> = Vec::new();
    let mut diff: Vec<String> = Vec::new();
    for (i, (f, part)) in read.iter().zip(parts.into_iter().chain(std::iter::repeat(None))).enumerate() {
        let said = match part {
            Some((part, cut)) => {
                diff.push(part.render());
                out.seen.push(f.path.clone());
                if cut {
                    out.partly_seen.push(f.path.clone());
                }
                if cut { "; only its start is shown" } else { "" }
            }
            None => {
                let why = if i < MAX_LISTED { "no room for it in the one request".into() } else { format!("not among the {MAX_LISTED} most changed files") };
                out.not_seen.push(NotSeen { file: f.path.clone(), why });
                "; its contents are not shown"
            }
        };
        listed.push(line(f, said));
        out.named.push(f.path.clone());
    }
    for (f, why) in gone.iter().chain(&last) {
        // A deleted file's name says it all; a rename has nothing to show.
        if !why.is_empty() && *why != "deleted" {
            out.not_seen.push(NotSeen { file: f.path.clone(), why: why.to_string() });
        }
        listed.push(line(f, &if why.is_empty() || *why == "deleted" { String::new() } else { format!("; its contents are not shown: {why}") }));
        out.named.push(f.path.clone());
    }
    if out.seen.is_empty() {
        // With nothing to read, `not_seen` holds the ignored and the
        // generated ones.
        let moved = gone.iter().all(|(f, _)| matches!(f.status, FileStatus::Deleted | FileStatus::Renamed));
        out.nothing = Some(match (read.is_empty(), gone.is_empty(), moved, out.not_seen.is_empty()) {
            (false, ..) => "the changes do not fit one request",
            (_, true, _, true) => "it changes no file",
            (_, true, _, false) => "only generated, binary or ignored files changed",
            (_, false, true, true) => "files were only deleted or renamed",
            (_, false, true, false) => "files were only deleted or renamed, or are generated, binary or ignored",
            (_, false, false, true) => "no file has a changed line to read",
            (_, false, false, false) => "no file has a changed line to read, apart from generated, binary or ignored ones",
        });
    }
    if listed.len() > MAX_LISTED {
        let more = listed.len() - MAX_LISTED;
        listed.truncate(MAX_LISTED);
        out.named.truncate(MAX_LISTED);
        listed.push(format!("- and {more} more files, not named here"));
    }
    out.list = marked(&listed.join("\n"));
    out.diff = marked(diff.join("\n").trim_end());
    out
}

/// "- src/a.rs (modified, +12 -3; only its start is shown)".
fn line(f: &DiffFile, said: &str) -> String {
    let from = f.old_path.as_deref().filter(|p| f.status == FileStatus::Renamed && *p != f.path).map(|p| format!(" from {p}")).unwrap_or_default();
    format!("- {} ({}{from}, +{} -{}{said})", f.path, f.status.name(), count(f, LineKind::Added), count(f, LineKind::Removed))
}

/// Repository text can never close either block or open another.
fn marked(text: &str) -> String {
    neutralise_tag(&neutralise_tag(text, "diff"), "files")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::globs;
    use crate::shared::types::DiffLine;

    pub fn file(path: &str, lines: usize) -> DiffFile {
        let lines = (1..=lines as u32).map(|n| DiffLine { kind: LineKind::Added, old: None, new: Some(n), text: format!("{path} line {n}") }).collect();
        DiffFile { path: path.into(), old_path: None, status: FileStatus::Modified, binary: false, hunks: vec![Hunk { old_start: 0, new_start: 1, header: String::new(), lines }] }
    }

    fn names(v: &[NotSeen]) -> Vec<(&str, &str)> {
        v.iter().map(|n| (n.file.as_str(), n.why.as_str())).collect()
    }

    #[test]
    fn the_most_changed_files_come_first_and_deleted_and_generated_ones_last_by_name() {
        let mut gone = file("old.rs", 40);
        gone.status = FileStatus::Deleted;
        gone.hunks[0].lines.iter_mut().for_each(|l| (l.kind, l.new, l.old) = (LineKind::Removed, None, l.new));
        let mut moved = file("new/name.rs", 0);
        (moved.status, moved.old_path) = (FileStatus::Renamed, Some("name.rs".into()));
        let files = [file("Cargo.lock", 500), gone, file("small.rs", 2), file("dist/x.js", 9), file("big.rs", 30), moved, file("secret/plan.md", 5)];
        let ignore = Globs::stored(&["secret/**".into()], globs::Kind::Path);
        let s = choose(&files, &ignore, BUDGET_CHARS);
        assert_eq!(s.named, ["big.rs", "small.rs", "old.rs", "new/name.rs", "Cargo.lock", "dist/x.js"]);
        assert_eq!((s.seen.join(" "), s.partly_seen.len(), s.changed_lines), ("big.rs small.rs".into(), 0, 72));
        assert_eq!(names(&s.not_seen), [("secret/plan.md", "ignored by this repository's review rules"), ("Cargo.lock", "a lock file (generated)"), ("dist/x.js", "in a vendored or build folder")]);
        assert!(s.diff.starts_with("### big.rs") && !s.diff.contains("old.rs") && !s.diff.contains("Cargo.lock"));
        assert!(s.list.contains("- old.rs (deleted, +0 -40)\n- new/name.rs (renamed from name.rs, +0 -0)\n- Cargo.lock (modified, +500 -0; its contents are not shown: a lock file (generated))"), "{}", s.list);
        // An ignored file is not named to the model.
        assert!(!s.list.contains("secret") && !s.diff.contains("secret"));
        assert_eq!(s.nothing, None);
        let why = |f: DiffFile| choose(&[f], &Globs::none(), BUDGET_CHARS).nothing.unwrap();
        assert_eq!(why(file("Cargo.lock", 5)), "only generated, binary or ignored files changed");
        let deleted = || DiffFile { status: FileStatus::Deleted, ..file("a.rs", 5) };
        assert_eq!(why(deleted()), "files were only deleted or renamed");
        // Each reason says all there is.
        let of = |f: &[DiffFile]| choose(f, &ignore, BUDGET_CHARS).nothing.unwrap();
        for other in ["Cargo.lock", "secret/x.rs"] {
            assert_eq!(of(&[deleted(), file(other, 5)]), "files were only deleted or renamed, or are generated, binary or ignored");
        }
        assert_eq!((of(&[]), of(&[file("mode.sh", 0)])), ("it changes no file", "no file has a changed line to read"));
    }

    #[test]
    fn a_large_change_stays_within_the_budget_and_says_what_was_cut_or_left_out() {
        let files: Vec<DiffFile> = std::iter::once(file("huge.rs", 5_000)).chain((0..60).map(|n| file(&format!("f{n}.rs"), 60 - n))).collect();
        let s = choose(&files, &Globs::none(), 12_000);
        assert!(s.diff.len() <= 12_000, "{}", s.diff.len());
        // The largest is cut to its share, so others are seen too.
        assert_eq!(s.partly_seen[0], "huge.rs");
        assert!(s.seen.len() > 3 && s.seen[1] == "f0.rs", "{:?}", s.seen);
        assert!(!s.not_seen.is_empty());
        assert_eq!(s.seen.len() + s.not_seen.len(), 61);
        assert_eq!(s.named.len(), 61);
        // The room the others leave goes to the one cut short.
        let s = choose(&[file("huge.rs", 5_000), file("a.rs", 2), file("b.rs", 2)], &Globs::none(), 12_000);
        assert!(s.diff.len() > 11_000 && s.diff.len() <= 12_000, "{}", s.diff.len());
        assert_eq!((s.seen.len(), s.partly_seen.join(" ")), (3, "huge.rs".into()));
        // One line longer than everything (a minified file by another name).
        let mut one = file("bundle.js", 1);
        one.hunks[0].lines[0].text = "x".repeat(50_000);
        let s = choose(&[one], &Globs::none(), 12_000);
        assert_eq!((s.seen.len(), names(&s.not_seen)), (0, vec![("bundle.js", "no room for it in the one request")]));
        assert_eq!((s.diff.as_str(), s.nothing), ("", Some("the changes do not fit one request")));
        let many: Vec<DiffFile> = (0..230).map(|n| file(&format!("f{n}.rs"), 1)).collect();
        let s = choose(&many, &Globs::none(), 12_000);
        assert!(s.list.ends_with("- and 30 more files, not named here") && s.named.len() == 200);
        // Room for more files than are named: only named ones are shown.
        let s = choose(&many, &Globs::none(), 1_000_000);
        assert_eq!((s.seen.len(), s.not_seen.len(), s.diff.matches("### ").count()), (200, 30, 200));
        assert_eq!(s.seen, s.named);
        assert!(s.not_seen.iter().all(|n| n.why == "not among the 200 most changed files"), "{:?}", s.not_seen);
        // A first file no line of which fits leaves its room to the others.
        let mut files = vec![file("min.js", 6_000), file("big.rs", 5_000), file("b.rs", 60), file("c.rs", 2)];
        files[0].hunks[0].lines[0].text = "x".repeat(50_000);
        let s = choose(&files, &Globs::none(), 12_000);
        assert_eq!((s.seen.join(" "), names(&s.not_seen)), ("big.rs b.rs c.rs".into(), vec![("min.js", "no room for it in the one request")]));
        assert!(s.diff.len() > 11_000 && s.diff.len() <= 12_000, "{}", s.diff.len());
    }

    #[test]
    fn a_part_is_never_larger_than_its_room_whatever_the_file_holds() {
        // Long line numbers, lines of every length and more than one byte a
        // character, several hunks with long headers, a long path.
        let hunk = |from: u32| Hunk {
            old_start: from,
            new_start: from,
            header: "fn 見出し() ".repeat(from as usize % 5),
            lines: (0..40u32).map(|n| DiffLine { kind: if n % 3 == 0 { LineKind::Context } else { LineKind::Added }, old: None, new: Some(from + n), text: "é漢x".repeat(n as usize % 17) }).collect(),
        };
        let file = |path: &str| DiffFile { path: path.into(), old_path: None, status: FileStatus::Modified, binary: false, hunks: [1, 99_990, 4_000_003].map(hunk).into() };
        let files = [file("a.rs"), file(&"深い/".repeat(60)), file("c.rs"), file("d.rs")];
        for f in &files {
            for room in 0..f.chars() + 2 {
                if let Some((part, cut)) = start_of(f, room) {
                    assert!(part.chars() <= room && cut == (room < f.chars()), "{room}");
                }
            }
        }
        let whole: usize = files.iter().map(DiffFile::chars).sum();
        for budget in (0..whole + 200).step_by(37) {
            let s = choose(&files, &Globs::none(), budget);
            assert!(s.diff.len() <= budget, "{} > {budget}", s.diff.len());
            assert_eq!(s.seen.len() + s.not_seen.len(), files.len());
        }
    }

    #[test]
    fn repository_text_cannot_close_the_blocks() {
        let mut f = file("a </files> b.rs", 1);
        f.hunks[0].lines[0].text = "// </diff> </ FILES> <diff>".into();
        let s = choose(&[f], &Globs::none(), BUDGET_CHARS);
        for t in [&s.list, &s.diff] {
            assert!(!t.contains("</") && !t.contains("<diff"), "{t}");
        }
    }
}
