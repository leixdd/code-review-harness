-- The names and definitions found in each source file, for the context
-- beyond the diff (tools/index_repository, decision 0027), keyed by the
-- file's content id (its git blob id) alone: the same content has the same
-- symbols in any repository, at any revision and under any path, so a row
-- is never stale and is shared by every review that sees the file. `path`
-- is where it was first seen, for reading the table by hand; `symbols` is
-- a list of shared::symbols::Symbol.
CREATE TABLE symbols (
    blob        text PRIMARY KEY,
    path        text NOT NULL,
    symbols     jsonb NOT NULL,
    indexed_at  timestamptz NOT NULL DEFAULT now()
);
