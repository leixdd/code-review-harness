---
status: accepted
date: 2026-12-21
decision-makers: the owner (leixdd)
---

# Review guidelines: the request's, then the repository's, then defaults per stack

## Context and Problem Statement

A connected repository (say React or Next.js) may have no configuration saying how it should be reviewed. The owner wanted the system to say so, fall back to a default, and allow the default to be overridden.

## Considered Options

- Require guidelines before any review
- Always use one general default
- A precedence: given with the request, then the repository's own file, then built-in defaults for the stack detected, with a notice

## Decision Outcome

Chosen option: the precedence, with a notice. The repository's file is `.reviewer/guidelines.md`. The defaults are Markdown files in `src/config/guidelines/` (general, typescript, react, nextjs, rust, python).

### Consequences

- Good: A repository with no configuration is still reviewed sensibly, and the review says the defaults were used and how to override them.
- Good: Defaults are edited as Markdown and apply to the next review without a rebuild.
- Bad: The repository's file is read from the base revision, so a change to it takes effect only after it is merged. This is deliberate: a change under review cannot rewrite the rules it is reviewed by.
- Bad: Five stacks only; detection is by manifests and file names.

## More Information

There is no page for editing each stack's guidelines yet; they are edited as files.
