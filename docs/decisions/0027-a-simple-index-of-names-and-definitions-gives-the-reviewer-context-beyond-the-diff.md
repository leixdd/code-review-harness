---
status: proposed
date: 2026-12-21
decision-makers: the owner (leixdd) decided on simple indexing first, without embeddings or a knowledge graph, measured with and without on the evaluation set; the implementer chose the rules, the matching, the budget and the cache (marked below)
---

# A simple index of names and definitions gives the reviewer context beyond the diff

## Context and Problem Statement

The reviewer sees only the changed lines, so it guesses about code it cannot see. On this repository's own pull requests it reported a dependency as unused (its use was in another batch), fields as missing (they are defined elsewhere) and a value as possibly null (its type says it is not). The owner asked on 2026-12-21 for "even simple indexing, whatever makes reviewing faster and better" (backlog B-02, issue #7): give the reviewer, and the second look, what a human reviewer would open beside the diff.

## Considered Options

- Keep reviewing the diff alone.
- Send whole files that the change touches.
- A semantic index (embeddings) or a knowledge graph of the code, searched per batch.
- A parser per language (tree-sitter) building an index of definitions and references.
- A simple index of names and definitions found by plain text rules per language, looked up per batch within a budget.

## Decision Outcome

Chosen option: **a simple index of names and definitions, found by plain text rules per language, measured with and without on the evaluation set.** The owner decided on simple indexing first: no embeddings, no knowledge graph, no new heavy dependency, and a measurement with and without it. Semantic search and a real parser come later, and only if the evaluation set shows the simple index is not enough.

What it is: two tools with no model. `index_repository` lists a repository's source files (Rust, TypeScript and JavaScript with JSX and TSX, Python) from a checkout at the head reviewed, a pull request's head commit on GitHub, or an evaluation case's `repo/` folder, and records where each name is defined and which files import which package. `read_context` chooses, for each batch, the unchanged code a reviewer would open, and the run redacts it like the diff and sends it in a marked block (`context.md`) that says it is data, not part of the change, and that a finding must still point at the diff. The second look is given the smaller context of its finding. A failure to index never fails a review; the review goes on without context and its record says why.

The following parts are **the implementer's choices, not yet reviewed by the owner**:

- **Line-based rules per language.** A definition is found by its first words on a line (`fn`, `struct`, `impl … for`, `function`, `class`, `interface`, `const name =` at the top level, `def`, `class`, a top-level assignment, methods inside classes), on a copy of the file with strings and comments blanked; its block ends where its braces match (or, for Python, where the indentation returns), capped at 200 lines. Imports are recorded by package. It misses what a parser would not (a regular expression literal holding a brace can mislead it; macros that define items are not seen), and it has no notion of scope or type.
- **Exactly one definition.** A name on an added line brings its definition only when exactly one definition in the repository matches it, or exactly one in the same file, or in the same folder; an ambiguous name brings nothing. A function brings its signature (with the doc comment above it), a type or constant its body (at most 40 lines). Names shorter than three characters and the languages' keywords are not looked up, and names in prose files are not. Wrong context is worse than none, so the rule prefers saying nothing.
- **The budget.** At most 8,000 characters of context per batch by default (`--context-chars`), 3,000 per finding for the second look. The definition the change is in comes first (whole up to 80 lines, else its start and the lines around the change), then definitions in the same file by distance, then the same folder, then elsewhere, then the files that import a dependency a manifest in the batch adds (at most 5). How many pieces were left out is said in the block and in the record.
- **The cache keyed by content id.** Each file's symbols are kept by its git blob id and the version of the indexing rules, without a path, in the server's `symbols` table (migration 1005) or in memory for the CLI and local checkouts. The same content has the same symbols in any repository, revision or path (each read gives them the path asked about), and a change to the rules is a new key, so a row is never stale and needs no re-indexing when a branch moves; a file is parsed once however many reviews see it. Limits per index: 5,000 files and 40 MB read; what they leave out is counted.

### Consequences

- Good: measured on the evaluation set on 2026-12-21 (Claude Code, Sonnet, one run each, `devtools/eval/baselines/2026-12-21-claude-cli-sonnet-context-{on,off}.md`): with context, 23 of 23 must-find problems found and 1 false alarm, no trap tripped; without, 22 of 23, 3 false alarms and the non-optional-return trap tripped. The swapped-arguments bug, which the diff alone cannot show, was found only with context; the second look confirmed it at 99.99%.
- Good: cheap. The index of this repository (about 110 source files, 1,700 definitions) takes well under a second, and the evaluation set's review input grew by about 4% with context on.
- Good: the same tools serve the CLI, the server, a pull request and the evaluation set, with fakes for every seam in the tests.
- Bad: text rules are approximate; a name defined twice in different folders gives nothing, and the callers of a changed function are not shown.
- Bad: a pull request's files are read from GitHub one request each the first time a content id is seen (a large repository costs many requests once), and a truncated tree from GitHub indexes only part of it (said in the record).
- Bad: one run of each mode is one sample; the difference of two false alarms and one bug is suggestive, not conclusive.

## More Information

`src/tools/index_repository/README.md`, `src/tools/read_context/README.md`, `src/shared/sources.rs`, `src/shared/symbols.rs`. Revisit when the evaluation set shows misses that need callers or types (a real parser per language), or meaning rather than names (semantic search); both are in backlog B-02's remainder.
