-- Whether each review of a repository adds a short summary of the change
-- (decision 0038). Off by default: one more model call per review.
ALTER TABLE repositories ADD COLUMN summary boolean NOT NULL DEFAULT false;
