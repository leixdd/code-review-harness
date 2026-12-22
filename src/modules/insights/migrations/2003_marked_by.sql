-- Who marked a finding: the account's name as it was then. Null: not
-- recorded (marked before there were accounts, or without sign-in).
ALTER TABLE finding_feedback ADD COLUMN marked_by text;
