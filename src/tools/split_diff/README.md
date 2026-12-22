# split_diff: split a unified diff into reviewable batches

**Its one job:** Parse a diff into files and hunks with line numbers, leave out what should not be reviewed, and group the rest into batches a model can read with care.

| | |
|---|---|
| Category | code |
| In | Diff text; a budget in characters (default 24,000, about 6,000 tokens); the paths a repository's rules ignore (`shared::globs`, none by default). |
| Out | `Plan { batches, skipped }`: each batch is one review request; each skipped file has its reason and whether it was left out on purpose (`by_design`). |
| Model | None. Costs nothing. |
| Used by | `src/pipeline.rs` |

## How it works

- `parse` reads git's unified diff. Inside a hunk the header's line counts decide what is content, so a removed line starting with `-- ` is never taken for a file header. `parse_whole` also names the files that are not plain lines (a carriage return in a line, a symbolic link, a submodule), read in the same pass.
- Left out on purpose: binary files, deleted files, lock files, minified and generated files, vendored and build folders, and files that usually hold secrets (`.env`, `*.pem`, `id_rsa`).
- Also left out on purpose, first of all: a file whose path a rule of the repository ignores, with the pattern in its reason (decision 0034). The caller scans the whole diff for secrets and dependencies before planning.
- A file over the budget is split by hunk into parts, and a hunk over the budget (a long new file is one hunk) is cut by lines into numbered parts. Only a single line over the budget is skipped and marked `by_design: false`, which makes the review incomplete.

## Files

| File | What |
|---|---|
| `mod.rs` | The tool's job, its `CATEGORY` and `NAME`, and what it exports. |
| `parse.rs` | `parse`: diff text to `Vec<DiffFile>`; `parse_whole`: that and the files that are not plain lines. |
| `plan.rs` | `plan`, `Plan`, `DEFAULT_BATCH_CHARS`. The skip rule by path is `shared::sources::skip_reason`, shared with the context beyond the diff, so a file left out of the diff is never read as context either. |

## Limits

- The skip rules are a fixed list (`shared::sources::skip_reason`); a repository's ignored paths add to them, nothing takes from them.
- Paths with unusual quoting in `diff --git` lines are handled only in the common cases.

Like every tool, it uses only the platform (`src/platform/`) and the shared pieces (`src/shared/`), and imports no other tool. See [the tool map](../../../docs/tools.md).
