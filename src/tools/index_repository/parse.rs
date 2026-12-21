//! Definitions found by plain line rules, one set per language, on the
//! masked text (`mask.rs`): where a name is defined, where its block ends
//! (by brace matching, or by indentation for Python), and the line or lines
//! that declare it. Imports are recorded too, as `SymbolKind::Import`
//! symbols named by the package or crate they import.

use super::mask::{is_name, lang_of, mask, tokens, Lang};
use crate::shared::symbols::{Symbol, SymbolKind};

/// The most lines one symbol spans: a longer block ends here.
pub const MAX_SYMBOL_LINES: usize = 200;

/// The most lines kept as a signature.
const MAX_SIGNATURE_LINES: usize = 6;

/// The symbols of one file; nothing for a language that is not indexed.
pub fn parse(path: &str, text: &str) -> Vec<Symbol> {
    let Some(lang) = lang_of(path) else { return Vec::new() };
    let original: Vec<&str> = text.lines().collect();
    let masked = mask(text, lang);
    let file = File { path, original: &original, masked: &masked };
    let mut out = match lang {
        Lang::Rust => rust(&file),
        Lang::Js => js(&file),
        Lang::Python => python(&file),
    };
    out.sort_by_key(|s| (s.start, s.kind == SymbolKind::Import));
    out
}

struct File<'a> {
    path: &'a str,
    original: &'a [&'a str],
    masked: &'a [String],
}

impl File<'_> {
    fn symbol(&self, name: &str, kind: SymbolKind, start: usize, end: usize, sig_end: usize) -> Symbol {
        let sig_end = sig_end.clamp(start, start + MAX_SIGNATURE_LINES - 1).min(self.original.len().saturating_sub(1));
        let mut signature: Vec<String> = self.original[start..=sig_end.max(start).min(self.original.len() - 1)].iter().map(|l| l.trim_end().to_string()).collect();
        if let Some(last) = signature.last_mut() {
            if kind != SymbolKind::Import && !kind.body_is_the_definition() {
                let t = last.trim_end();
                if let Some(cut) = t.strip_suffix('{') {
                    *last = cut.trim_end().to_string();
                }
            }
        }
        while signature.len() > 1 && signature.last().is_some_and(|l| l.trim().is_empty()) {
            signature.pop();
        }
        Symbol { name: name.to_string(), kind, path: self.path.to_string(), start: start as u32 + 1, end: end as u32 + 1, signature: signature.join("\n") }
    }

    /// Where the item starting on line `start` ends, and where its
    /// declaration ends (the line of its opening brace): by matching braces
    /// on the masked text. Before a block opens, a `;` with nothing open
    /// ends it; with `needs_block` false, so does the end of a line with
    /// nothing open (a one-line `const`).
    fn block_end(&self, start: usize, needs_block: bool) -> (usize, usize) {
        let (mut brace, mut paren) = (0i32, 0i32);
        let mut opened: Option<usize> = None;
        let last = (start + MAX_SYMBOL_LINES - 1).min(self.masked.len().saturating_sub(1));
        for l in start..=last {
            for c in self.masked[l].chars() {
                match c {
                    '(' | '[' => paren += 1,
                    ')' | ']' => paren = (paren - 1).max(0),
                    '{' => {
                        if brace == 0 && opened.is_none() && paren == 0 {
                            opened = Some(l);
                        }
                        brace += 1;
                    }
                    '}' => {
                        brace -= 1;
                        if brace <= 0 {
                            brace = 0;
                            if let Some(o) = opened {
                                return (l, o);
                            }
                        }
                    }
                    ';' if opened.is_none() && brace == 0 && paren == 0 => return (l, l),
                    _ => {}
                }
            }
            if !needs_block && opened.is_none() && brace == 0 && paren == 0 {
                return (l, l);
            }
        }
        (last, opened.unwrap_or(start))
    }

    /// The brace depth at the start of each line.
    fn depths(&self) -> Vec<i32> {
        let mut out = Vec::with_capacity(self.masked.len());
        let mut d = 0i32;
        for line in self.masked {
            out.push(d);
            for c in line.chars() {
                match c {
                    '{' => d += 1,
                    '}' => d = (d - 1).max(0),
                    _ => {}
                }
            }
        }
        out
    }
}

