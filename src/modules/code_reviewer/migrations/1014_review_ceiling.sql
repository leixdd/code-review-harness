-- What one review may use (decision 0041): US dollars where the review's
-- model has a price per call, input tokens on a login. 0: no ceiling. Not
-- set (null): for the settings the server's default, for a repository the
-- server's.
ALTER TABLE settings
    ADD COLUMN max_cost double precision CHECK (max_cost >= 0 AND max_cost <= 10000),
    ADD COLUMN max_input_tokens bigint CHECK (max_input_tokens >= 0 AND max_input_tokens <= 1000000000);
ALTER TABLE repositories
    ADD COLUMN max_cost double precision CHECK (max_cost >= 0 AND max_cost <= 10000),
    ADD COLUMN max_input_tokens bigint CHECK (max_input_tokens >= 0 AND max_input_tokens <= 1000000000);
-- A review of the files the one it follows left out, at the same commit.
ALTER TABLE reviews ADD COLUMN rest boolean NOT NULL DEFAULT false;
