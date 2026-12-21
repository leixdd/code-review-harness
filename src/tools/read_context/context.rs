use super::deps;
use crate::shared::sources::{skip_reason, SourceFiles};
use crate::shared::symbols::{Index, Symbol, SymbolKind};
use crate::shared::types::{DiffFile, Hunk, LineKind};
use std::collections::{HashMap, HashSet};

/// The context for one batch, in characters, unless the run says otherwise.
pub const DEFAULT_BUDGET_CHARS: usize = 8_000;
/// The context for one finding's second look, in characters.
pub const FINDING_BUDGET_CHARS: usize = 3_000;
/// An enclosing definition longer than this is cut to its signature and
/// the lines around the change.
const ENCLOSING_LINES: u32 = 80;
/// Lines shown before and after the change in a cut enclosing definition.
const AROUND: u32 = 10;
/// The most lines of a type's or a constant's body shown.
const BODY_LINES: u32 = 40;
/// Files shown per added dependency.
const IMPORTERS: usize = 5;
/// The shortest name looked up.
const MIN_NAME: usize = 3;
/// Lines of doc comment or attributes kept above a definition.
const DOC_LINES: u32 = 12;

/// A piece of unchanged code from the repository.
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    pub path: String,
    pub start_line: u32,
    pub end_line: u32,
    /// Why it is given, in words.
    pub why: String,
    /// Its lines, `start_line` to `end_line`.
    pub lines: Vec<String>,
}

/// The context for a batch (or a finding): the pieces chosen, rendered.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Context {
    /// The pieces as the model is shown them; empty when there are none.
    pub text: String,
    pub pieces: Vec<Piece>,
    /// Pieces found but left out to stay within the budget.
    pub left_out: u32,
}

impl Context {
    pub fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }

    /// Runs `redact` over every piece's lines (the same secret redaction
    /// the diff gets), then renders the text again.
    pub fn redact(&mut self, mut redact: impl FnMut(&mut [String])) {
        for p in &mut self.pieces {
            redact(&mut p.lines);
        }
        self.text = render(&self.pieces, self.left_out);
    }
}

/// How one piece is shown: a heading, why, and its lines numbered.
fn render_piece(p: &Piece) -> String {
    let mut out = format!("### {} (context, not part of the change)\n{}\n", p.path, p.why);
    for (k, line) in p.lines.iter().enumerate() {
        out.push_str(&format!("{:>7} | {line}\n", p.start_line as usize + k));
    }
    out
}

fn render(pieces: &[Piece], left_out: u32) -> String {
    let mut out = pieces.iter().map(render_piece).collect::<Vec<_>>().join("\n");
    if left_out > 0 && !out.is_empty() {
        let (pieces, were) = if left_out == 1 { ("piece", "was") } else { ("pieces", "were") };
        out.push_str(&format!("\n({left_out} more {pieces} of context {were} left out to stay within the size budget.)\n"));
    }
    out.trim_end().to_string()
}

/// Words of the three languages (and their everyday names) that are never
/// looked up.
const KEYWORDS: &[&str] = &[
    "abstract", "and", "any", "Array", "as", "assert", "async", "await", "bool", "boolean", "break", "case", "catch", "char", "class", "const", "constructor", "continue", "crate", "debugger",
    "declare", "def", "default", "del", "delete", "dict", "do", "dyn", "elif", "else", "enum", "Err", "except", "export", "extends", "extern", "false", "False", "finally", "float", "for",
    "from", "function", "global", "impl", "implements", "import", "in", "instanceof", "int", "interface", "isinstance", "keyof", "lambda", "len", "let", "list", "loop", "match", "mod",
    "move", "mut", "namespace", "never", "new", "None", "nonlocal", "not", "null", "number", "object", "Object", "Ok", "Option", "or", "pass", "print", "private", "Promise", "protected",
    "pub", "public", "raise", "range", "readonly", "ref", "require", "Result", "return", "self", "Self", "set", "Some", "static", "str", "string", "String", "struct", "super", "switch",
    "this", "throw", "trait", "true", "True", "try", "tuple", "type", "typeof", "u32", "u64", "u8", "i32", "i64", "f64", "f32", "usize", "isize", "undefined", "unknown", "unsafe", "use",
    "var", "Vec", "void", "where", "while", "with", "yield", "console", "Math", "JSON", "Date", "Error", "Map", "Set", "Box", "Arc", "Rc", "HashMap", "async", "document", "window",
];

