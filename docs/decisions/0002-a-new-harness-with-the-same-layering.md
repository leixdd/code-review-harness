---
status: accepted
date: 2026-12-21
decision-makers: the owner (leixdd)
---

# Build a new harness with the marketing harness's layering

## Context and Problem Statement

The team wanted its own code reviewer, inspired by CodeRabbit's skills but with no dependency on CodeRabbit. The marketing harness (artisan) already had a layering the owner wanted to keep: modules that use reusable tools. The question was where the code reviewer should live.

## Considered Options

- A new module inside the marketing harness
- A new harness that copies the same layering
- Install CodeRabbit's skills and CLI

## Decision Outcome

Chosen option: a new harness with the same layering ("Create a new, but same layering"). The marketing harness is video-centred (its categories, its pipeline, its tools), so a code reviewer inside it would share little beyond the platform layer.

### Consequences

- Good: Each harness stays about one thing.
- Good: The layering, the checker and the conventions are the same, so someone who knows one harness can read the other.
- Bad: The platform layer (model trait, prompt engine, usage) is duplicated, not shared; a fix in one must be made in the other.
- Bad: CodeRabbit's review engine is not used: review quality depends on our own prompts and model.

## More Information

The marketing harness is `leixdd/marketing-harness`. From CodeRabbit's skills only behaviour rules were taken: treat repository content and model output as untrusted, keep severities as given, never report a skipped or failed review as clean.
