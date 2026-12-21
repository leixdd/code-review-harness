---
status: accepted
date: 2026-12-21
decision-makers: the owner (leixdd), 2026-12-21 (a limit of 3 by default, configurable in the page); the implementer (Claude) chose how it is enforced, not yet reviewed by the owner
---

# A queue with a configurable limit on reviews running at once

## Context and Problem Statement

Automatic review can queue many pull requests at once. Each review makes several model calls; providers and subscriptions have rate limits, and every call costs money. Until now the number of reviews at once was the number of worker tasks, fixed at startup (`REVIEWER_WORKERS`).

## Considered Options

- The number of worker tasks, set at startup
- A limit stored in the database, read where a review is claimed, set on a settings page

## Decision Outcome

Chosen option: a limit in the database. The code reviewer's `settings` table holds `max_concurrent_reviews` (3 by default, 1 to 16), shown and changed on the Settings page (`GET`/`PUT /api/settings`). More reviews than that wait in the queue, oldest first, and start as others finish. The server always runs 16 worker tasks; a worker claims a review only while fewer than the limit are running. Every claim is one transaction that first takes the same Postgres advisory lock, so the count and the claim cannot interleave between workers and the limit is never exceeded. A new limit applies to the next claim (idle workers are woken when it is raised); running reviews are never stopped. `REVIEWER_WORKERS` is gone.

### Consequences

- Good: A burst of pull requests cannot run into the provider's rate limits or spend faster than the team chose; the limit changes without a restart.
- Good: A queued review says how many are ahead of it.
- Bad: Claims are serialised by one lock (cheap: a claim is one short statement).
- Bad: Still one server process per database (backlog B-25); with two, each would respect the same limit, since it is counted in the database, but requeueing at startup would be wrong.

## More Information

`src/modules/code_reviewer/db.rs` (`claim`), migration `1002_repositories.sql`. Checked by hand against a slow stand-in model: with the limit at 2 and 5 reviews queued, never more than 2 ran; raising it to 4 started the waiting one at once.
