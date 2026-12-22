-- Who stored a text last: the account's name as it was then. Null: not
-- recorded (stored before there were accounts, or without sign-in).
ALTER TABLE guideline_defaults ADD COLUMN updated_by text;
ALTER TABLE guideline_repositories ADD COLUMN updated_by text;
