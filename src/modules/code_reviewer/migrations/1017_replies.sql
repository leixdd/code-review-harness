-- Answers to replies (B-14, decision 0043).

-- Off by default: a model call per reply, and it writes to the pull request.
ALTER TABLE repositories
    ADD COLUMN answer_replies   boolean NOT NULL DEFAULT false,
    -- When it was last switched on: replies written before are not answered.
    ADD COLUMN replies_on_at    timestamptz,
    -- Where the poller goes on reading the repository's review comments, and
    -- GitHub's tag of the last answer (nothing new then costs nothing).
    ADD COLUMN replies_since    timestamptz,
    ADD COLUMN replies_etag     text,
    ADD COLUMN replies_read_at  timestamptz,
    -- The last reading's failure, as a sentence; NULL when it went well.
    ADD COLUMN replies_error    text,
    -- The last signed delivery about a review comment; NULL also when one
    -- could not be dealt with, so the poller looks.
    ADD COLUMN reply_webhook_at timestamptz;

-- Whether a posted review's comments were read back, with their ids: once,
-- when the first reply on its pull request is seen.
ALTER TABLE reviews ADD COLUMN comments_read_at timestamptz;

-- The harness's own line comments, by GitHub's id: the only thing that says
-- a comment is ours (it posts as a person's login).
CREATE TABLE posted_comments (
    comment_id bigint PRIMARY KEY,
    review_id  uuid NOT NULL REFERENCES reviews (id) ON DELETE CASCADE,
    finding_id text NOT NULL
);
CREATE INDEX posted_comments_review ON posted_comments (review_id);

-- One row per reply to one of them, for good: a reply that has a row is
-- never taken up a second time, whoever sees it again.
CREATE TABLE replies (
    id            uuid PRIMARY KEY,
    -- GitHub's id of the reply.
    comment_id    bigint NOT NULL UNIQUE,
    repository_id uuid REFERENCES repositories (id) ON DELETE SET NULL,
    review_id     uuid NOT NULL REFERENCES reviews (id) ON DELETE CASCADE,
    finding_id    text NOT NULL,
    pr_number     integer NOT NULL,
    -- The thread's first comment: ours.
    root_id       bigint NOT NULL,
    author        text NOT NULL,
    -- GitHub's word for what the author is to the repository.
    association   text NOT NULL,
    body          text NOT NULL,
    url           text NOT NULL,
    written_at    timestamptz NOT NULL,
    noticed_at    timestamptz NOT NULL DEFAULT now(),
    status        text NOT NULL DEFAULT 'waiting' CHECK (status IN ('waiting', 'working', 'draft', 'posting', 'answered', 'nothing', 'skipped', 'dropped', 'failed')),
    -- Why it was skipped, failed, or is a draft.
    why           text,
    tries         integer NOT NULL DEFAULT 0,
    not_before    timestamptz,
    -- What the model decided; `take_over`: a limit was reached and no model
    -- was asked.
    decision      text CHECK (decision IN ('answer', 'withdraw', 'nothing', 'take_over')),
    -- For a withdrawal: why, and the words it stands on.
    reason        text,
    evidence      text,
    -- The words for the thread, as they are or will be posted.
    answer        text,
    -- GitHub's id and address of the answer; the id is ours too.
    answer_id     bigint UNIQUE,
    answer_url    text,
    answered_at   timestamptz,
    -- Who sent, changed or dropped a draft; NULL: nobody did.
    handled_by    text,
    usage         jsonb,
    -- When a model was asked.
    asked_at      timestamptz
);
CREATE INDEX replies_review ON replies (review_id);
CREATE INDEX replies_thread ON replies (root_id);
CREATE INDEX replies_open ON replies (noticed_at) WHERE status IN ('waiting', 'working', 'posting');
CREATE INDEX replies_asked ON replies (asked_at) WHERE asked_at IS NOT NULL;

-- Findings the model withdrew, by the review that first reported them. Apart
-- from people's own marks; the merge check still counts one until an admin
-- confirms it.
CREATE TABLE withdrawals (
    review_id    uuid NOT NULL REFERENCES reviews (id) ON DELETE CASCADE,
    finding_id   text NOT NULL,
    reply_id     uuid NOT NULL REFERENCES replies (id) ON DELETE CASCADE,
    withdrawn_at timestamptz NOT NULL DEFAULT now(),
    confirmed_at timestamptz,
    confirmed_by text,
    -- The follow-up that found it again on changed lines, or that could not
    -- compare them: it counts again, until it is withdrawn anew.
    found_again_in uuid,
    PRIMARY KEY (review_id, finding_id)
);

-- What came of a delivery about a comment.
ALTER TABLE webhook_deliveries DROP CONSTRAINT webhook_deliveries_outcome_check;
ALTER TABLE webhook_deliveries ADD CONSTRAINT webhook_deliveries_outcome_check
    CHECK (outcome IN ('waiting', 'queued', 'in_flight', 'nothing_new', 'skipped', 'not_open', 'auto_off',
                       'not_connected', 'paused', 'failed', 'left_to_poll', 'ignored', 'ping', 'reply', 'replies_off'));
