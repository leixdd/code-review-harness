-- Several people may sign in from one browser, and each is known there.
ALTER TABLE account_devices DROP CONSTRAINT account_devices_pkey;
ALTER TABLE account_devices ADD PRIMARY KEY (hash, account_id);

-- A short retention would let an admin remove what they have just done.
UPDATE audit_settings SET keep_days = 30 WHERE keep_days < 30;
ALTER TABLE audit_settings DROP CONSTRAINT audit_settings_keep_days_check;
ALTER TABLE audit_settings ADD CONSTRAINT audit_settings_keep_days_check CHECK (keep_days BETWEEN 30 AND 3650);
