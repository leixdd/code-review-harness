# Accounts

Who may use the server, and what they did (decision 0036).

- **What you give it:** a name and a password, or an API token; as an admin, accounts and their roles.
- **What you get:** a session or a token with a role (`viewer`, `reviewer`, `admin`), and an audit log of who did what, when, to what.

Always on: a `REVIEWER_MODULES` without it does not switch it off. Setting up a server others reach: [docs/deploying.md](../../../docs/deploying.md).

## How it fits

The checking is not here. The shell's guard (`src/server/guard.rs`) stands once around every `/api` route, asks this module who a request comes from, and compares their role with the one the route declares. Other modules never import this one: a handler that wants the person takes `Extension<Actor>` from `server/access`, and one with something to say in the audit log takes `Extension<Note>`.

## Files

| File | What |
|---|---|
| `mod.rs` | The routes, and what the shell uses: `identify`, `sign_in_needed`, `ended`, `record`. |
| `api.rs` | The handlers. |
| `model.rs` | Limits, the checks on names and passwords, the list of actions. |
| `db.rs` | The queries; the last-admin rule, under a lock. |
| `secrets.rs` | argon2id (at most 4 at a time), random ids, their hashes. A password's type prints as nothing. |
| `cookies.rs` | The two cookies. |
| `throttle.rs` | Failed sign-ins counted per name, address and known browser, in the database. |
| `command.rs` | `reviewer-server account add, password, unlock, list`. |
| `migrations/` | 6001: `accounts`, `account_sessions`, `account_tokens`, `account_devices`, `sign_in_throttle`, `audit_log`, `audit_settings`; 6002: a browser known to several accounts, the audit log kept at least 30 days (6000-6999). |
| `ui/web/` | "Your account", "Accounts" and "Audit log". The sign-in form itself is the page shell's (`web/js/shell/session.js`): it is needed before any module is known. |

## Worth knowing

- **Ending everything at once:** an account has an `epoch`; a session or token is good only in the epoch it was made in. A new password or disabling raises it, one write. Open WebSockets close at once in this process, and within 5 seconds when a command on the machine did it. While the database cannot say, one stays open for 60 seconds at most.
- **An unknown name costs as much as a wrong password:** the same work is done against a made-up hash, and the answer is the same.
- **Nothing readable is stored:** passwords as argon2id, ids and tokens as SHA-256 of 32 random bytes, throttle keys as hashes, since people type passwords into the name field. A failed sign-in is logged with the name only when it is an account's.
- **Password guessing** on a name makes strangers wait, not its owner: a browser that signed in before is counted by itself, and sessions and tokens are not touched. A browser two people use is known to both, each with their own count. An owner on a new browser does wait, up to 15 minutes, or `account unlock`.
- **The audit log's own setting:** changing how long entries are kept leaves an entry with the old and the new value, which is never removed; the least is 30 days.

## API (under `/api`)

[docs/api.md](../../../docs/api.md#signing-in).

## Not built yet

A second factor, single sign-on, a password that must be changed at first use, roles per repository, exporting the audit log.
