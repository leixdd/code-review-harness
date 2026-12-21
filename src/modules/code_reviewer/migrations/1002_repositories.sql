-- GitHub repositories connected to the code reviewer, and the pull request
-- a review was of. Reviews are kept when their repository is removed.
CREATE TABLE repositories (
    id             uuid PRIMARY KEY,
    -- owner/name, in GitHub's own spelling; unique whatever the case.
    full_name      text NOT NULL,
    -- Review pull requests opened after auto_since automatically, once each.
    auto_review    boolean NOT NULL DEFAULT false,
    -- When automatic review was last switched on; NULL while it is off.
    auto_since     timestamptz,
    -- Post each review of this repository's pull requests when it
    -- finishes; when off, a review waits for someone to post it.
    auto_post      boolean NOT NULL DEFAULT true,
    last_polled_at timestamptz,
    -- The last look's failure, as a sentence; NULL when it went well.
    last_error     text,
    created_at     timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX repositories_full_name ON repositories (lower(full_name));

ALTER TABLE reviews
    ADD COLUMN repository_id uuid REFERENCES repositories (id) ON DELETE SET NULL,
    ADD COLUMN pr_number     integer,
    -- The pull request's head when queued; the commit reviewed once done.
    ADD COLUMN head_sha      text,
    ADD COLUMN trigger       text NOT NULL DEFAULT 'manual' CHECK (trigger IN ('manual', 'auto')),
    -- Whether the review is posted to its pull request when it finishes
    -- (the repository's auto_post when it was queued).
    ADD COLUMN post          boolean NOT NULL DEFAULT false,
    ADD COLUMN posted_at     timestamptz,
    ADD COLUMN posted_url    text,
    ADD COLUMN post_error    text;
CREATE INDEX reviews_pull ON reviews (repository_id, pr_number);

-- The module's settings: one row. Reviews running at once: more wait in
-- the queue and start as others finish (enforced where a review is claimed).
CREATE TABLE settings (
    id                     boolean PRIMARY KEY DEFAULT true CHECK (id),
    max_concurrent_reviews integer NOT NULL DEFAULT 3 CHECK (max_concurrent_reviews BETWEEN 1 AND 16),
    updated_at             timestamptz NOT NULL DEFAULT now()
);
INSERT INTO settings DEFAULT VALUES;
