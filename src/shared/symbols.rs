//! The names and definitions of a repository, as plain data (backlog B-02,
//! decision 0027): `Symbol`, the `Index` that answers "where is this name
//! defined" and "which definition is this line in", and the `SymbolCache`
//! a file's symbols are kept in, keyed by its content id (a git blob id),
//! so a file is read and parsed once however many reviews see it. The
//! `index_repository` tool builds an `Index`; `read_context` reads it.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Mutex;

/// What a symbol is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SymbolKind {
    Function,
    /// A function inside a class, an `impl` or a trait.
    Method,
    Struct,
    Enum,
    Trait,
    /// An `impl` block: a place code can be in, not a name's definition.
    Impl,
    Type,
    Const,
    Static,
    Module,
    Macro,
    Class,
    Interface,
    /// A top-level `const`/`let`/`var` (JavaScript) or assignment (Python).
    Variable,
    /// Not a definition: a line that imports `name` (a package or crate,
    /// by its first part).
    Import,
}

impl SymbolKind {
    /// Whether the name is defined here (not an `impl` block or an import).
    pub fn defines(self) -> bool {
        !matches!(self, SymbolKind::Impl | SymbolKind::Import)
    }

    /// Whether its body says what it is (a type, a constant), so the body
    /// is worth showing; for a function its signature is.
    pub fn body_is_the_definition(self) -> bool {
        matches!(self, SymbolKind::Struct | SymbolKind::Enum | SymbolKind::Trait | SymbolKind::Type | SymbolKind::Const | SymbolKind::Static | SymbolKind::Interface | SymbolKind::Variable)
    }

    pub fn name(self) -> &'static str {
        match self {
            SymbolKind::Function => "function",
            SymbolKind::Method => "method",
            SymbolKind::Struct => "struct",
            SymbolKind::Enum => "enum",
            SymbolKind::Trait => "trait",
            SymbolKind::Impl => "impl",
            SymbolKind::Type => "type",
            SymbolKind::Const => "const",
            SymbolKind::Static => "static",
            SymbolKind::Module => "module",
            SymbolKind::Macro => "macro",
            SymbolKind::Class => "class",
            SymbolKind::Interface => "interface",
            SymbolKind::Variable => "variable",
            SymbolKind::Import => "import",
        }
    }
}

/// A name defined in a file (or a line importing one).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Symbol {
    pub name: String,
    pub kind: SymbolKind,
    /// The file, relative to the repository's root. A cached symbol takes
    /// the path of the file it is found in again.
    pub path: String,
    /// First and last line, from 1.
    pub start: u32,
    pub end: u32,
    /// The line or lines that declare it (a function's up to its body).
    pub signature: String,
}

/// A repository's names and definitions, with what was left out.
#[derive(Debug, Clone, Default)]
pub struct Index {
    by_name: HashMap<String, Vec<Symbol>>,
    by_path: HashMap<String, Vec<Symbol>>,
    imports: HashMap<String, Vec<(String, u32)>>,
    /// Source files indexed.
    pub files_indexed: u32,
    /// Definitions found (imports and `impl` blocks not counted).
    pub symbols: u32,
    /// Files left out: over the limits, or unreadable.
    pub left_out: u32,
    /// The source listed only part of the repository.
    pub truncated: bool,
    /// What was left out, in words.
    pub notes: Vec<String>,
}

impl Index {
    /// Adds one file's symbols, each given the file's path.
    pub fn add_file(&mut self, path: &str, symbols: Vec<Symbol>) {
        self.files_indexed += 1;
        for mut s in symbols {
            s.path = path.to_string();
            match s.kind {
                SymbolKind::Import => {
                    let found = self.imports.entry(s.name.clone()).or_default();
                    if !found.iter().any(|(p, _)| p == path) {
                        found.push((path.to_string(), s.start));
                    }
                }
                kind => {
                    if kind.defines() {
                        self.symbols += 1;
                        self.by_name.entry(s.name.clone()).or_default().push(s.clone());
                    }
                    self.by_path.entry(path.to_string()).or_default().push(s);
                }
            }
        }
    }

    /// Every definition of `name` (no `impl` blocks, no imports).
    pub fn definitions(&self, name: &str) -> &[Symbol] {
        self.by_name.get(name).map(Vec::as_slice).unwrap_or(&[])
    }

