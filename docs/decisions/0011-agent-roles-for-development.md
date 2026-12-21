---
status: accepted
date: 2026-12-21
decision-makers: the owner (leixdd)
---

# Agent roles: an orchestrator, a developer and a tester

## Context and Problem Statement

Development on this harness is done with AI agents. The owner wanted fixed roles and models.

## Considered Options

- One session does everything
- An orchestrator that delegates to a developer agent and a tester agent

## Decision Outcome

Chosen option: the main session orchestrates on Fable 5.2 at medium effort; `developer` implements on Opus 5.5 at medium effort; `tester` probes on Haiku at xhigh effort and reports defects without fixing them. Definitions are in `.claude/agents/`.

### Consequences

- Good: Building and probing are done by different agents, so a tester does not mark its own work.
- Bad: Whether Haiku accepts xhigh effort is not verified.
- Bad: The harness as first committed was written by the orchestrator session directly, before these roles were set up.
