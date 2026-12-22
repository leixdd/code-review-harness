-- Since when GitHub's rate limit keeps a reply or its answer waiting (B-14):
-- waited out and not counted as a try, for a day at most.
ALTER TABLE replies ADD COLUMN limited_since timestamptz;
