---
status: accepted
date: 2026-12-21
decision-makers: the owner (leixdd)
---

# Changes to the harness are reviewed by the harness itself

## Context and Problem Statement

The harness is developed with AI agents: an orchestrator, a developer and a tester. Until now a change was reviewed by the orchestrator and committed to `main` directly. The harness can now review a pull request and post its findings. The question was who reviews changes to the harness from here on.

## Considered Options

- Keep reviewing changes with other agents (the orchestrator, a reviewer sub-agent)
- Review every change with the harness itself, on a pull request
- No review

## Decision Outcome

Chosen option: the harness reviews its own changes. Once the pull request work that was in progress on 2026-12-21 has landed, every feature or fix goes on a branch and a pull request in this repository, the harness reviews it (automatically, or with the Review button), and its findings are dealt with before the pull request is merged. Code review is not delegated to other sub-agents. The owner's reason: using the reviewer on its own development is the best test of it.

### Consequences

- Good: every change exercises the real product end to end, on real code, so weaknesses in the reviewer show up where the people who can fix them are looking.
- Good: the history of pull requests becomes a record of what the reviewer found and missed, which feeds the evaluation set (backlog B-01).
- Bad: a change that breaks the reviewer can stop it from reviewing the fix. The last working build is kept to review with, and the owner can merge without a review when the reviewer itself is what is broken.
- Bad: no more commits straight to `main`, so small edits take a pull request too.

## More Information

The `tester` agent still probes behaviour by running the tool: that is testing, not code review, and it stays. The reviewer sees only the diff today (backlog B-02), so the orchestrator still checks that a change fits the architecture before merging.
