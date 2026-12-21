use super::mask::lang_of;
use super::parse::parse;
use crate::shared::sources::{wanted, SourceFiles};
use crate::shared::symbols::{Index, Symbol, SymbolCache};
use anyhow::{Context, Result};

/// How much one index may take.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Budget {
    /// Source files indexed at most; the rest are left out.
    pub max_files: usize,
    /// Bytes read at most (files whose symbols are cached cost nothing).
    pub max_bytes: u64,
}

impl Default for Budget {
    fn default() -> Budget {
        Budget { max_files: 5_000, max_bytes: 40 * 1024 * 1024 }
    }
}

/// Files read from the source at once.
const READ_CHUNK: usize = 200;

/// The names and definitions of the source files `files` lists (Rust,
/// TypeScript and JavaScript, Python; nothing else), each file's symbols
/// taken from `cache` by its content id when it is there, else read,
/// parsed and put there. What the limits or a failed read left out is
/// counted and said in `notes`. An error only when the files cannot be
/// listed at all.
pub fn index(files: &dyn SourceFiles, cache: &dyn SymbolCache, budget: Budget) -> Result<Index> {
    let listed = files.list().context("listing the repository's files")?;
    let mut idx = Index::default();
    // Known once the files are listed.
    idx.truncated = files.truncated();
    let mut sources: Vec<_> = listed.into_iter().filter(|e| wanted(e) && lang_of(&e.path).is_some()).collect();
    sources.sort_by(|a, b| a.path.cmp(&b.path));
    if sources.len() > budget.max_files {
        let over = sources.len() - budget.max_files;
        idx.left_out += over as u32;
        idx.notes.push(format!("{over} source files over the limit of {} were not indexed", budget.max_files));
        sources.truncate(budget.max_files);
    }
    let blobs: Vec<&str> = sources.iter().filter_map(|e| e.blob.as_deref()).collect();
    let mut cached = if blobs.is_empty() { Default::default() } else { cache.get_many(&blobs) };
    let mut to_read = Vec::new();
    let mut bytes = 0u64;
    let mut over_bytes = 0u32;
    for e in &sources {
        match e.blob.as_deref().and_then(|b| cached.remove(b)) {
            Some(symbols) => idx.add_file(&e.path, symbols),
            None if bytes + e.size > budget.max_bytes => over_bytes += 1,
            None => {
                bytes += e.size;
                to_read.push(e);
            }
        }
    }
    if over_bytes > 0 {
        idx.left_out += over_bytes;
        idx.notes.push(format!("{over_bytes} source files over the limit of {} MB read were not indexed", budget.max_bytes / (1024 * 1024)));
    }
    let mut unreadable = 0u32;
    let mut to_put: Vec<(String, String, Vec<Symbol>)> = Vec::new();
    for chunk in to_read.chunks(READ_CHUNK) {
        let paths: Vec<&str> = chunk.iter().map(|e| e.path.as_str()).collect();
        for (e, read) in chunk.iter().zip(files.read_many(&paths)) {
            match read {
                Ok(Some(text)) => {
                    let symbols = parse(&e.path, &text);
                    if let Some(blob) = &e.blob {
                        to_put.push((blob.clone(), e.path.clone(), symbols.clone()));
                    }
                    idx.add_file(&e.path, symbols);
                }
                _ => unreadable += 1,
            }
        }
    }
    if unreadable > 0 {
        idx.left_out += unreadable;
        idx.notes.push(format!("{unreadable} source files could not be read as text"));
    }
    if !to_put.is_empty() {
        let entries: Vec<(&str, &str, &[Symbol])> = to_put.iter().map(|(b, p, s)| (b.as_str(), p.as_str(), s.as_slice())).collect();
        cache.put_many(&entries);
    }
    if idx.truncated {
        idx.notes.push("the git host listed only part of the repository's files".into());
    }
    Ok(idx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::symbols::{MemoryCache, SymbolKind};
    use crate::shared::types::FileEntry;
    use std::sync::Mutex;

    /// Files in memory; counts what was read.
    struct Mem {
        files: Vec<(&'static str, Option<&'static str>, &'static str)>,
        reads: Mutex<Vec<String>>,
    }
    impl SourceFiles for Mem {
        fn list(&self) -> Result<Vec<FileEntry>> {
            Ok(self.files.iter().map(|(p, b, t)| FileEntry { path: p.to_string(), blob: b.map(str::to_owned), size: t.len() as u64 }).collect())
        }
        fn read(&self, path: &str) -> Result<Option<String>> {
            self.reads.lock().unwrap().push(path.to_string());
            Ok(self.files.iter().find(|(p, _, _)| *p == path).map(|(_, _, t)| t.to_string()).filter(|t| !t.contains('\0')))
        }
    }

    fn mem() -> Mem {
        Mem {
            files: vec![
                ("src/a.rs", Some("b1"), "pub fn a() {}\n"),
                ("web/b.ts", Some("b2"), "export function b() {}\n"),
                ("app/c.py", None, "def c():\n    pass\n"),
                ("README.md", Some("b3"), "# fn not_code() {}\n"),
                ("node_modules/x/index.js", Some("b4"), "function vendored() {}\n"),
                ("src/bin.rs", Some("b5"), "\0"),
            ],
            reads: Mutex::new(Vec::new()),
        }
    }

    #[test]
    fn source_files_are_indexed_once_and_cached_by_content_id() {
        let files = mem();
        let cache = MemoryCache::default();
        let i = index(&files, &cache, Budget::default()).unwrap();
        assert_eq!((i.files_indexed, i.symbols, i.left_out), (3, 3, 1));
        assert_eq!(i.definitions("b")[0].path, "web/b.ts");
        assert!(i.definitions("vendored").is_empty() && i.definitions("not_code").is_empty());
        assert_eq!(i.notes, ["1 source files could not be read as text"]);
        // Again: the files with a content id come from the cache, unread.
        files.reads.lock().unwrap().clear();
        let again = index(&files, &cache, Budget::default()).unwrap();
        assert_eq!(again.definitions("a")[0].kind, SymbolKind::Function);
        let mut reads = files.reads.lock().unwrap().clone();
        reads.sort();
        assert_eq!(reads, ["app/c.py", "src/bin.rs"], "only the file with no id and the unreadable one are read again");
    }

    #[test]
    fn the_limits_leave_files_out_and_say_so() {
        let files = mem();
        let i = index(&files, &MemoryCache::default(), Budget { max_files: 2, max_bytes: 1_000 }).unwrap();
        assert_eq!((i.files_indexed, i.left_out), (2, 2));
        assert!(i.notes[0].starts_with("2 source files over the limit of 2"), "{:?}", i.notes);
        let i = index(&files, &MemoryCache::default(), Budget { max_files: 100, max_bytes: 20 }).unwrap();
        assert_eq!(i.files_indexed, 1);
        assert!(i.notes.iter().any(|n| n.contains("over the limit of 0 MB")), "{:?}", i.notes);
    }
}
