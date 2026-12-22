---
status: accepted
date: 2026-12-22
decision-makers: owner (local accounts, the three roles, denied by default, the first admin by command, the audit log), implementer (the rest, not yet reviewed by the owner)
---

# Local accounts, and one guard that denies undeclared routes

## Context and Problem Statement

Anyone who could reach the API could connect repositories, post to GitHub, and change guidelines, budget, rules and models. It was safe only on one machine (backlog B-11). The API serves the page, scripts and a desktop app alike, so the answer cannot live in the page.

## Considered Options

Who people are: a GitHub or other outside sign-in; a proxy that signs people in; local accounts.

Where the check is made: in each handler; per module; once around all routes.

Sessions: signed tokens the server does not store; random ids stored hashed.

## Decision Outcome

Owner: local accounts with a password (argon2id, 12 characters), no outside sign-in; `viewer`, `reviewer` and `admin`; a guard applied once, a route with no declared role refused; without an account the server works on loopback only, and the first admin is made by a command, never over HTTP; personal API tokens; an audit log kept for good by default.

Decided by the implementer, not yet reviewed by the owner:

- **A route declares its role and what it logs beside each other** (`Route`, in the module's `mod.rs`). A write must name its audit action or say why it has none. Tests walk the registered routes and compare them with the declarations, both ways, and with the roles in docs/api.md.
- **Stored sessions, ended by an epoch.** A signed token cannot be ended at once. An account's `epoch` ends every session and token in one write, also one being made at that moment. 72 hours unused, 30 days in all.
- **The throttle counts a known browser by itself.** Counting per name alone lets a stranger lock an admin out; not counting per name lets many addresses guess at one. A browser that has signed in before has a cookie of its own with its own count.
- **How the server is reached is configured, never guessed.** `REVIEWER_PUBLIC_URL` decides `Secure` and the accepted `Origin`; `X-Forwarded-For` is read only with `REVIEWER_BEHIND_PROXY`, and only its last entry.
- **Without an account the caller's address and the `Host` must be loopback**, and a request with a header proxies add is refused: otherwise any web page could reach the server by DNS rebinding, and a forgotten proxy would open it. A proxy on the same machine that adds no header (nginx's bare `proxy_pass`) cannot be detected; docs/deploying.md says to make the admin first.
- **The audit log is kept at least 30 days, and a change of that setting for good.** Otherwise an admin could remove the trace of what they have just done.
- **An open WebSocket whose sign-in cannot be looked at is closed after 60 seconds.** A short database outage closes nothing; a long one does not leave a signed-out person listening.
- **`accounts` cannot be switched off.** Leaving it out of `REVIEWER_MODULES` would otherwise open the server.
- **A viewer sees everything but accounts and the audit log**, diffs and findings of every connected repository included. An estimate needs `reviewer`: it reads a checkout or a pull request for the caller.
- **A token cannot make tokens**, so a leaked one ends when it is revoked. Changing a password ends the tokens too.
- **Passing a merge check is an admin's**, since it opens a merge the check holds back; sending one again is a reviewer's.
- **Dismissing a finding stays a reviewer's, although it can turn later merge checks green** (decision 0037: a kind dismissed before does not count). It never covers a critical finding, a secret or a known vulnerability, it is in the audit log with the reviewer's name, and the check says how many findings it left out. Typing a learning by hand, changing and removing one is an admin's: the first two share a route, so that handler looks at the role itself, the only one that does.
- **The audit entry of a write is made after it succeeded**, in the same task, which a client going away does not stop. If the log cannot be written the change stands and the server's own log says so.
- **Past data has no author**: "not recorded", as is what is done while there is no account.

### Consequences

- Good: a new route is refused until somebody decides who may use it.
- Good: other modules know only an `Actor` with a name and an id.
- Bad: every request reads the session and the account from the database.
- Bad: only 4 passwords are hashed at a time. Sign-ins from very many addresses at once can make real ones wait.
- Bad: no second factor and no password reset by email.
- Bad: an upgrade changes nothing on loopback, but a server that listened on another address no longer starts until it has an admin.

## More Information

Backlog B-11. Decisions 0017 (the API is independent), 0021 (events), 0031 (guidelines), 0035 (learnings), 0037 (the merge check). This replaces what 0028, 0030, 0031, 0035 and 0037 say of anyone being able to change things until B-11. Revisit for roles per repository, single sign-on, or several server processes (B-25: ending a WebSocket at once is per process, 5 seconds otherwise).