/// The first segments of paths that are not packages.
/// The first segments of paths that are not packages: the language's own
/// paths and its primitive types (`u32::MAX`, `str::from_utf8`).
const NOT_CRATES: [&str; 25] = [
    "crate", "self", "super", "Self", "std", "core", "alloc", "r", "bool", "char", "str", "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128", "isize", "f32", "f64",
];

fn rust(f: &File) -> Vec<Symbol> {
    let mut out = Vec::new();
    // Names a `use` or a `mod` binds in the file: a path starting with one
    // is not a crate.
    let mut bound: Vec<&str> = Vec::new();
    for line in f.masked {
        let t = tokens(line);
        let at = t.iter().position(|w| *w == "use" || *w == "mod");
        if let Some(k) = at.filter(|k| t[..*k].iter().all(|w| *w == "pub" || *w == "(" || *w == ")" || *w == "crate" || *w == "super" || *w == "in")) {
            bound.extend(t[k + 1..].iter().skip(1).filter(|w| is_name(w)));
            if t[k] == "mod" {
                bound.extend(t.get(k + 1).copied());
            }
        }
    }
    let mut imported: Vec<String> = Vec::new();
    for (l, line) in f.masked.iter().enumerate() {
        let t = tokens(line);
        let mut import = |name: &str| {
            if !NOT_CRATES.contains(&name) && is_name(name) && !imported.iter().any(|i| i == name) {
                imported.push(name.to_string());
                out.push(f.symbol(name, SymbolKind::Import, l, l, l));
            }
        };
        // Imports: `use x::...`, `extern crate x`, and a path `x::` whose
        // first part nothing in the file binds.
        match t.iter().position(|w| *w == "use") {
            Some(k) if t[..k].iter().all(|w| *w == "pub" || *w == "(" || *w == ")" || *w == "crate") => {
                let first = t[k + 1..].iter().find(|w| **w != ":").copied().unwrap_or("");
                import(first);
            }
            _ => {
                if let Some(k) = t.windows(2).position(|w| w == ["extern", "crate"]) {
                    import(t.get(k + 2).copied().unwrap_or(""));
                }
                for (k, w) in t.windows(3).enumerate() {
                    let starts_path = k == 0 || t[k - 1] != ":";
                    if starts_path && w[1] == ":" && w[2] == ":" && w[0].chars().next().is_some_and(|c| c.is_ascii_lowercase()) && !bound.contains(&w[0]) {
                        import(w[0]);
                    }
                }
            }
        }
        let mut i = 0;
        loop {
            match t.get(i).copied() {
                Some("pub") => {
                    i += 1;
                    if t.get(i) == Some(&"(") {
                        while i < t.len() && t[i] != ")" {
                            i += 1;
                        }
                        i += 1;
                    }
                }
                Some("async" | "unsafe" | "default") => i += 1,
                Some("extern") => {
                    i += 1;
                    if t.get(i) == Some(&"\"") {
                        i += 1;
                        while i < t.len() && t[i] != "\"" {
                            i += 1;
                        }
                        i += 1;
                    }
                }
                Some("const") if matches!(t.get(i + 1).copied(), Some("fn" | "unsafe" | "async" | "extern")) => i += 1,
                _ => break,
            }
        }
        let name_at = |k: usize| t.get(k).copied().filter(|n| is_name(n) && *n != "_");
        let (name, kind, needs_block) = match t.get(i).copied() {
            Some("fn") => (name_at(i + 1), SymbolKind::Function, true),
            Some("struct" | "union") if t.get(i) != Some(&"union") || name_at(i + 1).is_some() => (name_at(i + 1), SymbolKind::Struct, true),
            Some("enum") => (name_at(i + 1), SymbolKind::Enum, true),
            Some("trait") => (name_at(i + 1), SymbolKind::Trait, true),
            Some("type") => (name_at(i + 1), SymbolKind::Type, true),
            Some("mod") => (name_at(i + 1), SymbolKind::Module, true),
            Some("const") if t.get(i + 2) == Some(&":") => (name_at(i + 1), SymbolKind::Const, true),
            Some("static") => {
                let k = if t.get(i + 1) == Some(&"mut") { i + 2 } else { i + 1 };
                (name_at(k).filter(|_| t.get(k + 1) == Some(&":")), SymbolKind::Static, true)
            }
            Some("macro_rules") if t.get(i + 1) == Some(&"!") => (name_at(i + 2), SymbolKind::Macro, true),
            Some("impl") => (impl_name(&t[i + 1..]), SymbolKind::Impl, true),
            _ => (None, SymbolKind::Function, true),
        };
        let Some(name) = name else { continue };
        let (end, sig_end) = f.block_end(l, needs_block);
        out.push(f.symbol(name, kind, l, end, sig_end));
    }
    // A function inside an `impl` or a trait is a method.
    let holders: Vec<(u32, u32)> = out.iter().filter(|s| matches!(s.kind, SymbolKind::Impl | SymbolKind::Trait)).map(|s| (s.start, s.end)).collect();
    for s in out.iter_mut().filter(|s| s.kind == SymbolKind::Function) {
        if holders.iter().any(|(a, b)| *a < s.start && s.end <= *b) {
            s.kind = SymbolKind::Method;
        }
    }
    out
}

