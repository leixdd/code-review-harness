-- What happened to findings after they were posted (B-33, decision 0033).
-- The outcomes themselves are not stored: they are worked out from the
-- reviews' records each time they are asked for, so a later follow-up
-- changes them without anything here to correct. Stored here is only what
-- comes from GitHub: each reviewed pull request's state, and the reaction
-- counts on the posted line comments.

-- A reviewed pull request's state as last read (one list of open pull
-- requests per repository, and one read when one leaves that list).
-- `repository` is `owner/name` in lower case.
CREATE TABLE pull_states (
    repository text NOT NULL,
    number     bigint NOT NULL CHECK (number > 0),
    state      text NOT NULL CHECK (state IN ('open', 'closed', 'merged')),
    -- Its head when read; for a closed one, the head it was closed at.
    head_sha   text,
    closed_at  timestamptz,
    checked_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (repository, number)
);

-- The `+1` and `-1` reactions on a finding's posted line comment, as last
-- read: counts only, never who reacted, never any text. Kept apart from
-- the marks given in the page (`finding_feedback`); neither overwrites the
-- other. No foreign key to the code reviewer's `reviews`, as for marks.
CREATE TABLE finding_reactions (
    review_id  uuid NOT NULL,
    finding_id text NOT NULL CHECK (finding_id ~ '^f-[0-9]{1,6}$'),
    up         integer NOT NULL CHECK (up >= 0),
    down       integer NOT NULL CHECK (down >= 0),
    read_at    timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (review_id, finding_id)
);

-- When each reading job last ran, so a restart does not read again sooner
-- than its interval.
CREATE TABLE github_reads (
    job    text PRIMARY KEY CHECK (job IN ('reactions', 'pull_states')),
    ran_at timestamptz NOT NULL
);
