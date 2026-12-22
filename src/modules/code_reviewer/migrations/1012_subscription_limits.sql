-- The subscription's limits (B-31, decision 0039): the newest reading per
-- provider, as a review's own output reported it (`platform::limits::Reading`:
-- each window's share used, reset time, status and when it was read, whether
-- extra usage is in use, and until when a reached limit holds). Never an id
-- or anything of the login.
CREATE TABLE subscription_limits (
    provider text PRIMARY KEY CHECK (provider IN ('claude-cli')),
    reading  jsonb NOT NULL CHECK (jsonb_typeof(reading) = 'object'),
    read_at  timestamptz NOT NULL
);

-- Automatic reviews wait while a window is at or above this share, in
-- percent; NULL: they do not.
ALTER TABLE settings
    ADD COLUMN hold_auto_at_percent integer CHECK (hold_auto_at_percent BETWEEN 1 AND 100);
