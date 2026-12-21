---
status: accepted
date: 2026-12-21
decision-makers: the implementer (Claude) proposed it; the owner (leixdd) confirmed it on 2026-12-21
---

# Keep what the models are told in Markdown files next to their owner

## Context and Problem Statement

The wording given to the model decides the quality of a review and will be edited often, by people who are not changing code.

## Considered Options

- Strings in the code
- One central prompts folder
- Markdown files in the folder of the tool that uses them, compiled in as the fallback

## Decision Outcome

Chosen option: files with their owner (`src/tools/<tool>/prompts/`, `src/config/guidelines/`), read at the start of every review. Only the reply formats stay in code, because the parsers depend on them.

### Consequences

- Good: An edit applies to the next review without a rebuild or restart.
- Good: A broken file falls back to the built-in text for that file and the review records the problem; each review records a fingerprint of the instructions it used.
- Bad: What is sent is the file's text, so an editor that rewrites Markdown can change the prompt.

## More Information

Same approach as the marketing harness.
