# read_context: read the unchanged code a batch of changes needs

**Its one job:** Choose the unchanged code a reviewer would open beside a batch of the diff, from the repository's index and its files, within a budget (backlog B-02, decision 0027).

| | |
|---|---|
| Category | code |
| In | A batch (`&[DiffFile]`), the repository's `Index` (`shared::symbols`, built by `index_repository`), its files (`&dyn SourceFiles`), a budget in characters (`DEFAULT_BUDGET_CHARS`, 8,000). `for_finding`: the files sent for review, a finding's file and line, and `FINDING_BUDGET_CHARS` (3,000). |
| Out | `Context { text, pieces, left_out }`: each `Piece` (path, first and last line, why, its lines) and the rendered text. `Context::redact` runs a redaction over every line and renders again: the pipeline passes `scan_secrets::redact_lines`, so the context is redacted like the diff before any model sees it. |
| Model | None. Reads only the files its pieces come from. |
| Used by | `src/pipeline.rs`: `context` per batch before reviewing; `for_finding` per finding before the second look. |

## What it chooses

For each hunk of the batch:

1. **The definition the change is in** (`Index::enclosing` of the first added line), unless the hunk already shows all of it: whole when it is shorter than 80 lines, else its signature and the 10 lines either side of the hunk.
2. **The definitions of the names the added lines use** (names only in source files; words of at least 3 characters, not a keyword of the three languages, outside quoted strings and line comments, `//` in Rust and JavaScript and `#` in Python, where `//` is division; only in Rust is a `'` after a letter a lifetime; not defined in the hunk itself; each name looked up once per file, since which definition it finds depends on the file): taken only when **exactly one** definition in the index matches, or, when several do, exactly one in the same file, else exactly one in the same folder; an ambiguous name brings nothing, and a module's declaration is never taken. A definition whose first line the batch already shows is not repeated. A type, interface, enum, trait, constant or top-level variable brings its body (at most 40 lines); a function or method its signature.
3. **For a dependency a manifest in the batch adds** (`package.json`, `Cargo.toml`, `requirements*.txt`, `pyproject.toml`; read from the added lines, with the section the hunk shows when it shows one; where it shows none, only a value that can only be a version counts, not a URL or a script; a `[dependencies.<name>]` table's keys are its settings; in `pyproject.toml` only entries of a dependencies array), the files that import it (`Index::importers`, under the name code imports it by: `serde-json` as `serde_json`, `PyYAML` as `pyyaml` or `yaml`), at most 5, each as its import line.

A definition comes with the doc comment, attributes or decorators just above it (at most 12 lines). `for_finding` does the same for one finding: the definition its line is in, and the names on its line and the 3 lines either side; only the finding's hunk counts as shown.

## How it is shown

Overlapping or adjacent pieces of a file are merged; files the diff would leave out (`shared::sources::skip_reason`: secrets, lock files, vendored code) are never read. The pieces are ranked (the enclosing definition first, then definitions in the same file by distance from the change, then the same folder, then elsewhere, then importers) and kept in that order while they fit the budget; a piece too long for what is left is cut to its first lines (at least 3) and says so, and the rest are counted in `left_out`. When nothing fits, there is no block (a note alone that context was left out gives the model nothing to use). The text put in the models' blocks has `<context>` and `</context>` neutralised (`shared::types::neutralise_tag`), so repository text cannot close the block. The kept pieces are shown ordered by file, then line:

```text
### src/payments/ledger.ts (context, not part of the change)
The signature of the function `transferFunds`, used on a changed line (src/payments/refund.ts:2).
     15 | export async function transferFunds(amountCents: number, toAccountId: string, fromAccountId: string): Promise<Transfer> {

(2 more pieces of context were left out to stay within the size budget.)
```

The model tools put this text in their `context.md` block; with no pieces there is no block, and the requests are exactly as without context.