/// The type an `impl` is for: after `for` when there is one, else the
/// first type; its last path segment, without generics.
fn impl_name<'a>(t: &[&'a str]) -> Option<&'a str> {
    let mut i = 0;
    // The impl's own generics.
    if t.first() == Some(&"<") {
        let mut depth = 0;
        while i < t.len() {
            match t[i] {
                "<" => depth += 1,
                ">" => {
                    depth -= 1;
                    if depth == 0 {
                        i += 1;
                        break;
                    }
                }
                _ => {}
            }
            i += 1;
        }
    }
    let rest = &t[i..];
    let mut depth = 0;
    let mut for_at = None;
    for (k, tok) in rest.iter().enumerate() {
        match *tok {
            "<" => depth += 1,
            ">" => depth -= 1,
            "for" if depth == 0 => {
                for_at = Some(k);
                break;
            }
            "{" | "where" => break,
            _ => {}
        }
    }
    let ty = match for_at {
        Some(k) => &rest[k + 1..],
        None => rest,
    };
    let mut last = None;
    for tok in ty {
        match *tok {
            "<" | "{" | "where" => break,
            "&" | "mut" | "dyn" | ":" | "'" => {}
            n if is_name(n) => last = Some(n),
            _ => {}
        }
    }
    last
}

/// JavaScript and TypeScript words that may stand before a declaration.
const JS_PREFIXES: [&str; 5] = ["export", "default", "declare", "async", "abstract"];
/// Words before a class member's name.
const JS_MEMBER_PREFIXES: [&str; 11] = ["public", "private", "protected", "static", "async", "readonly", "override", "get", "set", "abstract", "*"];
/// Names that open a statement, never a method.
const JS_NOT_METHODS: [&str; 12] = ["if", "for", "while", "switch", "catch", "return", "function", "new", "await", "super", "this", "with"];

