---
status: accepted
date: 2026-12-21
decision-makers: the owner (leixdd)
---

# Record architecture decisions with MADR

## Context and Problem Statement

Decisions about this harness were made quickly, by voice and chat, while it was being built. Without a record, the reasons are lost and a later change can undo one without knowing it was deliberate.

## Considered Options

- MADR (Markdown Architectural Decision Records) in `docs/decisions/`
- Notes in `CLAUDE.md` only
- No record

## Decision Outcome

Chosen option: MADR in `docs/decisions/`, one file per decision, numbered. Each record names who made the decision.

### Consequences

- Good: The reasons sit next to the code and are reviewed like code.
- Good: A record says whether the owner decided it or the implementer did, so the owner can see what still needs their agreement.
- Bad: Records must be kept up when a decision changes: a superseded one is marked, not deleted.

## More Information

Format: MADR 4.0.0. A new decision copies `template.md`.