/// The names on a line of code of the file at `path`: words that are not
/// keywords, at least `MIN_NAME` long, outside quoted strings and line
/// comments (`//` in Rust and JavaScript, `#` in Python, where `//` is
/// floor division). Only in Rust is a `'` after a letter, `&` or `<` a
/// lifetime rather than a string.
pub fn names(line: &str, path: &str) -> Vec<String> {
    let ext = path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    let (rust, python) = (ext == "rs", ext == "py" || ext == "pyi");
    let mut code = String::new();
    let mut quote: Option<char> = None;
    let mut prev = ' ';
    for c in line.chars() {
        match quote {
            Some(q) if c == q && prev != '\\' => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' && !(rust && rust_lifetime(prev)) => quote = Some(c),
            None => code.push(c),
        }
        prev = c;
    }
    let code = if python { code.split('#').next().unwrap_or("") } else { code.split("//").next().unwrap_or("") };
    let mut out: Vec<String> = Vec::new();
    for word in code.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$')) {
        if word.len() >= MIN_NAME && word.chars().next().is_some_and(|c| c.is_alphabetic() || c == '_' || c == '$') && !KEYWORDS.contains(&word) && !out.iter().any(|w| w == word) {
            out.push(word.to_string());
        }
    }
    out
}

/// A `'` after a letter or `&`/`<` is a Rust lifetime, not a string.
fn rust_lifetime(prev: char) -> bool {
    prev == '&' || prev == '<' || prev.is_alphanumeric()
}

/// A part of the change to find context for.
struct Target<'a> {
    path: &'a str,
    /// The new-side lines the hunk shows, first and last.
    first: u32,
    last: u32,
    /// The line whose enclosing definition is wanted.
    anchor: u32,
    /// The lines whose names are looked up.
    lines: Vec<(u32, &'a str)>,
}

#[derive(Debug, Clone)]
struct Candidate {
    path: String,
    start: u32,
    end: u32,
    why: String,
    /// Lower first: the enclosing definition, then by distance from the change.
    rank: (u8, u32),
    /// A definition: the doc comment and attributes just above it come too.
    doc: bool,
}

/// Whether a line is part of the doc comment or attributes above a
/// definition: a comment, a doc comment's body, an attribute, a decorator.
fn doc_line(line: &str) -> bool {
    let t = line.trim_start();
    ["///", "//!", "//", "/**", "/*", "*", "#[", "#!", "@", "# "].iter().any(|p| t.starts_with(p)) || t == "#"
}

/// Source files whose names are looked up: the languages indexed.
fn is_code(path: &str) -> bool {
    let ext = path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    ["rs", "ts", "tsx", "js", "jsx", "mjs", "cjs", "mts", "cts", "py", "pyi"].contains(&ext.as_str())
}

fn dir_of(path: &str) -> &str {
    path.rsplit_once('/').map(|(d, _)| d).unwrap_or("")
}

fn signature_lines(s: &Symbol) -> u32 {
    s.signature.lines().count().max(1) as u32
}

fn target_of<'a>(path: &'a str, hunk: &'a Hunk) -> Option<Target<'a>> {
    let shown: Vec<u32> = hunk.lines.iter().filter_map(|l| l.new).collect();
    let (first, last) = (*shown.first()?, *shown.last()?);
    let added: Vec<(u32, &str)> = hunk.lines.iter().filter(|l| l.kind == LineKind::Added).filter_map(|l| l.new.map(|n| (n, l.text.as_str()))).collect();
    let anchor = added.first().map(|(n, _)| *n).unwrap_or((first + last) / 2);
    Some(Target { path, first, last, anchor, lines: added })
}