fn js(f: &File) -> Vec<Symbol> {
    let mut out = Vec::new();
    let depths = f.depths();
    let mut imported: Vec<String> = Vec::new();
    for (l, line) in f.masked.iter().enumerate() {
        let t = tokens(line);
        // Imports: the strings after `from`, `import`, `require(` and `import(`.
        if t.iter().any(|w| *w == "import" || *w == "require" || *w == "from") {
            for module in strings_on(line, f.original.get(l).copied().unwrap_or("")) {
                if let Some(root) = package_of(&module) {
                    if !imported.contains(&root) {
                        out.push(f.symbol(&root, SymbolKind::Import, l, l, l));
                        imported.push(root);
                    }
                }
            }
        }
        let mut i = 0;
        while t.get(i).is_some_and(|w| JS_PREFIXES.contains(w)) {
            i += 1;
        }
        let name_at = |k: usize| t.get(k).copied().filter(|n| is_name(n));
        let found = match t.get(i).copied() {
            Some("function") => {
                let k = if t.get(i + 1) == Some(&"*") { i + 2 } else { i + 1 };
                name_at(k).map(|n| (n, SymbolKind::Function, true))
            }
            Some("class") => name_at(i + 1).filter(|n| *n != "extends").map(|n| (n, SymbolKind::Class, true)),
            Some("interface") => name_at(i + 1).map(|n| (n, SymbolKind::Interface, true)),
            Some("type") if matches!(t.get(i + 2).copied(), Some("=" | "<")) => name_at(i + 1).map(|n| (n, SymbolKind::Type, false)),
            Some("enum") => name_at(i + 1).map(|n| (n, SymbolKind::Enum, true)),
            Some("const") if t.get(i + 1) == Some(&"enum") => name_at(i + 2).map(|n| (n, SymbolKind::Enum, true)),
            Some("namespace") => name_at(i + 1).map(|n| (n, SymbolKind::Module, true)),
            Some("const" | "let" | "var") if depths[l] == 0 && matches!(t.get(i + 2).copied(), Some("=" | ":")) => name_at(i + 1).map(|n| {
                let rest = &t[i + 2..];
                let is_fn = rest.windows(2).any(|w| w == ["=", ">"]) || rest.contains(&"function");
                (n, if is_fn { SymbolKind::Function } else { SymbolKind::Variable }, false)
            }),
            _ => None,
        };
        let Some((name, kind, needs_block)) = found else { continue };
        let (end, sig_end) = f.block_end(l, needs_block);
        // An arrow function's declaration ends where its body opens.
        out.push(f.symbol(name, kind, l, end, if kind == SymbolKind::Variable { l } else { sig_end }));
        if kind == SymbolKind::Class {
            out.extend(methods(f, &depths, l, end));
        }
    }
    out
}

/// The methods of the class from line `start` to `end`: members one level
/// inside its body that are followed by `(` (or `=` and an arrow).
fn methods(f: &File, depths: &[i32], start: usize, end: usize) -> Vec<Symbol> {
    let mut out = Vec::new();
    let inside = depths[start] + 1;
    let last = end.min(f.masked.len().saturating_sub(1));
    for (l, depth) in depths.iter().enumerate().take(last + 1).skip(start + 1) {
        if *depth != inside {
            continue;
        }
        let t = tokens(&f.masked[l]);
        let mut i = 0;
        while t.get(i).is_some_and(|w| JS_MEMBER_PREFIXES.contains(w)) && t.get(i + 1).is_some_and(|n| *n != "(") {
            i += 1;
        }
        if t.get(i) == Some(&"#") {
            i += 1;
        }
        let Some(name) = t.get(i).copied().filter(|n| is_name(n) && !JS_NOT_METHODS.contains(n)) else { continue };
        let next = t.get(i + 1).copied();
        let arrow = next == Some("=") && t[i + 1..].windows(2).any(|w| w == ["=", ">"]);
        if next == Some("(") || next == Some("<") || arrow {
            let (e, sig_end) = f.block_end(l, true);
            out.push(f.symbol(name, SymbolKind::Method, l, e.min(end), sig_end));
        }
    }
    out
}

