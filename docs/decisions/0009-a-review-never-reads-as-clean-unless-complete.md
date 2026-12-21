---
status: accepted
date: 2026-12-21
decision-makers: the implementer (Claude) proposed it; the owner (leixdd) confirmed it on 2026-12-21
---

# A review never reads as clean unless it was complete

## Context and Problem Statement

The dangerous failure of a reviewer is saying "no problems" when it did not look: a request failed, or the change held nothing it reviews.

## Considered Options

- One result: a list of findings, empty when nothing was found
- Explicit statuses, where only one of them can mean clean

## Decision Outcome

Chosen option: explicit statuses: `complete`, `incomplete`, `nothing_to_review`, and a failed run. Only `complete` with no findings means clean. Everything not reviewed is listed with its reason, and the CLI exits 2 when a review is not complete.

### Consequences

- Good: A script or a person cannot mistake a failed review for a pass.
- Good: Severities are kept exactly as the reviewer gave them.
- Bad: Callers must handle more than one outcome.