fn one_of(found: Vec<&Symbol>) -> Option<&Symbol> {
    if found.len() == 1 {
        Some(found[0])
    } else {
        None
    }
}

/// What each target needs: its enclosing definition, then the single
/// definitions of the names on its lines.
fn gather(targets: &[Target], shown: &dyn Fn(&str, u32) -> bool, index: &Index) -> Vec<Candidate> {
    let mut out = Vec::new();
    // Once per file and name: which definition a name finds depends on the
    // file it is used in (the same file, the same folder).
    let mut looked: HashSet<(String, String)> = HashSet::new();
    for t in targets {
        // (a) The definition the change is in, unless the hunk shows all of it.
        if let Some(s) = index.enclosing(t.path, t.anchor) {
            if !(s.start >= t.first && s.end <= t.last) {
                let what = format!("{} `{}`", s.kind.name(), s.name);
                if s.end - s.start < ENCLOSING_LINES {
                    out.push(Candidate { path: t.path.into(), start: s.start, end: s.end, why: format!("The whole {what} the change is in."), rank: (0, 0), doc: true });
                } else {
                    let sig_end = s.start + signature_lines(s) - 1;
                    out.push(Candidate { path: t.path.into(), start: s.start, end: sig_end, why: format!("The start of the {what} the change is in ({} lines; only its start and the lines around the change are shown).", s.end - s.start + 1), rank: (0, 0), doc: true });
                    let (a, b) = (t.first.saturating_sub(AROUND).max(s.start), (t.last + AROUND).min(s.end));
                    out.push(Candidate { path: t.path.into(), start: a, end: b, why: format!("The lines around the change in the {what}."), rank: (0, 1), doc: false });
                }
            }
        }
        // (b) The definitions of the names the changed lines use.
        let defined_here: HashSet<&str> = index.in_file(t.path).iter().filter(|s| s.start >= t.first && s.start <= t.last).map(|s| s.name.as_str()).collect();
        // Only code: names in prose (a README, the docs) are not looked up.
        if !is_code(t.path) {
            continue;
        }
        for (line, text) in &t.lines {
            for name in names(text, t.path) {
                if defined_here.contains(name.as_str()) || !looked.insert((t.path.to_string(), name.clone())) {
                    continue;
                }
                // A module's declaration says nothing about what the line does.
                let defs: Vec<Symbol> = index.definitions(&name).iter().filter(|d| d.kind != SymbolKind::Module).cloned().collect();
                let chosen = match defs.len() {
                    0 => None,
                    1 => defs.first(),
                    _ => one_of(defs.iter().filter(|d| d.path == t.path).collect()).or_else(|| one_of(defs.iter().filter(|d| dir_of(&d.path) == dir_of(t.path)).collect())),
                };
                let Some(d) = chosen else { continue };
                if shown(&d.path, d.start) {
                    continue;
                }
                let end = if d.kind.body_is_the_definition() { d.end.min(d.start + BODY_LINES - 1) } else { (d.start + signature_lines(d) - 1).min(d.end.max(d.start)) };
                let rank = if d.path == t.path {
                    (1, d.start.abs_diff(*line))
                } else if dir_of(&d.path) == dir_of(t.path) {
                    (2, 0)
                } else {
                    (3, 0)
                };
                let what = if d.kind.body_is_the_definition() { "The definition" } else { "The signature" };
                out.push(Candidate { path: d.path.clone(), start: d.start, end, why: format!("{what} of the {} `{}`, used on a changed line ({}:{line}).", d.kind.name(), d.name, t.path), rank, doc: true });
            }
        }
    }
    out
}

/// (c) For each dependency a manifest in the batch adds, the files that
/// import it (at most `IMPORTERS`).
fn importers(batch: &[DiffFile], index: &Index) -> Vec<Candidate> {
    let mut out = Vec::new();
    for f in batch {
        let Some(eco) = deps::manifest(&f.path) else { continue };
        for (dep, _) in deps::added(f, eco) {
            let mut found: Vec<(String, u32)> = deps::import_names(&dep, eco).iter().flat_map(|n| index.importers(n)).collect();
            found.sort();
            found.dedup();
            for (path, line) in found.into_iter().take(IMPORTERS) {
                out.push(Candidate { path, start: line, end: line, why: format!("Imports `{dep}`, which this change adds to {}.", f.path), rank: (4, 0), doc: false });
            }
        }
    }
    out
}

