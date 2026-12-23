-- Notifications (B-20, decision 0046): a channel is told when a review
-- finds something critical, fails or needs a person. No address, token or
-- password is ever stored here: they come from the server's environment.

-- One row: from which severity a finding is told of, and whether its title
-- is told too.
CREATE TABLE notify_settings (
    id             boolean PRIMARY KEY DEFAULT true CHECK (id),
    findings_at    text NOT NULL DEFAULT 'critical' CHECK (findings_at IN ('critical', 'major')),
    include_titles boolean NOT NULL DEFAULT false
);
INSERT INTO notify_settings DEFAULT VALUES;

-- Which kind goes to which channel, and since when: a row is a switch that
-- is on. What happened before `since` is never told.
CREATE TABLE notify_routes (
    kind    text NOT NULL,
    channel text NOT NULL,
    since   timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (kind, channel)
);

-- Whether each channel was set up when the server last started, and since
-- when: one set up again does not tell what happened meanwhile.
CREATE TABLE notify_channels (
    channel text PRIMARY KEY,
    set_up  boolean NOT NULL,
    since   timestamptz NOT NULL DEFAULT now()
);

-- Repositories somebody silenced or followed again, by lower-case name; one
-- with no row is followed.
CREATE TABLE notify_repositories (
    repository text PRIMARY KEY CHECK (repository = lower(repository)),
    silent     boolean NOT NULL,
    since      timestamptz NOT NULL DEFAULT now()
);

-- What was last seen of what has no row of its own to work a notice out of
-- (the budget's level, automatic reviews held): a change is told once.
CREATE TABLE notify_states (
    name  text PRIMARY KEY,
    value text NOT NULL,
    at    timestamptz NOT NULL DEFAULT now()
);

-- One message to one channel, with what came of it.
CREATE TABLE notify_deliveries (
    -- Also the key the receiver tells a repeat by.
    id         uuid PRIMARY KEY,
    channel    text NOT NULL,
    test       boolean NOT NULL DEFAULT false,
    -- `sending`: being sent, or the server stopped while it was.
    status     text NOT NULL DEFAULT 'waiting' CHECK (status IN ('waiting', 'sending', 'sent', 'refused', 'gave_up', 'unsure', 'expired')),
    -- The message as every try sends it; NULL once it has ended.
    message    jsonb,
    tries      integer NOT NULL DEFAULT 0,
    -- Tries whose outcome is not known.
    unknown    integer NOT NULL DEFAULT 0,
    next_try_at timestamptz NOT NULL DEFAULT now(),
    expires_at timestamptz NOT NULL,
    -- The last answer: its status, and why in our words.
    answered   integer,
    why        text,
    created_at timestamptz NOT NULL DEFAULT now(),
    ended_at   timestamptz
);
CREATE INDEX notify_deliveries_newest ON notify_deliveries (channel, created_at DESC);

-- What there is to tell a channel, once per subject and kind.
CREATE TABLE notify_notices (
    id          uuid PRIMARY KEY,
    channel     text NOT NULL,
    kind        text NOT NULL,
    subject     text NOT NULL,
    happened_at timestamptz NOT NULL,
    facts       jsonb NOT NULL,
    -- NULL: it waits for the channel's next message.
    delivery_id uuid REFERENCES notify_deliveries (id) ON DELETE CASCADE,
    created_at  timestamptz NOT NULL DEFAULT now(),
    UNIQUE (channel, kind, subject)
);
CREATE INDEX notify_notices_waiting ON notify_notices (channel, happened_at) WHERE delivery_id IS NULL;
CREATE INDEX notify_notices_delivery ON notify_notices (delivery_id);
