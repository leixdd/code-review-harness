-- The monthly budget, for the whole server (there are no users): one row.
-- Months are calendar months in UTC. The spend itself is never stored here:
-- it is added up from the code reviewer's reviews each time.
CREATE TABLE cost_budget (
    id              boolean PRIMARY KEY DEFAULT true CHECK (id),
    -- US dollars a month; NULL: no budget (the default).
    monthly_usd     numeric(14, 2) CHECK (monthly_usd > 0 AND monthly_usd <= 1000000),
    -- Warn from this share of the budget spent.
    warn_at_percent integer NOT NULL DEFAULT 80 CHECK (warn_at_percent BETWEEN 1 AND 99),
    -- Over the budget: 'warn' (reviews go on) or 'pause_auto' (automatic
    -- reviews and follow-ups are not queued; manual reviews still run).
    on_exceed       text NOT NULL DEFAULT 'warn' CHECK (on_exceed IN ('warn', 'pause_auto')),
    -- The highest level already published for a month (`costs.budget`), so
    -- each crossing is published once, also across a restart.
    alert_month     text CHECK (alert_month ~ '^[0-9]{4}-[0-9]{2}$'),
    alert_level     text CHECK (alert_level IN ('none', 'ok', 'warning', 'over')),
    updated_at      timestamptz NOT NULL DEFAULT now()
);
INSERT INTO cost_budget (id) VALUES (true);
