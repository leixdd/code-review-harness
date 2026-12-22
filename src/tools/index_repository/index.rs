use super::mask::lang_of;
use super::parse::parse;
use crate::platform::log;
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

/// The version of the rules that find symbols: part of every cache key, so
/// a change to the rules (or to `Symbol`) is never answered with symbols
/// found by older ones. Raise it with any change to `parse.rs` or `mask.rs`
/// that changes what is found.
pub const RULES_VERSION: u32 = 1;

/// The cache key of a file's symbols: its content id and the rules' version.
pub fn cache_key(blob: &str) -> String {
    format!("{blob}:rules-{RULES_VERSION}")
}

/// A size in words: MB with one decimal from 1 MB up, else KB.
fn size_in_words(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    }
}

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
    let keys: Vec<String> = sources.iter().filter_map(|e| e.blob.as_deref().map(cache_key)).collect();
    let asked: Vec<&str> = keys.iter().map(String::as_str).collect();
    let cached = if asked.is_empty() { Default::default() } else { cache.get_many(&asked) };
    let mut to_read = Vec::new();
    let mut bytes = 0u64;
    let mut over_bytes = 0u32;
    for e in &sources {
        // A cached symbol takes this file's path: the cache holds none.
        match e.blob.as_deref().and_then(|b| cached.get(&cache_key(b)).cloned()) {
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
        idx.notes.push(format!("{over_bytes} source files over the limit of {} read were not indexed", size_in_words(budget.max_bytes)));
    }
    // Not text (a binary, or gone), and could not be read at all: said apart,
    // the first failure in words.
    let mut not_text = 0u32;
    let mut failed = 0u32;
    let mut first_failure: Option<String> = None;
    let mut to_put: Vec<(String, String, Vec<Symbol>)> = Vec::new();
    for chunk in to_read.chunks(READ_CHUNK) {
        let paths: Vec<&str> = chunk.iter().map(|e| e.path.as_str()).collect();
        let mut answers = files.read_many(&paths);
        // One answer per path: a source that gave fewer has failed on the rest.
        answers.resize_with(paths.len(), || Err(anyhow::anyhow!("the source gave no answer")));
        for (e, read) in chunk.iter().zip(answers) {
            match read {
                Ok(Some(text)) => {
                    let symbols = parse(&e.path, &text);
                    if let Some(blob) = &e.blob {
                        // Kept without a path: the same content may be at another path,
                        // or in another repository, and must not show this one.
                        let pathless = symbols.iter().map(|s| Symbol { path: String::new(), ..s.clone() }).collect();
                        to_put.push((cache_key(blob), e.path.clone(), pathless));
                    }
                    idx.add_file(&e.path, symbols);
                }
                Ok(None) => not_text += 1,
                Err(err) => {
                    failed += 1;
                    first_failure.get_or_insert_with(|| format!("{err:#}").lines().next().unwrap_or("").chars().take(200).collect());
                }
            }
        }
    }
    if not_text > 0 {
        idx.left_out += not_text;
        idx.notes.push(format!("{not_text} source files were not text, or no longer there"));
    }
    if failed > 0 {
        idx.left_out += failed;
        let why = first_failure.unwrap_or_default();
        log::warn("context.files_unread", "source files could not be read for the index").count("files", failed as u64).say(|| format!("  {failed} source files could not be read for the index: {why}"));
        idx.notes.push(format!("{failed} source files could not be read ({why})"));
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
                ("lib/copy_of_a.rs", Some("b1"), "pub fn a() {}\n"),
            ],
            reads: Mutex::new(Vec::new()),
        }
    }

    #[test]
    fn source_files_are_indexed_once_and_cached_by_content_id() {
        let files = mem();
        let cache = MemoryCache::default();
        let i = index(&files, &cache, Budget::default()).unwrap();
        assert_eq!((i.files_indexed, i.symbols, i.left_out), (4, 4, 1));
        // The same content at two paths: each definition at its own path, the cache none.
        let mut paths: Vec<&str> = i.definitions("a").iter().map(|s| s.path.as_str()).collect();
        paths.sort();
        assert_eq!(paths, ["lib/copy_of_a.rs", "src/a.rs"]);
        assert!(cache.get(&cache_key("b1")).unwrap().iter().all(|s| s.path.is_empty()));
        assert!(cache.get("b1").is_none(), "the key holds the rules' version");
        assert_eq!(i.definitions("b")[0].path, "web/b.ts");
        assert!(i.definitions("vendored").is_empty() && i.definitions("not_code").is_empty());
        assert_eq!(i.notes, ["1 source files were not text, or no longer there"]);
        // Again: the files with a content id come from the cache, unread.
        files.reads.lock().unwrap().clear();
        let again = index(&files, &cache, Budget::default()).unwrap();
        assert_eq!(again.definitions("a")[0].kind, SymbolKind::Function);
        assert_eq!(again.definitions("a").iter().filter(|s| s.path == "lib/copy_of_a.rs").count(), 1);
        let mut reads = files.reads.lock().unwrap().clone();
        reads.sort();
        assert_eq!(reads, ["app/c.py", "src/bin.rs"], "only the file with no id and the unreadable one are read again");
    }

    #[test]
    fn the_limits_leave_files_out_and_say_so() {
        let files = mem();
        let i = index(&files, &MemoryCache::default(), Budget { max_files: 2, max_bytes: 1_000 }).unwrap();
        assert_eq!((i.files_indexed, i.left_out), (2, 3));
        assert!(i.notes[0].starts_with("3 source files over the limit of 2"), "{:?}", i.notes);
        let i = index(&files, &MemoryCache::default(), Budget { max_files: 100, max_bytes: 20 }).unwrap();
        assert_eq!(i.files_indexed, 1);
        assert!(i.notes.iter().any(|n| n.contains("over the limit of 0.0 KB")), "{:?}", i.notes);
        assert_eq!((size_in_words(40 * 1024 * 1024), size_in_words(1_536)), ("40.0 MB".to_string(), "1.5 KB".to_string()));
    }

    /// Reads fail, or answer for fewer paths than asked.
    struct Failing(bool);
    impl SourceFiles for Failing {
        fn list(&self) -> Result<Vec<FileEntry>> {
            Ok(["a.rs", "b.rs"].iter().map(|p| FileEntry { path: p.to_string(), blob: None, size: 10 }).collect())
        }
        fn read(&self, _: &str) -> Result<Option<String>> {
            anyhow::bail!("GitHub answered 502")
        }
        fn read_many(&self, paths: &[&str]) -> Vec<Result<Option<String>>> {
            if self.0 {
                vec![Ok(Some("fn a() {}".into()))]
            } else {
                paths.iter().map(|p| self.read(p)).collect()
            }
        }
    }

    #[test]
    fn failed_reads_and_missing_answers_are_counted_and_said_apart_from_binaries() {
        let i = index(&Failing(false), &MemoryCache::default(), Budget::default()).unwrap();
        assert_eq!((i.files_indexed, i.left_out), (0, 2));
        assert_eq!(i.notes, ["2 source files could not be read (GitHub answered 502)"]);
        let i = index(&Failing(true), &MemoryCache::default(), Budget::default()).unwrap();
        assert_eq!((i.files_indexed, i.left_out), (1, 1));
        assert_eq!(i.notes, ["1 source files could not be read (the source gave no answer)"]);
    }
}