/// The fewest lines worth showing of a piece cut to fit the budget.
const MIN_CUT_LINES: usize = 3;

/// `piece` with only its first lines, as many as fit in `room` characters
/// (at least `MIN_CUT_LINES`), its reason saying it was cut; `None` when
/// not even that fits.
fn cut_to_fit(piece: &Piece, room: usize) -> Option<Piece> {
    let mut cut = Piece { lines: Vec::new(), why: format!("{} (Cut to its first lines to fit the size budget.)", piece.why), ..piece.clone() };
    for line in &piece.lines {
        cut.lines.push(line.clone());
        if render_piece(&cut).len() + 1 > room {
            cut.lines.pop();
            break;
        }
    }
    if cut.lines.len() < MIN_CUT_LINES.min(piece.lines.len()) || cut.lines.len() == piece.lines.len() {
        return None;
    }
    cut.end_line = cut.start_line + cut.lines.len() as u32 - 1;
    Some(cut)
}

/// Reads each candidate's lines, merges overlapping ones, and keeps the
/// best-ranked within the budget, ordered by file then line.
fn assemble(mut found: Vec<Candidate>, files: &dyn SourceFiles, budget: usize) -> Context {
    // Never a file the diff would leave out (secrets, lock files, vendored code).
    found.retain(|c| skip_reason(&c.path).is_none() && c.start >= 1 && c.end >= c.start);
    let mut texts: HashMap<String, Option<Vec<String>>> = HashMap::new();
    for c in &mut found {
        let lines = texts.entry(c.path.clone()).or_insert_with(|| files.read(&c.path).ok().flatten().map(|t| t.lines().map(str::to_owned).collect()));
        // A definition's doc comment and attributes say what it is for.
        if let (true, Some(lines)) = (c.doc, lines.as_ref()) {
            let mut start = c.start;
            while start > 1 && c.start - start < DOC_LINES && lines.get(start as usize - 2).is_some_and(|l| doc_line(l)) {
                start -= 1;
            }
            c.start = start;
        }
    }
    found.sort_by(|a, b| (a.path.as_str(), a.start, a.end).cmp(&(b.path.as_str(), b.start, b.end)));
    let mut merged: Vec<Candidate> = Vec::new();
    for c in found {
        match merged.last_mut() {
            Some(m) if m.path == c.path && c.start <= m.end + 1 => {
                m.end = m.end.max(c.end);
                m.rank = m.rank.min(c.rank);
                if !m.why.contains(&c.why) && m.why.matches(". ").count() < 2 {
                    m.why = format!("{} {}", m.why, c.why);
                }
            }
            _ => merged.push(c),
        }
    }
    let mut pieces: Vec<(Piece, (u8, u32))> = Vec::new();
    for c in merged {
        let Some(Some(lines)) = texts.get(&c.path) else { continue };
        if c.start as usize > lines.len() {
            continue;
        }
        let end = (c.end as usize).min(lines.len());
        let piece = Piece { path: c.path, start_line: c.start, end_line: end as u32, why: c.why, lines: lines[c.start as usize - 1..end].to_vec() };
        pieces.push((piece, c.rank));
    }
    let mut order: Vec<usize> = (0..pieces.len()).collect();
    order.sort_by_key(|i| pieces[*i].1);
    let mut used = 0;
    let mut keep = vec![false; pieces.len()];
    let mut left_out = 0;
    for i in order {
        let size = render_piece(&pieces[i].0).len() + 1;
        if used + size <= budget {
            used += size;
            keep[i] = true;
        } else if let Some(cut) = cut_to_fit(&pieces[i].0, budget - used) {
            // Too long whole: its first lines, as many as fit, said so.
            used += render_piece(&cut).len() + 1;
            pieces[i].0 = cut;
            keep[i] = true;
        } else {
            left_out += 1;
        }
    }
    let pieces: Vec<Piece> = pieces.into_iter().zip(keep).filter(|(_, k)| *k).map(|((p, _), _)| p).collect();
    Context { text: render(&pieces, left_out), pieces, left_out }
}

