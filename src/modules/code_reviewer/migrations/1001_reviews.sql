-- The code reviewer's reviews: one row per review asked for, queued and
-- run by the module's workers.
CREATE TABLE reviews (
    id          uuid PRIMARY KEY,
    status      text NOT NULL DEFAULT 'queued' CHECK (status IN ('queued', 'running', 'done', 'failed')),
    -- The stage a running review is in; the stage a failed one failed in.
    stage       text,
    -- For display while it runs: {batches_done, batches_total, checks_done,
    -- checks_total, guidelines}. Never read by the run.
    progress    jsonb,
    -- What was asked: {repo, base, head, diff_file, guidelines, checks}. A
    -- pasted diff is kept in a file until its review ends, never here.
    request     jsonb NOT NULL,
    -- The finished review (shared::types::Review); NULL until done.
    result      jsonb,
    -- What the run used and cost (platform::usage::Usage), failed runs too.
    usage       jsonb,
    -- Which instructions the run used (platform::prompts::PromptsUsed).
    prompts     jsonb,
    error       text,
    created_at  timestamptz NOT NULL DEFAULT now(),
    started_at  timestamptz,
    finished_at timestamptz
);
CREATE INDEX reviews_queue ON reviews (created_at) WHERE status = 'queued';
CREATE INDEX reviews_newest ON reviews (created_at DESC);
