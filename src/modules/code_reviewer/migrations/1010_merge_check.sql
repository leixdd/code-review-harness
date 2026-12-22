-- The merge check (B-17, decision 0037): a commit status on the reviewed
-- head, off unless the repository says at which severity it fails.
ALTER TABLE repositories
    ADD COLUMN fail_check_at text CHECK (fail_check_at IN ('critical', 'major', 'minor'));

-- What the check says of a commit, one row per review and commit: the head
-- when the review was queued and, when another was reviewed, that one too.
CREATE TABLE merge_checks (
    review_id   uuid NOT NULL REFERENCES reviews (id) ON DELETE CASCADE,
    sha         text NOT NULL,
    repo        text NOT NULL,
    pr_number   integer NOT NULL,
    -- The line it is judged at.
    fail_at     text NOT NULL CHECK (fail_at IN ('critical', 'major', 'minor')),
    state       text NOT NULL CHECK (state IN ('pending', 'success', 'failure', 'error')),
    description text NOT NULL,
    target_url  text,
    -- Counts the changes, so an answer from GitHub is only ever recorded
    -- on what was sent.
    seq         integer NOT NULL DEFAULT 1,
    -- When GitHub took it; NULL: not told yet, or `send_error` says why not.
    set_at      timestamptz,
    send_error  text,
    -- Another pull request with the same commit whose check stands on GitHub
    -- instead of this one (a status is the commit's).
    shown_for   integer,
    -- A person passed it by hand, and why.
    passed_at   timestamptz,
    pass_reason text,
    -- Who: the name of the signed-in person, once there is sign-in (B-11).
    passed_by   text,
    -- A later review of the same pull request has this commit's check, so
    -- this one is no longer to be sent.
    superseded  boolean NOT NULL DEFAULT false,
    PRIMARY KEY (review_id, sha),
    CHECK ((passed_at IS NULL) = (pass_reason IS NULL)),
    CHECK (passed_by IS NULL OR passed_at IS NOT NULL)
);

CREATE INDEX merge_checks_commit ON merge_checks (repo, sha);
