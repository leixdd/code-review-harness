//! The code reviewer's cache of each source file's names and definitions
//! (the `symbols` table, migration 1005), keyed by the file's content id
//! and the version of the indexing rules (`index_repository::cache_key`:
//! a change to the rules reads as a miss, never as stale symbols; the rows
//! of older versions stay until removed by hand). The symbols are stored
//! without a path and returned without one; `path` is only where the
//! content was first seen, for reading the table by hand,
//! so a file is parsed once however many reviews see it. The pipeline runs
//! off the async runtime (`spawn_blocking`), so the cache reaches the pool
//! through the runtime's handle, blocking that thread only; reads and
//! writes go in batches. A failure is never a review's failure: a read
//! that fails is a miss, a write that fails is said in the log.

use crate::platform::log;
use crate::shared::symbols::{Symbol, SymbolCache};
use sqlx::PgPool;
use std::collections::HashMap;
use tokio::runtime::Handle;

/// Rows read or written in one statement.
const CHUNK: usize = 500;

pub struct PgSymbols {
    pool: PgPool,
    handle: Handle,
}

impl PgSymbols {
    /// `handle` is the runtime the pool runs on; the cache must only be
    /// used from a blocking thread (the pipeline's), never from a task.
    pub fn new(pool: PgPool, handle: Handle) -> PgSymbols {
        PgSymbols { pool, handle }
    }
}

impl SymbolCache for PgSymbols {
    fn get(&self, blob: &str) -> Option<Vec<Symbol>> {
        self.get_many(&[blob]).remove(blob)
    }

    fn put(&self, blob: &str, path: &str, symbols: &[Symbol]) {
        self.put_many(&[(blob, path, symbols)]);
    }

    fn get_many(&self, blobs: &[&str]) -> HashMap<String, Vec<Symbol>> {
        let mut out = HashMap::new();
        for chunk in blobs.chunks(CHUNK) {
            let ids: Vec<String> = chunk.iter().map(|b| b.to_string()).collect();
            let rows = self.handle.block_on(sqlx::query_as::<_, (String, serde_json::Value)>("SELECT blob, symbols FROM symbols WHERE blob = ANY($1)").bind(ids).fetch_all(&self.pool));
            match rows {
                Ok(rows) => {
                    for (blob, symbols) in rows {
                        // A row this build cannot read is a miss: parsed again, and kept as it is.
                        if let Ok(mut s) = serde_json::from_value::<Vec<Symbol>>(symbols) {
                            // Never another file's path, whatever a row holds.
                            s.iter_mut().for_each(|x| x.path.clear());
                            out.insert(blob, s);
                        }
                    }
                }
                Err(e) => log::warn("symbols.read_failed", "reading cached symbols failed, so those files are parsed again").reason(e).write(),
            }
        }
        out
    }

    fn put_many(&self, entries: &[(&str, &str, &[Symbol])]) {
        for chunk in entries.chunks(CHUNK) {
            // A list that cannot be written as JSON is left out (logged), never
            // stored as an empty list: it is parsed again next time.
            let mut blobs: Vec<String> = Vec::new();
            let mut paths: Vec<String> = Vec::new();
            let mut symbols: Vec<serde_json::Value> = Vec::new();
            for (b, p, s) in chunk {
                match serde_json::to_value(s) {
                    Ok(v) => {
                        blobs.push(b.to_string());
                        paths.push(p.to_string());
                        symbols.push(v);
                    }
                    Err(e) => log::warn("symbols.write_failed", "the symbols of a file could not be kept").reason(e).write(),
                }
            }
            if blobs.is_empty() {
                continue;
            }
            let n = blobs.len();
            let written = self.handle.block_on(
                sqlx::query("INSERT INTO symbols (blob, path, symbols) SELECT * FROM UNNEST($1::text[], $2::text[], $3::jsonb[]) ON CONFLICT (blob) DO NOTHING")
                    .bind(blobs)
                    .bind(paths)
                    .bind(symbols)
                    .execute(&self.pool),
            );
            if let Err(e) = written {
                log::warn("symbols.write_failed", "keeping symbols failed: those files are parsed again next time").count("files", n as u64).reason(e).write();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::symbols::SymbolKind;

    /// Against a real database only when `REVIEWER_TEST_DATABASE_URL` names
    /// one (a scratch database: the module's migrations are run on it).
    #[test]
    fn symbols_are_kept_by_content_id_and_read_back_in_batches() {
        let Ok(url) = std::env::var("REVIEWER_TEST_DATABASE_URL") else { return };
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        let pool = rt.block_on(async {
            let pool = PgPool::connect(&url).await.unwrap();
            // Other modules' versions may be applied there too (the shell's rule).
            let mut migrator = sqlx::migrate::Migrator::with_migrations(super::super::MIGRATIONS.iter().cloned().collect());
            migrator.set_ignore_missing(true);
            migrator.run(&pool).await.unwrap();
            sqlx::query("DELETE FROM symbols WHERE blob LIKE 'test-%'").execute(&pool).await.unwrap();
            pool
        });
        let cache = PgSymbols::new(pool, rt.handle().clone());
        let sym = |name: &str| Symbol { name: name.into(), kind: SymbolKind::Function, path: "src/a.rs".into(), start: 1, end: 3, signature: format!("fn {name}()") };
        // From a blocking thread, as the pipeline uses it.
        std::thread::spawn(move || {
            let many: Vec<(String, Vec<Symbol>)> = (0..1_200).map(|i| (format!("test-{i}"), vec![sym(&format!("f{i}"))])).collect();
            let entries: Vec<(&str, &str, &[Symbol])> = many.iter().map(|(b, s)| (b.as_str(), "src/a.rs", s.as_slice())).collect();
            cache.put_many(&entries);
            // Written again: kept as first written, no error.
            cache.put("test-0", "other/path.rs", &[sym("changed")]);
            let ids: Vec<String> = (0..1_300).map(|i| format!("test-{i}")).collect();
            let asked: Vec<&str> = ids.iter().map(String::as_str).collect();
            let got = cache.get_many(&asked);
            assert_eq!(got.len(), 1_200);
            assert_eq!(got["test-0"][0].name, "f0");
            assert!(got.values().flatten().all(|s| s.path.is_empty()), "never another file's path");
            assert_eq!(cache.get("test-1199").unwrap()[0].signature, "fn f1199()");
            assert!(cache.get("test-1250").is_none());
        })
        .join()
        .unwrap();
    }
}
