-- Accounts, their sessions and API tokens, the sign-in throttle and the
-- audit log (decision 0036). No password, session id or token is ever
-- stored: a password only as an argon2id hash, the others only as SHA-256
-- of 32 random bytes.

CREATE TABLE accounts (
    id                  uuid PRIMARY KEY,
    name                text NOT NULL CHECK (name ~ '^[A-Za-z0-9._@+-]{1,64}$'),
    role                text NOT NULL CHECK (role IN ('viewer', 'reviewer', 'admin')),
    enabled             boolean NOT NULL DEFAULT true,
    password_hash       text NOT NULL,
    -- Goes up when the password changes or the account is disabled. A
    -- session or token carries the epoch it was made in and is good only
    -- while it is the account's: all of them end in one write, also one
    -- being made at that moment.
    epoch               integer NOT NULL DEFAULT 1,
    created_at          timestamptz NOT NULL DEFAULT now(),
    password_changed_at timestamptz NOT NULL DEFAULT now(),
    last_signed_in_at   timestamptz
);
-- A name is one person's whatever its case.
CREATE UNIQUE INDEX accounts_name ON accounts (lower(name));

CREATE TABLE account_sessions (
    hash         bytea PRIMARY KEY,
    account_id   uuid NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    epoch        integer NOT NULL,
    created_at   timestamptz NOT NULL DEFAULT now(),
    last_used_at timestamptz NOT NULL DEFAULT now(),
    -- The absolute limit; the sliding one is counted from last_used_at.
    expires_at   timestamptz NOT NULL
);
CREATE INDEX account_sessions_account ON account_sessions (account_id);

CREATE TABLE account_tokens (
    id           uuid PRIMARY KEY,
    hash         bytea NOT NULL UNIQUE,
    account_id   uuid NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    epoch        integer NOT NULL,
    name         text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 80),
    created_at   timestamptz NOT NULL DEFAULT now(),
    expires_at   timestamptz,
    last_used_at timestamptz
);
CREATE INDEX account_tokens_account ON account_tokens (account_id);

-- A browser an account has signed in from: its attempts are counted by
-- themselves, so strangers guessing at the name never lock its owner out.
CREATE TABLE account_devices (
    hash         bytea PRIMARY KEY,
    account_id   uuid NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    last_used_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX account_devices_account ON account_devices (account_id);

-- Failed sign-ins, counted per name tried, per address and per known
-- browser. The key is a hash: people type passwords in the name field.
CREATE TABLE sign_in_throttle (
    key           bytea PRIMARY KEY,
    failures      integer NOT NULL,
    last_at       timestamptz NOT NULL,
    blocked_until timestamptz
);

-- Who did what, when, to what: names and ids only. No foreign key: an entry
-- outlives the account it names.
CREATE TABLE audit_log (
    id         bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    at         timestamptz NOT NULL DEFAULT now(),
    actor_id   uuid,
    actor_name text,
    -- session, token: a signed-in person; open: used while there was no
    -- account; command: on the server's machine; sign_in: whoever tried to
    -- sign in; automatic: the server by itself.
    how        text NOT NULL CHECK (how IN ('session', 'token', 'open', 'command', 'sign_in', 'automatic')),
    token_name text,
    action     text NOT NULL,
    target     text NOT NULL DEFAULT '',
    detail     text NOT NULL DEFAULT '',
    address    text
);
CREATE INDEX audit_log_at ON audit_log (at);
CREATE INDEX audit_log_action ON audit_log (action, id DESC);

-- How many days of the audit log are kept; NULL keeps all of it.
CREATE TABLE audit_settings (
    one       boolean PRIMARY KEY DEFAULT true CHECK (one),
    keep_days integer CHECK (keep_days BETWEEN 1 AND 3650)
);
INSERT INTO audit_settings (one) VALUES (true);
