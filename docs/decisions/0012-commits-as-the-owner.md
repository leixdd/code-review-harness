---
status: accepted
date: 2026-12-21
decision-makers: the owner (leixdd)
---

# Make commits as the owner's GitHub account

## Context and Problem Statement

Commits made in an agent session would otherwise carry the agent's attribution.

## Considered Options

- Commit as the agent, with co-author lines
- Commit as the owner's account with no agent attribution

## Decision Outcome

Chosen option: commit as `leixdd` (`leixdd@users.noreply.github.com`) with no Claude attribution or co-author line.

### Consequences

- Good: The history shows the owner as author, as in the marketing harness.
- Bad: The history does not show which commits an agent wrote.

## More Information

A fresh clone needs the two `git config` lines in `CLAUDE.md` before its first commit.
