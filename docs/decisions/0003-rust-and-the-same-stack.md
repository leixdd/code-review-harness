---
status: accepted
date: 2026-12-21
decision-makers: the owner (leixdd)
---

# Use Rust and the same stack as the marketing harness

## Context and Problem Statement

The new harness needed a language and a stack.

## Considered Options

- Rust with axum, Postgres through sqlx, clap, and a plain-JavaScript page (the marketing harness's stack)
- Another stack (TypeScript, Python)

## Decision Outcome

Chosen option: the same stack, in Rust ("Use also same stack also using Rust"). git is run as a program, not linked, as the marketing harness runs ffmpeg.

### Consequences

- Good: One stack to know across both harnesses; the architecture checker works unchanged.
- Bad: The page's styles are hand-written CSS, not the marketing harness's Tailwind build and design tokens. This was the implementer's shortcut, not the owner's decision, and can be brought in line later.
- Bad: The page is English only; the marketing harness also has Japanese.
