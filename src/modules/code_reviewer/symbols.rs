//! The code reviewer's cache of each source file's names and definitions
//! (the `symbols` table, migration 1005), keyed by the file's content id,
//! so a file is parsed once however many reviews see it. The pipeline runs
//! off the async runtime (`spawn_blocking`), so the cache reaches the pool
//! through the runtime's handle, blocking that thread only; reads and
//! writes go in batches. A failure is never a review's failure: a read
//! that fails is a miss, a write that fails is said in the log.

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
                        if let Ok(s) = serde_json::from_value::<Vec<Symbol>>(symbols) {
                            out.insert(blob, s);
                        }
                    }
                }
                Err(e) => eprintln!("reading cached symbols failed, so those files are parsed again: {e}"),
            }
        }
        out
    }

    fn put_many(&self, entries: &[(&str, &str, &[Symbol])]) {
        for chunk in entries.chunks(CHUNK) {
            let blobs: Vec<String> = chunk.iter().map(|(b, _, _)| b.to_string()).collect();
            let paths: Vec<String> = chunk.iter().map(|(_, p, _)| p.to_string()).collect();
            let symbols: Vec<serde_json::Value> = chunk.iter().map(|(_, _, s)| serde_json::to_value(s).unwrap_or(serde_json::Value::Array(vec![]))).collect();
            let written = self.handle.block_on(
                sqlx::query("INSERT INTO symbols (blob, path, symbols) SELECT * FROM UNNEST($1::text[], $2::text[], $3::jsonb[]) ON CONFLICT (blob) DO NOTHING")
                    .bind(blobs)
                    .bind(paths)
                    .bind(symbols)
                    .execute(&self.pool),
            );
            if let Err(e) = written {
                eprintln!("keeping the symbols of {} file(s) failed (they will be parsed again next time): {e}", chunk.len());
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
            super::super::MIGRATIONS.run(&pool).await.unwrap();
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
            assert_eq!(cache.get("test-1199").unwrap()[0].signature, "fn f1199()");
            assert!(cache.get("test-1250").is_none());
        })
        .join()
        .unwrap();
    }
}