    /// The innermost definition (or `impl` block) that holds `line` of `path`.
    pub fn enclosing(&self, path: &str, line: u32) -> Option<&Symbol> {
        self.by_path.get(path)?.iter().filter(|s| s.start <= line && line <= s.end).min_by_key(|s| (s.end - s.start, u32::MAX - s.start))
    }

    /// Every symbol of a file (no imports), in the order found.
    pub fn in_file(&self, path: &str) -> &[Symbol] {
        self.by_path.get(path).map(Vec::as_slice).unwrap_or(&[])
    }

    /// The files that import `module` (a package or crate by its first
    /// part), with the line, ordered by path.
    pub fn importers(&self, module: &str) -> Vec<(String, u32)> {
        let mut found = self.imports.get(module).cloned().unwrap_or_default();
        found.sort();
        found
    }
}

/// Where a file's symbols are kept, by a key made of its content id and the
/// version of the rules that found them (`index_repository::cache_key`), so
/// it is parsed once. The symbols are kept without a path (the same content
/// can be at many paths, in many repositories): whoever reads them gives
/// them the path of the file asked about (`Index::add_file`). A failure to
/// read or write is not an error: the file is parsed again.
pub trait SymbolCache: Send + Sync {
    fn get(&self, blob: &str) -> Option<Vec<Symbol>>;
    fn put(&self, blob: &str, path: &str, symbols: &[Symbol]);
    /// Several at once (a cache may read them in one request).
    fn get_many(&self, blobs: &[&str]) -> HashMap<String, Vec<Symbol>> {
        blobs.iter().filter_map(|b| self.get(b).map(|s| (b.to_string(), s))).collect()
    }
    /// Several at once: `(blob, path, symbols)`.
    fn put_many(&self, entries: &[(&str, &str, &[Symbol])]) {
        for (blob, path, symbols) in entries {
            self.put(blob, path, symbols);
        }
    }
}

/// A cache in memory, for one process (the CLI, a local checkout).
#[derive(Debug, Default)]
pub struct MemoryCache(Mutex<HashMap<String, Vec<Symbol>>>);

impl SymbolCache for MemoryCache {
    fn get(&self, blob: &str) -> Option<Vec<Symbol>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).get(blob).cloned()
    }
    fn put(&self, blob: &str, _: &str, symbols: &[Symbol]) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).insert(blob.to_string(), symbols.to_vec());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sym(name: &str, kind: SymbolKind, start: u32, end: u32) -> Symbol {
        Symbol { name: name.into(), kind, path: String::new(), start, end, signature: format!("{} {name}", kind.name()) }
    }

    #[test]
    fn the_index_answers_definitions_the_innermost_enclosing_and_importers() {
        let mut i = Index::default();
        i.add_file("src/a.rs", vec![sym("Shop", SymbolKind::Impl, 1, 30), sym("open", SymbolKind::Method, 5, 12), sym("Shop", SymbolKind::Struct, 40, 44), sym("serde", SymbolKind::Import, 1, 1)]);
        i.add_file("src/b.rs", vec![sym("open", SymbolKind::Function, 1, 3), sym("serde", SymbolKind::Import, 2, 2)]);
        assert_eq!((i.files_indexed, i.symbols), (2, 3));
        assert_eq!(i.definitions("Shop").len(), 1, "an impl block is not a definition");
        assert_eq!(i.definitions("open").len(), 2);
        assert_eq!(i.definitions("open")[1].path, "src/b.rs");
        assert_eq!(i.enclosing("src/a.rs", 7).unwrap().name, "open");
        assert_eq!(i.enclosing("src/a.rs", 20).unwrap().kind, SymbolKind::Impl);
        assert!(i.enclosing("src/a.rs", 35).is_none() && i.enclosing("nope", 1).is_none());
        assert_eq!(i.importers("serde"), [("src/a.rs".to_string(), 1), ("src/b.rs".to_string(), 2)]);
        let c = MemoryCache::default();
        c.put("b1", "x", &[sym("a", SymbolKind::Const, 1, 1)]);
        assert_eq!(c.get_many(&["b1", "b2"]).len(), 1);
    }
}