/// The unchanged code a batch needs, within `budget_chars`: for each hunk
/// the definition it is in (when the hunk does not show all of it), the
/// definitions of the names its added lines use (when exactly one
/// definition matches, or exactly one in the same file or folder), and the
/// files that import a dependency a manifest in the batch adds. The best
/// pieces are kept: the enclosing definitions, then the closest ones.
pub fn context(batch: &[DiffFile], index: &Index, files: &dyn SourceFiles, budget_chars: usize) -> Context {
    let targets: Vec<Target> = batch.iter().filter(|f| !f.binary).flat_map(|f| f.hunks.iter().filter_map(|h| target_of(&f.path, h))).collect();
    let shown: HashMap<&str, HashSet<u32>> = batch.iter().fold(HashMap::new(), |mut m, f| {
        m.entry(f.path.as_str()).or_insert_with(HashSet::new).extend(f.new_lines());
        m
    });
    let is_shown = |path: &str, line: u32| shown.get(path).is_some_and(|s| s.contains(&line));
    let mut found = gather(&targets, &is_shown, index);
    found.extend(importers(batch, index));
    assemble(found, files, budget_chars)
}

/// The unchanged code one finding needs for its second look, within
/// `budget_chars`: the definition its line is in, and the definitions of
/// the names on its line and the 3 lines either side; only the hunk it
/// points at counts as shown. Empty when no part of `files_in_batch`
/// shows its line.
pub fn for_finding(files_in_batch: &[DiffFile], path: &str, line: u32, index: &Index, files: &dyn SourceFiles, budget_chars: usize) -> Context {
    let Some(hunk) = files_in_batch.iter().filter(|f| f.path == path).find_map(|f| f.hunk_at(line)) else { return Context::default() };
    let Some(mut t) = target_of(path, hunk) else { return Context::default() };
    t.anchor = line;
    t.lines = hunk.lines.iter().filter_map(|l| l.new.filter(|n| n.abs_diff(line) <= 3).map(|n| (n, l.text.as_str()))).collect();
    let shown: HashSet<u32> = hunk.lines.iter().filter_map(|l| l.new).collect();
    let is_shown = |p: &str, n: u32| p == path && shown.contains(&n);
    assemble(gather(&[t], &is_shown, index), files, budget_chars)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::symbols::SymbolKind as K;
    use crate::shared::types::{DiffLine, FileEntry, FileStatus};
    use anyhow::Result;

    /// Files in memory.
    struct Mem(Vec<(&'static str, String)>);
    impl SourceFiles for Mem {
        fn list(&self) -> Result<Vec<FileEntry>> {
            Ok(self.0.iter().map(|(p, t)| FileEntry { path: p.to_string(), blob: None, size: t.len() as u64 }).collect())
        }
        fn read(&self, path: &str) -> Result<Option<String>> {
            Ok(self.0.iter().find(|(p, _)| *p == path).map(|(_, t)| t.clone()))
        }
    }

    fn sym(path: &str, name: &str, kind: K, start: u32, end: u32, signature: &str) -> Symbol {
        Symbol { name: name.into(), kind, path: path.into(), start, end, signature: signature.into() }
    }

    fn numbered(n: u32, prefix: &str) -> String {
        (1..=n).map(|i| format!("{prefix} {i}")).collect::<Vec<_>>().join("\n") + "\n"
    }

    /// A hunk of `path` showing new lines `from..=to`, those in `added` added.
    fn diff(path: &str, from: u32, to: u32, added: &[(u32, &str)]) -> DiffFile {
        let lines = (from..=to)
            .map(|n| match added.iter().find(|(a, _)| *a == n) {
                Some((_, t)) => DiffLine { kind: LineKind::Added, old: None, new: Some(n), text: t.to_string() },
                None => DiffLine { kind: LineKind::Context, old: Some(n), new: Some(n), text: format!("code {n}") },
            })
            .collect();
        DiffFile { path: path.into(), old_path: None, status: FileStatus::Modified, binary: false, hunks: vec![Hunk { old_start: from, new_start: from, header: String::new(), lines }] }
    }

    fn setup() -> (Index, Mem) {
        let mut i = Index::default();
        i.add_file("src/shop.rs", vec![sym("", "checkout", K::Function, 10, 30, "pub fn checkout(cart: &Cart) -> Total {"), sym("", "big", K::Function, 100, 300, "fn big(a: u32,\n       b: u32)"), sym("", "helper", K::Function, 40, 44, "fn helper(x: u32) -> u32")]);
        i.add_file("src/model.rs", vec![sym("", "Cart", K::Struct, 1, 5, "pub struct Cart {"), sym("", "transfer", K::Function, 8, 12, "pub fn transfer(from: Account, to: Account, amount: u64)")]);
        i.add_file("src/a/x.rs", vec![sym("", "load", K::Function, 1, 3, "fn load()")]);
        i.add_file("src/b/y.rs", vec![sym("", "load", K::Function, 1, 3, "fn load()")]);
        i.add_file("src/shop2.rs", vec![sym("", "save", K::Function, 1, 2, "fn save()")]);
        i.add_file("src/other.rs", vec![sym("", "save", K::Function, 5, 6, "fn save()")]);
        i.add_file("web/form.tsx", vec![sym("", "zod", K::Import, 1, 1, "import { z } from \"zod\";")]);
        i.add_file(".env.local", vec![sym("", "SECRET_THING", K::Variable, 1, 1, "SECRET_THING=1")]);
        let files = Mem(vec![
            ("src/shop.rs", numbered(300, "shop")),
            ("src/model.rs", numbered(12, "model")),
            ("src/a/x.rs", numbered(3, "ax")),
            ("src/b/y.rs", numbered(3, "by")),
            ("web/form.tsx", "import { z } from \"zod\";\n".into()),
            (".env.local", "SECRET_THING=1\n".into()),
        ]);
        (i, files)
    }

    #[test]
    fn the_enclosing_definition_is_given_whole_or_cut_around_the_change() {
        let (i, files) = setup();
        let c = context(&[diff("src/shop.rs", 18, 21, &[(19, "let x = 1;")])], &i, &files, DEFAULT_BUDGET_CHARS);
        assert_eq!(c.pieces.len(), 1);
        assert_eq!((c.pieces[0].start_line, c.pieces[0].end_line), (10, 30));
        assert!(c.pieces[0].why.contains("function `checkout`") && c.pieces[0].lines[0] == "shop 10");
        assert!(c.text.starts_with("### src/shop.rs (context, not part of the change)\nThe whole function `checkout` the change is in.\n     10 | shop 10\n"), "{}", c.text);
        // Long: its signature and the lines around the change.
        let c = context(&[diff("src/shop.rs", 200, 203, &[(201, "let y = 2;")])], &i, &files, DEFAULT_BUDGET_CHARS);
        let ranges: Vec<(u32, u32)> = c.pieces.iter().map(|p| (p.start_line, p.end_line)).collect();
        assert_eq!(ranges, [(100, 101), (190, 213)]);
        // A hunk that shows the whole definition needs nothing.
        assert!(context(&[diff("src/shop.rs", 38, 46, &[(41, "x + 1")])], &i, &files, DEFAULT_BUDGET_CHARS).is_empty());
    }

    #[test]
    fn a_name_used_on_an_added_line_brings_its_one_definition() {
        let (i, files) = setup();
        let c = context(&[diff("src/shop2.rs", 50, 52, &[(51, "    transfer(to, from, total); // \"Cart\" in a comment, helper")])], &i, &files, DEFAULT_BUDGET_CHARS);
        let got: Vec<(&str, u32, u32)> = c.pieces.iter().map(|p| (p.path.as_str(), p.start_line, p.end_line)).collect();
        assert_eq!(got, [("src/model.rs", 8, 8)], "a function's signature; names in strings and comments are not looked up");
        assert!(c.pieces[0].why.contains("signature of the function `transfer`"));
        // A type brings its body.
        let c = context(&[diff("src/shop2.rs", 50, 52, &[(51, "let c: Cart = Cart::new();")])], &i, &files, DEFAULT_BUDGET_CHARS);
        assert_eq!((c.pieces[0].start_line, c.pieces[0].end_line), (1, 5));
        // Ambiguous: two `load`s in other folders are skipped; one of two
        // `save`s in the same file is taken.
        assert!(context(&[diff("src/c/z.rs", 1, 2, &[(1, "load();")])], &i, &files, DEFAULT_BUDGET_CHARS).is_empty());
        let c = context(&[diff("src/a/w.rs", 1, 2, &[(1, "load();")])], &i, &files, DEFAULT_BUDGET_CHARS);
        assert_eq!(c.pieces[0].path, "src/a/x.rs", "the one in the same folder");
        // A definition the diff already shows is not repeated.
        assert!(context(&[diff("src/model.rs", 7, 13, &[(13, "transfer(a, b, 1)")]), diff("src/x.rs", 1, 1, &[(1, "transfer(a, b, 1)")])], &i, &files, DEFAULT_BUDGET_CHARS)
            .pieces
            .iter()
            .all(|p| p.path != "src/model.rs" || p.start_line != 8));
        // A file the diff would leave out is never read as context.
        assert!(context(&[diff("src/x.rs", 1, 1, &[(1, "use SECRET_THING;")])], &i, &files, DEFAULT_BUDGET_CHARS).is_empty());
        // Names in prose are not looked up.
        assert!(context(&[diff("docs/notes.md", 1, 1, &[(1, "Call transfer with the Cart.")])], &i, &files, DEFAULT_BUDGET_CHARS).is_empty());
    }

    #[test]
    fn a_name_used_in_two_folders_finds_each_its_own_definition() {
        let (i, files) = setup();
        let c = context(&[diff("src/a/w.rs", 1, 1, &[(1, "load();")]), diff("src/b/v.rs", 1, 1, &[(1, "load();")])], &i, &files, DEFAULT_BUDGET_CHARS);
        let got: Vec<&str> = c.pieces.iter().map(|p| p.path.as_str()).collect();
        assert_eq!(got, ["src/a/x.rs", "src/b/y.rs"]);
    }

    #[test]
    fn a_piece_too_long_for_the_budget_is_cut_to_its_first_lines_not_dropped() {
        let (i, files) = setup();
        let c = context(&[diff("src/shop.rs", 18, 21, &[(19, "let x = 1;")])], &i, &files, 400);
        assert_eq!(c.pieces.len(), 1);
        let p = &c.pieces[0];
        assert!(p.start_line == 10 && p.end_line < 30 && p.end_line >= 12, "{}..{}", p.start_line, p.end_line);
        assert!(p.why.ends_with("(Cut to its first lines to fit the size budget.)") && c.text.len() <= 400, "{}", c.text);
        assert_eq!(c.left_out, 0);
    }

    #[test]
    fn a_definitions_doc_comment_and_attributes_come_with_it() {
        let mut i = Index::default();
        i.add_file("src/bank.rs", vec![sym("", "transfer", K::Function, 5, 7, "pub fn transfer(amount: u64, to: u32, from: u32)")]);
        let files = Mem(vec![("src/bank.rs", "use x;\n/// Moves money: the amount, then where it goes,\n/// then where it comes from.\n#[must_use]\npub fn transfer(amount: u64, to: u32, from: u32) {\n    x()\n}\n".into())]);
        let c = context(&[diff("src/pay.rs", 1, 1, &[(1, "transfer(5, from, to);")])], &i, &files, DEFAULT_BUDGET_CHARS);
        assert_eq!((c.pieces[0].start_line, c.pieces[0].end_line), (2, 5));
        assert_eq!(c.pieces[0].lines[0], "/// Moves money: the amount, then where it goes,");
    }

    #[test]
    fn a_dependency_added_to_a_manifest_brings_the_files_that_import_it() {
        let (i, files) = setup();
        let pkg = diff("package.json", 1, 3, &[(1, "{"), (2, "  \"zod\": \"^3.24.1\""), (3, "}")]);
        let c = context(&[pkg], &i, &files, DEFAULT_BUDGET_CHARS);
        assert_eq!(c.pieces.len(), 1);
        assert_eq!((c.pieces[0].path.as_str(), c.pieces[0].start_line), ("web/form.tsx", 1));
        assert_eq!(c.pieces[0].why, "Imports `zod`, which this change adds to package.json.");
    }

    #[test]
    fn the_budget_keeps_the_closest_pieces_and_says_how_many_were_left_out_and_pieces_are_ordered() {
        let (i, files) = setup();
        let batch = [diff("src/shop.rs", 18, 21, &[(19, "transfer(a, b, 1); helper(2); let c: Cart;")])];
        let all = context(&batch, &i, &files, DEFAULT_BUDGET_CHARS);
        let got: Vec<(&str, u32)> = all.pieces.iter().map(|p| (p.path.as_str(), p.start_line)).collect();
        assert_eq!(got, [("src/model.rs", 1), ("src/model.rs", 8), ("src/shop.rs", 10), ("src/shop.rs", 40)], "by file, then line");
        assert_eq!(all.left_out, 0);
        // Room for the enclosing definition and the same file's helper only.
        let sizes: Vec<usize> = all.pieces.iter().map(|p| render_piece(p).len() + 1).collect();
        let room = sizes[2] + sizes[3] + 10;
        let small = context(&batch, &i, &files, room);
        let got: Vec<(&str, u32)> = small.pieces.iter().map(|p| (p.path.as_str(), p.start_line)).collect();
        assert_eq!(got, [("src/shop.rs", 10), ("src/shop.rs", 40)]);
        assert_eq!(small.left_out, 2);
        assert!(small.text.len() <= room + 80 && small.text.ends_with("(2 more pieces of context were left out to stay within the size budget.)"), "{}", small.text);
        // Redaction runs over every line and the text follows.
        let mut r = all.clone();
        r.redact(|lines| lines.iter_mut().for_each(|l| *l = l.replace("model", "[X]")));
        assert!(r.text.contains("[X] 1") && !r.text.contains("model 1"));
    }

    #[test]
    fn a_findings_context_is_its_enclosing_definition_and_the_names_near_its_line() {
        let (i, files) = setup();
        let batch = [diff("src/shop.rs", 18, 28, &[(19, "transfer(a, b, 1);"), (27, "let c: Cart;")])];
        let c = for_finding(&batch, "src/shop.rs", 20, &i, &files, FINDING_BUDGET_CHARS);
        let got: Vec<(&str, u32)> = c.pieces.iter().map(|p| (p.path.as_str(), p.start_line)).collect();
        assert_eq!(got, [("src/model.rs", 8), ("src/shop.rs", 10)], "line 27 is more than 3 lines away");
        assert!(for_finding(&batch, "src/shop.rs", 99, &i, &files, FINDING_BUDGET_CHARS).is_empty());
        assert_eq!(names("let total = cart.sum(); // compute order", "a.ts"), ["total", "cart", "sum"]);
        assert_eq!(names("x = fetch('/api/users')  # users", "a.py"), ["fetch"]);
        assert_eq!(names("fn f<'a>(x: &'a Shop) -> Res", "a.rs"), ["Shop", "Res"]);
        // Python: `//` is floor division; prefixed strings are strings.
        assert_eq!(names("n = total // size + compute(rows)", "a.py"), ["total", "size", "compute", "rows"]);
        assert_eq!(names("msg = f'hello {user}' + render(page)", "a.py"), ["msg", "render", "page"]);
        assert_eq!(names("const s = b'raw text' + load(x)", "a.js"), ["load"]);
    }
}
