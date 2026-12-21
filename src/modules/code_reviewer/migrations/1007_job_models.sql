-- Models per job (B-04, decision 0032): each model job's provider, model,
-- effort and base URL as saved on the Settings page, keyed by the job's
-- name ({"review": {"provider": "claude-cli", "model": "sonnet"}, ...}). A
-- job not in it uses the environment's values and the defaults. Never a
-- key: keys come only from the server's environment. A review uses the
-- setting as it is when the review starts.
ALTER TABLE settings
    ADD COLUMN job_models jsonb NOT NULL DEFAULT '{}'::jsonb;