/// The string literals on a line that name a module: the original text
/// between a pair of quotes the masked line kept, when the code just before
/// the opening quote is `from`, `import`, `require(` or `import(` (not
/// `Array.from("abc")` or `obj.from('x')`).
fn strings_on(masked: &str, original: &str) -> Vec<String> {
    let m: Vec<char> = masked.chars().collect();
    let o: Vec<char> = original.chars().collect();
    let mut out = Vec::new();
    let mut open: Option<(usize, char)> = None;
    for (i, c) in m.iter().enumerate() {
        if matches!(c, '"' | '\'' | '`') {
            match open {
                Some((s, q)) if q == *c => {
                    let before: String = m[..s].iter().collect();
                    let before = before.trim_end();
                    let word_before = |w: &str| before.strip_suffix(w).is_some_and(|r| !r.ends_with(|ch: char| ch.is_alphanumeric() || ch == '_' || ch == '$' || ch == '.'));
                    let names_module = word_before("from") || word_before("import") || ["require(", "import("].iter().any(|w| before.strip_suffix(w).is_some_and(|r| !r.trim_end().ends_with('.') && !r.ends_with(|ch: char| ch.is_alphanumeric() || ch == '_' || ch == '$')));
                    if names_module {
                        if let Some(text) = o.get(s + 1..i) {
                            out.push(text.iter().collect());
                        }
                    }
                    open = None;
                }
                None => open = Some((i, *c)),
                _ => {}
            }
        }
    }
    out
}

/// The package an import names: `@scope/name` or `name`, from
/// `@scope/name/sub` or `name/sub`; none for a relative or absolute path or
/// a URL.
fn package_of(module: &str) -> Option<String> {
    if module.is_empty() || module.starts_with('.') || module.starts_with('/') || module.contains(':') || module.contains(' ') {
        return None;
    }
    let mut parts = module.split('/');
    let first = parts.next()?;
    Some(if first.starts_with('@') { format!("{first}/{}", parts.next()?) } else { first.to_string() })
}

fn indent(line: &str) -> usize {
    line.chars().take_while(|c| c.is_whitespace()).map(|c| if c == '\t' { 4 } else { 1 }).sum()
}

fn python(f: &File) -> Vec<Symbol> {
    let mut out = Vec::new();
    let mut imported: Vec<String> = Vec::new();
    let mut decorator: Option<usize> = None;
    // The `def`s and `class`es open now: (indent, kind, last line).
    let mut open: Vec<(usize, SymbolKind, usize)> = Vec::new();
    for (l, line) in f.masked.iter().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let ind = indent(line);
        let t = tokens(line);
        match t.as_slice() {
            ["import", ..] => {
                for part in line.trim_start().trim_start_matches("import").split(',') {
                    if let Some(root) = part.split_whitespace().next().and_then(|m| m.split('.').next()).filter(|r| is_name(r)) {
                        if !imported.iter().any(|i| i == root) {
                            imported.push(root.to_string());
                            out.push(f.symbol(root, SymbolKind::Import, l, l, l));
                        }
                    }
                }
            }
            ["from", root, ..] if is_name(root) && !imported.iter().any(|i| i == root) => {
                imported.push(root.to_string());
                out.push(f.symbol(root, SymbolKind::Import, l, l, l));
            }
            _ => {}
        }
        if t.first() == Some(&"@") {
            decorator.get_or_insert(l);
            continue;
        }
        let first = decorator.take().unwrap_or(l);
        open.retain(|(i, _, end)| *end >= l && *i < ind);
        let in_class = open.last().is_some_and(|(_, k, _)| *k == SymbolKind::Class);
        let mut i = 0;
        if t.first() == Some(&"async") {
            i = 1;
        }
        let found = match t.get(i).copied() {
            Some("def") => t.get(i + 1).filter(|n| is_name(n)).map(|n| (*n, if in_class { SymbolKind::Method } else { SymbolKind::Function }, true)),
            Some("class") => t.get(i + 1).filter(|n| is_name(n)).map(|n| (*n, SymbolKind::Class, true)),
            Some(name) if ind == 0 && is_name(name) && !["if", "for", "while", "with", "try", "else", "elif", "return", "del", "assert", "print", "global", "raise", "import", "from"].contains(&name) => {
                let assigned = match t.get(1).copied() {
                    Some("=") => t.get(2) != Some(&"="),
                    Some(":") => t.iter().skip(2).any(|w| *w == "=") && !t.windows(2).any(|w| w == ["=", "="]),
                    _ => false,
                };
                assigned.then_some((name, SymbolKind::Variable, false))
            }
            _ => None,
        };
        let Some((name, kind, block)) = found else { continue };
        let (sig_end, end) = if block { python_block(f, l, ind) } else { python_statement(f, l) };
        if block {
            open.push((ind, kind, end));
        }
        let mut s = f.symbol(name, kind, first, end, sig_end);
        // The signature is the `def`/`class` line(s), its decorators before it.
        // Its header always, then as many of the decorators just above it as
        // still fit.
        if first < l {
            let header_end = sig_end.min(l + MAX_SIGNATURE_LINES - 1);
            let room = MAX_SIGNATURE_LINES.saturating_sub(header_end - l + 1);
            let from = l.saturating_sub(room).max(first);
            s.signature = f.original[from..=header_end].iter().map(|x| x.trim_end()).collect::<Vec<_>>().join("\n");
        }
        out.push(s);
    }
    out
}

