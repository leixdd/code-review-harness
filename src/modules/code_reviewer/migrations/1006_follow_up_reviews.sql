-- Follow-up reviews (B-03): when a reviewed pull request gets new commits,
-- review only what changed since the head an earlier review covered.

-- Review the new commits of a pull request already reviewed here, when
-- automatic review is on (the poller). On by default.
ALTER TABLE repositories
    ADD COLUMN review_new_commits boolean NOT NULL DEFAULT true;

ALTER TABLE reviews
    -- The earlier review a follow-up follows (the newest finished review
    -- of the same pull request when it was queued); NULL for a first review.
    ADD COLUMN follows   uuid REFERENCES reviews (id) ON DELETE SET NULL,
    -- The head that earlier review covered: the follow-up reviews the
    -- commits since it.
    ADD COLUMN since_sha text;

-- The reviews of one pull request still to finish (at most one is queued
-- or running at a time; `db::insert_pull` enforces it under a lock).
CREATE INDEX reviews_pull_open ON reviews (repository_id, pr_number) WHERE status IN ('queued', 'running');
