---
status: accepted
date: 2026-12-21
decision-makers: the implementer (Claude) proposed it; the owner (leixdd) confirmed it on 2026-12-21
---

# Check each finding a second time, and only label it

## Context and Problem Statement

Models report problems that are not there. A reviewer that cries wolf is ignored; one that silently drops findings hides real problems.

## Considered Options

- Report every finding as given
- A second model call per finding that removes the ones it rejects
- A second call that labels each finding and removes nothing

## Decision Outcome

Chosen option: label and remove nothing. Each finding gets `confirmed`, `unsure`, `rejected` or `not_checked`, with the checker's confidence and reason. Rejected findings are shown apart as likely false positives.

### Consequences

- Good: The reader sees the second opinion and still judges for themselves.
- Good: Follows the marketing harness's rule that checks only warn.
- Bad: Roughly doubles the model calls.
- Bad: The same model reviews and checks, so it is not an independent opinion; on the one real run it confirmed everything.

## More Information

Checks can be turned off per review (`--no-checks`, `checks: false`).