/// A `def` or `class` from line `l` at indent `ind`: the line its header
/// ends on (the `:` with its brackets closed) and the last line of its body
/// (the last line indented more than it, before one that is not).
fn python_block(f: &File, l: usize, ind: usize) -> (usize, usize) {
    let sig_end = python_statement(f, l).1;
    let mut end = sig_end;
    let last = (l + MAX_SYMBOL_LINES - 1).min(f.masked.len() - 1);
    for k in sig_end + 1..=last.max(sig_end) {
        let line = &f.masked[k];
        if line.trim().is_empty() {
            continue;
        }
        if indent(line) <= ind {
            break;
        }
        end = k;
    }
    (sig_end, end.min(last.max(sig_end)))
}

/// A statement from line `l`: it ends on the line where its brackets close.
fn python_statement(f: &File, l: usize) -> (usize, usize) {
    let mut depth = 0i32;
    let last = (l + MAX_SYMBOL_LINES - 1).min(f.masked.len() - 1);
    for k in l..=last {
        for c in f.masked[k].chars() {
            match c {
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => depth = (depth - 1).max(0),
                _ => {}
            }
        }
        if depth == 0 {
            return (k, k);
        }
    }
    (last, last)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(path: &str, text: &str) -> Vec<(String, SymbolKind, u32, u32)> {
        parse(path, text).into_iter().filter(|s| s.kind != SymbolKind::Import).map(|s| (s.name, s.kind, s.start, s.end)).collect()
    }

    fn sig(path: &str, text: &str, name: &str) -> String {
        parse(path, text).into_iter().find(|s| s.name == name).unwrap().signature
    }

    #[test]
    fn rust_items_nested_functions_generics_and_a_brace_in_a_string() {
        let text = r#"use std::fmt;
use serde::Deserialize;

/// A shop.
#[derive(Debug)]
pub struct Shop<T: Clone> {
    pub name: String,
    items: Vec<T>,
}

pub(crate) const LIMIT: usize = 10;
static mut COUNT: u32 = 0;
pub type Id = u64;

impl<T: Clone> Shop<T> {
    pub fn open(&self, when: &str) -> Result<(), String> {
        let msg = "a { brace";
        fn helper(x: u32) -> u32 {
            x + 1
        }
        let c = '}';
        Ok(())
    }
}

impl<T: Clone> fmt::Display for Shop<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "}}")
    }
}

pub trait Store {
    fn get(&self, id: Id) -> Option<String>;
}

pub enum Kind { A, B }

mod tests;

macro_rules! twice {
    ($e:expr) => { $e; $e };
}

