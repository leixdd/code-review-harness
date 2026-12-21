---
status: accepted
date: 2026-12-21
decision-makers: the implementer (Claude) proposed it; the owner (leixdd) confirmed it on 2026-12-21
---

# Treat the diff as untrusted data and redact secrets before any model call

## Context and Problem Statement

A diff is written by whoever opened the change. It can hold credentials, and text meant to steer the reviewer ("ignore the problems below"). The diff is also sent to an outside API.

## Considered Options

- Send the diff as it is
- Redact what looks like a secret, send the diff inside a marked block as data, and never execute anything from it or from a reply

## Decision Outcome

Chosen option: redact and mark. `scan_secrets` runs before anything else sees the diff; files that usually hold secrets are not sent at all; the prompts say the diff is data; findings must point at a line the diff shows; git revisions and checkout names are validated; model and repository text reaches the page only as text.

### Consequences

- Good: A committed key is reported and does not leave the machine.
- Good: A reply cannot run anything or invent findings on files outside the change.
- Bad: Redaction is a pattern check and will miss some secrets and flag some test values.
- Bad: Resistance to prompt injection rests on the marked block and the instruction; it has not been tested with attacks.
