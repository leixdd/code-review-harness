-- Webhooks (B-19, decision 0040): GitHub says that a pull request changed.

-- The signed deliveries of the last days: GitHub's delivery id, so one that
-- comes again is known, and what came of it, for the page. Never a payload,
-- a signature or a title.
CREATE TABLE webhook_deliveries (
    -- GitHub's X-GitHub-Delivery.
    id          uuid PRIMARY KEY,
    received_at timestamptz NOT NULL DEFAULT now(),
    event       text NOT NULL,
    action      text,
    -- As the delivery named it: it need not be connected here.
    repository  text,
    pr_number   integer,
    -- `waiting` until the look it asked for is done.
    outcome     text NOT NULL CHECK (outcome IN ('waiting', 'queued', 'in_flight', 'nothing_new', 'skipped', 'not_open', 'auto_off',
                                                 'not_connected', 'paused', 'failed', 'left_to_poll', 'ignored', 'ping')),
    -- More about the outcome, in the server's own words.
    detail      text,
    review_id   uuid REFERENCES reviews (id) ON DELETE SET NULL
);

CREATE INDEX webhook_deliveries_received ON webhook_deliveries (received_at DESC);

-- What decides whether the poller may leave a repository out for a while.
ALTER TABLE repositories
    -- The last signed pull request delivery for it.
    ADD COLUMN webhook_at     timestamptz,
    -- When the poller's last whole look began that found nothing to do; NULL:
    -- the last one found something or failed.
    ADD COLUMN looked_at      timestamptz,
    -- When something last asked for a look: a changed setting, a delivery
    -- that could not be dealt with.
    ADD COLUMN look_wanted_at timestamptz;