pub async unsafe fn run<'a, F>(f: F)
where
    F: Fn() + 'a,
{
    f()
}
"#;
        let got = found("src/shop.rs", text);
        let want: Vec<(String, SymbolKind, u32, u32)> = [
            ("Shop", SymbolKind::Struct, 6, 9),
            ("LIMIT", SymbolKind::Const, 11, 11),
            ("COUNT", SymbolKind::Static, 12, 12),
            ("Id", SymbolKind::Type, 13, 13),
            ("Shop", SymbolKind::Impl, 15, 24),
            ("open", SymbolKind::Method, 16, 23),
            ("helper", SymbolKind::Method, 18, 20),
            ("Shop", SymbolKind::Impl, 26, 30),
            ("fmt", SymbolKind::Method, 27, 29),
            ("Store", SymbolKind::Trait, 32, 34),
            ("get", SymbolKind::Method, 33, 33),
            ("Kind", SymbolKind::Enum, 36, 36),
            ("tests", SymbolKind::Module, 38, 38),
            ("twice", SymbolKind::Macro, 40, 42),
            ("run", SymbolKind::Function, 44, 49),
        ]
        .iter()
        .map(|(n, k, a, b)| (n.to_string(), *k, *a, *b))
        .collect();
        assert_eq!(got, want);
        assert_eq!(sig("src/shop.rs", text, "open"), "    pub fn open(&self, when: &str) -> Result<(), String>");
        assert_eq!(sig("src/shop.rs", text, "run"), "pub async unsafe fn run<'a, F>(f: F)\nwhere\n    F: Fn() + 'a,");
        assert_eq!(sig("src/shop.rs", text, "Shop"), "pub struct Shop<T: Clone> {");
        let imports: Vec<String> = parse("src/shop.rs", text).into_iter().filter(|s| s.kind == SymbolKind::Import).map(|s| s.name).collect();
        assert_eq!(imports, ["serde"], "std and the file's own paths are not packages");
    }

    #[test]
    fn typescript_functions_classes_methods_types_and_an_arrow_function_assigned_to_a_const() {
        let text = r#"import { z } from "zod";
import type { Order } from "../types/order";
const lib = require("@acme/lib/sub");

export interface Order {
  id: string;
  paidAt: Date;
}

export type Money = { amount: number; currency: string };
export type Id = string;

export const LIMIT = 10;
export const formatMoney = (m: Money): string => {
  const s = `${m.amount} {`;
  return s;
};

export default async function load(id: Id): Promise<Order> {
  function inner() {
    return "}";
  }
  return fetchOrder(id);
}

export class Cart<T> extends Base {
  private items: T[] = [];
  constructor(private readonly id: string) {
    super();
  }
  async add(item: T): Promise<void> {
    if (item) {
      this.items.push(item);
    }
  }
  static empty() { return new Cart("x"); }
  total = () => this.items.length;
}

enum Color { Red, Green }
"#;
        let got = found("src/cart.ts", text);
        let names: Vec<(&str, SymbolKind, u32, u32)> = got.iter().map(|(n, k, a, b)| (n.as_str(), *k, *a, *b)).collect();
        assert_eq!(
            names,
            [
                ("lib", SymbolKind::Variable, 3, 3),
                ("Order", SymbolKind::Interface, 5, 8),
                ("Money", SymbolKind::Type, 10, 10),
                ("Id", SymbolKind::Type, 11, 11),
                ("LIMIT", SymbolKind::Variable, 13, 13),
                ("formatMoney", SymbolKind::Function, 14, 17),
                ("load", SymbolKind::Function, 19, 24),
                ("inner", SymbolKind::Function, 20, 22),
                ("Cart", SymbolKind::Class, 26, 38),
                ("constructor", SymbolKind::Method, 28, 30),
                ("add", SymbolKind::Method, 31, 35),
                ("empty", SymbolKind::Method, 36, 36),
                ("total", SymbolKind::Method, 37, 37),
                ("Color", SymbolKind::Enum, 40, 40),
            ]
        );
        assert_eq!(sig("src/cart.ts", text, "formatMoney"), "export const formatMoney = (m: Money): string =>");
        assert_eq!(sig("src/cart.ts", text, "add"), "  async add(item: T): Promise<void>");
        let imports: Vec<String> = parse("src/cart.ts", text).into_iter().filter(|s| s.kind == SymbolKind::Import).map(|s| s.name).collect();
        assert_eq!(imports, ["zod", "@acme/lib"], "relative imports are not packages");
    }

    #[test]
    fn jsx_components_are_functions_and_markup_braces_balance() {
        let text = "import React from 'react';\n\nexport function List({ items }) {\n  return (\n    <ul>{items.map((i) => <li key={i.id}>{i.name}</li>)}</ul>\n  );\n}\n\nconst Row = ({ r }) => <tr>{r}</tr>;\n";
        let got = found("web/List.jsx", text);
        assert_eq!(got, [("List".to_string(), SymbolKind::Function, 3, 7), ("Row".to_string(), SymbolKind::Function, 9, 9)]);
    }

    #[test]
    fn python_functions_classes_methods_decorators_nested_and_assignments() {
        let text = r#"import os, json
from app.db import session

LIMIT = 10
NAMES: list[str] = [
    "a",
]

@app.route("/x")
@login_required
def handler(request,
            user=None):
    """Doc with { and def fake():"""
    def inner():
        return 1
    return inner()


class Store(Base):
    kind = "x"

    def __init__(self):
        self.items = {}

    async def get(self, key: str) -> str:
        return self.items[key]

def last(): pass
"#;
        let got = found("app/store.py", text);
        let names: Vec<(&str, SymbolKind, u32, u32)> = got.iter().map(|(n, k, a, b)| (n.as_str(), *k, *a, *b)).collect();
        assert_eq!(
            names,
            [
                ("LIMIT", SymbolKind::Variable, 4, 4),
                ("NAMES", SymbolKind::Variable, 5, 7),
                ("handler", SymbolKind::Function, 9, 16),
                ("inner", SymbolKind::Function, 14, 15),
                ("Store", SymbolKind::Class, 19, 26),
                ("__init__", SymbolKind::Method, 22, 23),
                ("get", SymbolKind::Method, 25, 26),
                ("last", SymbolKind::Function, 28, 28),
            ]
        );
        assert_eq!(sig("app/store.py", text, "handler"), "@app.route(\"/x\")\n@login_required\ndef handler(request,\n            user=None):");
        let imports: Vec<String> = parse("app/store.py", text).into_iter().filter(|s| s.kind == SymbolKind::Import).map(|s| s.name).collect();
        assert_eq!(imports, ["os", "json", "app"]);
    }

    fn imports(path: &str, text: &str) -> Vec<String> {
        parse(path, text).into_iter().filter(|s| s.kind == SymbolKind::Import).map(|s| s.name).collect()
    }

    #[test]
    fn only_real_imports_are_packages() {
        // Rust: primitive types' paths are not crates; a real crate path is.
        assert_eq!(imports("a.rs", "fn f() -> u32 { let x = u32::MAX; let s = str::from_utf8(b); char::from_u32(1); regex::Regex::new(x) }\n"), ["regex"]);
        // JavaScript: only the string after from, import, require( or import(.
        let js = "const a = Array.from(\"abc\");\nobj.from('x');\nimport x from \"left-pad\";\nconst y = require('lodash/fp');\nconst z = await import(\"@scope/pkg/sub\");\nimport \"./side.css\";\nconst m = obj.require(\"nope\");\n";
        assert_eq!(imports("a.js", js), ["left-pad", "lodash", "@scope/pkg"]);
    }

    #[test]
    fn a_python_definitions_signature_keeps_its_def_line_under_long_decorators() {
        let text = "@a\n@b\n@c\n@d\n@e\n@f\n@g\ndef handler(x, y):\n    return x\n";
        let s = parse("app.py", text).into_iter().find(|s| s.name == "handler").unwrap();
        assert_eq!(s.start, 1);
        assert_eq!(s.signature, "@c\n@d\n@e\n@f\n@g\ndef handler(x, y):");
    }

    #[test]
    fn a_long_block_is_cut_at_the_limit_and_other_files_are_not_indexed() {
        let mut text = String::from("fn long() {\n");
        for _ in 0..300 {
            text.push_str("    x();\n");
        }
        text.push_str("}\n");
        let got = found("a.rs", &text);
        assert_eq!(got[0].3 - got[0].2 + 1, MAX_SYMBOL_LINES as u32);
        assert!(parse("README.md", "fn x() {}").is_empty());
    }
}
