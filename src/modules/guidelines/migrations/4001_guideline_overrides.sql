-- The owner's guidelines kept on the server (decision 0031). An override of
-- a default file replaces that file's text for reviews started afterwards;
-- removing the row goes back to the file. A repository's stored guidelines
-- are used only when it has no .reviewer/guidelines.md of its own. Texts
-- are stored as typed and checked by the module before they are written
-- (at most 20,000 characters, not empty); never executed or interpreted,
-- only sent to the model where the guidelines go.
CREATE TABLE guideline_defaults (
    name       text PRIMARY KEY CHECK (name ~ '^[a-z]{1,32}$'),
    text       text NOT NULL CHECK (char_length(text) BETWEEN 1 AND 20000),
    updated_at timestamptz NOT NULL DEFAULT now()
);

-- Keyed by the repository's full name as the code reviewer connects it
-- (owner/name), one row per name whatever its case. No foreign key to the
-- code reviewer's repositories (another module's table): a row whose
-- repository was disconnected is kept, listed and can be removed.
CREATE TABLE guideline_repositories (
    repository text NOT NULL CHECK (repository ~ '^[A-Za-z0-9_.-]{1,100}/[A-Za-z0-9_.-]{1,100}$'),
    text       text NOT NULL CHECK (char_length(text) BETWEEN 1 AND 20000),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX guideline_repositories_name ON guideline_repositories (lower(repository));
