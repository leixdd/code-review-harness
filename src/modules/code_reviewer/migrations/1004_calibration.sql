-- The decision model's lines, per decision model (a profile): a review
-- started with that decision model is labelled with these lines instead of
-- the instruction file's (check_finding/prompts/settings.md). No row: the
-- file's lines. Fractions from 0 to 1, the reject line below the confirm
-- line.
CREATE TABLE decision_profiles (
    model text PRIMARY KEY,
    confirm_at double precision NOT NULL,
    reject_at double precision NOT NULL,
    updated_at timestamptz NOT NULL DEFAULT now(),
    CHECK (0 <= reject_at AND reject_at < confirm_at AND confirm_at <= 1)
);

-- Calibration runs: the evaluation set run on the server's own models
-- (source 'run'), or a stored run's eval.json brought in (source 'import').
-- points: every finding the decision model checked, with the chance it gave
-- and its label (a person may relabel one); summary: the counts and the
-- recommendation when it finished; usage: what a run cost.
CREATE TABLE calibration_runs (
    id uuid PRIMARY KEY,
    created_at timestamptz NOT NULL DEFAULT now(),
    status text NOT NULL CHECK (status IN ('queued', 'running', 'done', 'failed')),
    source text NOT NULL CHECK (source IN ('run', 'import')),
    provider text,
    review_model text,
    decision_model text NOT NULL,
    points jsonb,
    summary jsonb,
    error text,
    usage jsonb
);

CREATE INDEX calibration_runs_by_model ON calibration_runs (decision_model, created_at DESC);

-- One calibration run at a time: a second one queued while another is
-- queued or running breaks this index, and the API answers 409.
CREATE UNIQUE INDEX calibration_runs_one_active ON calibration_runs ((true)) WHERE status IN ('queued', 'running');
