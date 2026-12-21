# fetch_diff: fetch a diff from a git checkout

**Its one job:** Turn "this checkout, against this base" into unified diff text.

| | |
|---|---|
| Category | code |
| In | A checkout's path, a base branch or commit, and optionally a head. |
| Out | `Fetched { diff, scope }`: the diff text and what was compared, in words (`main...feature in shop`). |
| Model | None. Costs nothing. |
| Used by | `src/pipeline.rs` |

## How it works

- With a head it compares `base...head`: what the head added since it left the base.
- Without a head it compares the working tree with the point it left the base, so uncommitted edits to tracked files are included and untracked files are not.
- git runs with `--no-ext-diff --no-textconv`, so the repository's own configuration cannot start a program.
- A base or head is checked with `shared::git::check_revision` first, so it can never be read as a git option.
- When git fails because a base or head does not exist, the error is a sentence naming it: `"nope" is not a branch, tag or commit in this checkout.` Other failures keep git's words.

## Files

| File | What |
|---|---|
| `mod.rs` | The tool's job, its `CATEGORY` and `NAME`, and what it exports. |
| `diff.rs` | `fetch`, `Fetched`, `MAX_DIFF_BYTES`, and the tests (which make a real temporary repository). |

## Limits

- A diff over 4 MB is refused.
- It does not clone or fetch from a remote: the checkout must already be on disk.

Like every tool, it uses only the platform (`src/platform/`) and the shared pieces (`src/shared/`), and imports no other tool. See [the tool map](../../../docs/tools.md).
