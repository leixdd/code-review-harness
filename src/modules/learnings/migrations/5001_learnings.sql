-- What each repository's team turned down (decision 0035): one row per
-- learning, made only by a person's explicit act over the API or the page.
-- The texts are copied from the finding (a model's words) or typed by a
-- person: stored as data, never executed or interpreted, shown as text, and
-- sent to the decision model only inside marked blocks.
CREATE TABLE learnings (
    id         uuid PRIMARY KEY,
    -- The repository's full name (owner/name), compared whatever its case.
    -- No foreign key to the code reviewer's tables: a learning outlives the
    -- review it came from and the repository's connection.
    repository text NOT NULL CHECK (repository ~ '^[A-Za-z0-9_.-]{1,100}/[A-Za-z0-9_.-]{1,100}$'),
    title      text NOT NULL CHECK (char_length(title) BETWEEN 1 AND 300),
    comment    text NOT NULL DEFAULT '' CHECK (char_length(comment) <= 4000),
    file       text NOT NULL DEFAULT '' CHECK (char_length(file) <= 1000),
    severity   text CHECK (severity IN ('critical', 'major', 'minor', 'trivial', 'info')),
    -- The tool that made the finding; NULL for one typed by hand.
    tool       text CHECK (char_length(tool) <= 60),
    -- With its edition, as every tag is stored (types::owasp_id adds it).
    owasp      text CHECK (owasp ~ '^A[0-9]{2}:[0-9]{4}$'),
    cwe        text CHECK (cwe ~ '^CWE-[0-9]{1,5}$'),
    reason     text NOT NULL DEFAULT '' CHECK (char_length(reason) <= 500),
    -- A path prefix or glob; '' is the whole repository.
    scope      text NOT NULL DEFAULT '' CHECK (char_length(scope) <= 200),
    enabled    boolean NOT NULL DEFAULT true,
    -- The finding it was made from; NULL for one typed by hand.
    review_id  uuid,
    finding_id text CHECK (finding_id ~ '^f-[0-9]{1,6}$'),
    -- Who made it. Nothing fills it yet: there is no sign-in (B-11).
    made_by    text CHECK (char_length(made_by) <= 200),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    CHECK ((review_id IS NULL) = (finding_id IS NULL))
);
CREATE INDEX learnings_repository ON learnings (lower(repository), created_at DESC);
-- A finding is turned down once.
CREATE UNIQUE INDEX learnings_finding ON learnings (review_id, finding_id);
