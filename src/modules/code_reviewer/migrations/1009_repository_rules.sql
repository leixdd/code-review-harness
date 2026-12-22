-- Review rules per repository (B-09, decision 0034). The defaults are what
-- happened before them: every base branch, drafts not reviewed
-- automatically, bots reviewed, no path ignored, every finding posted.
-- The patterns are checked by the API before they are written.
ALTER TABLE repositories
    -- Base branches automatic review takes; empty: all.
    ADD COLUMN base_branches text[] NOT NULL DEFAULT '{}' CHECK (cardinality(base_branches) <= 100),
    ADD COLUMN skip_drafts   boolean NOT NULL DEFAULT true,
    ADD COLUMN skip_bots     boolean NOT NULL DEFAULT false,
    -- Paths no review sends to the model.
    ADD COLUMN ignore_paths  text[] NOT NULL DEFAULT '{}' CHECK (cardinality(ignore_paths) <= 100),
    -- Findings below this are held back from posting; NULL: none are.
    ADD COLUMN min_severity  text CHECK (min_severity IN ('critical', 'major', 'minor', 'trivial', 'info'));
