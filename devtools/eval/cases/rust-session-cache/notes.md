# rust-session-cache

A Rust session cache written with four planted bugs, recreated from the sample changes used on 2026-12-21: a `static mut` map written under a lock but read in `get` without it (a data race, and a `'static` reference into a map that `purge_expired` changes), the expiry test inverted (live sessions are refused, expired ones accepted), `is_admin` defaulting to true for an unknown token, and the session token written to the log.
