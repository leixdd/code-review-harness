---
status: accepted
date: 2026-12-21
decision-makers: the owner (leixdd) asked for automatic review of new pull requests on 2026-12-21; the implementer (Claude) chose how, not yet reviewed by the owner
---

# Auto review by polling, for pull requests opened after it is switched on, once each

## Context and Problem Statement

The owner asked that a new pull request on a connected repository be reviewed without anyone pressing a button. The server runs locally, usually without a public address, and each review costs model calls.

## Considered Options

- GitHub webhooks: review when GitHub calls the server
- Polling: the server asks GitHub for open pull requests every so often
- Re-review on every push (each new head commit), by either means

## Decision Outcome

Chosen option: polling, for pull requests opened after automatic review was switched on, each reviewed once. Each repository has an `auto_review` switch; turning it on records `auto_since`. Every `REVIEWER_POLL_SECS` (60 by default, at least 15) the server lists each such repository's open, non-draft pull requests and queues a review (trigger `auto`) for each opened at or after `auto_since` that has no review yet. The choice is a pure function (`code_reviewer::model::to_auto_review`), tested without GitHub. New commits to a reviewed pull request are not reviewed again by themselves: the pull requests page marks the review "new commits since this review", and the Review button reviews it again. Each look is recorded on the repository (`last_polled_at`, `last_error` as a sentence); one repository failing never stops the others. Without a GitHub token the poller does not start, and says so once.

### Consequences

- Good: Works on a laptop or behind a firewall: no public address, no webhook secret.
- Good: Switching it on never floods a repository with reviews of old pull requests, and the cost is bounded: one review per new pull request.
- Bad: A new pull request waits up to a minute, and each look costs an API call per repository.
- Bad: A pull request that changes a lot after its first review is not reviewed again unless someone asks (backlog B-03).
- Bad: It assumes one server process per database; two would both poll (backlog B-25).

## More Information

Webhooks (backlog B-19) can be added beside polling where the server has a public address. Reviewing only what changed since the last review, without repeating posted findings, is backlog B-03.
