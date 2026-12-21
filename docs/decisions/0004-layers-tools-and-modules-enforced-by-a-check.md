---
status: accepted
date: 2026-12-21
decision-makers: the owner (leixdd)
---

# Folder-based layers, reusable tools and sealed modules, enforced by a check

## Context and Problem Statement

The owner asked for a folder-based architecture: modules (such as the code reviewer) that have tools, with the tools reusable. Rules that are only written down drift.

## Considered Options

- Layers as folders with a script that fails on a forbidden import
- Conventions in documentation only
- Separate crates per layer

## Decision Outcome

Chosen option: layers as folders (platform, shared, tools with config, pipeline, modules, server shell), checked by `devtools/arch/check-deps.sh`. A tool imports no other tool; a module imports no other module; nothing imports a higher layer.

### Consequences

- Good: A tool can be reused by a new module or pipeline because it depends only on the two bottom layers.
- Good: A forbidden import fails the check and names the edge.
- Bad: Wiring lives in the pipeline and the shell, so adding a step means touching them.
- Bad: One crate, so the compiler does not enforce the layers; the script does.

## More Information

See `docs/architecture.md` and `devtools/arch/layers.txt`.
