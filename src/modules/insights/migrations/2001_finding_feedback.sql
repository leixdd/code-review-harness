-- A person's mark on a finding: useful or wrong. One mark per finding of a
-- review (the last one given); undoing it deletes the row. Keyed by the
-- code reviewer's review id and the finding's id in that review (`f-1`),
-- with no foreign key: the reviews are another module's table, and a mark
-- whose review is gone is simply never counted.
CREATE TABLE finding_feedback (
    review_id  uuid NOT NULL,
    finding_id text NOT NULL CHECK (finding_id ~ '^f-[0-9]{1,6}$'),
    mark       text NOT NULL CHECK (mark IN ('useful', 'wrong')),
    marked_at  timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (review_id, finding_id)
);
