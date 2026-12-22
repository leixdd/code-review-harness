# check_fix: decide whether an exact fix may be offered

**Its one job:** Say of a replacement a model proposed for a finding's lines, or a person edited, whether it may be posted as a block the author applies with one click, or why not (decision 0042).

| | |
|---|---|
| Category | code |
| In | `check`: the proposal (first and last line, the new text), the finding's file and line, the files as reviewed (redacted), what `unfit_files` said of the file, and a function that says whether lines hold a secret (the pipeline hands in `scan_secrets`). `check_text`: the path, the lines now and the new ones, for a text a person edited. |
| Out | An `ExactFix` (the lines before, from the diff, and after), or a `FixDropped`. |
| Model | None. Costs nothing. |
| Used by | `src/pipeline/exact_fixes.rs` |

## How it works

All must hold, else the fix is dropped and its finding keeps it in words:

- **The file** (`paths.rs`): not one that decides what runs or who may do what (`.github/` and the like, `CODEOWNERS`, other CI systems' files, hooks, editor and agent settings, `.reviewer/`), not one that names packages to install, not a lock, generated, minified or vendored file (by path or by its own mark), not a link, and no Windows line endings (`unfit_files` reads the raw diff: a block would write bare line feeds).
- **The lines:** all on the new side of one hunk, the finding's line among them, at most 20 replaced and 20 in their place, 2,000 characters.
- **The text:** differs; holds no `REDACTED`, and no line it replaces does; no secret; no control, format, bidirectional or filler character and no space but the space and the tab; no placeholder, "...", copied diff mark, fence around the code, or comment standing for code; no web address whose host the lines do not have already, and no `curl` or `wget` they do not have.

The original lines are never the proposal's own.

## Files

| File | What |
|---|---|
| `mod.rs` | The tool's job, its `CATEGORY` and `NAME`, and what it exports. |
| `check.rs` | `check`, `check_text`, `unfit_files`, the limits. |
| `paths.rs` | The files kept to words. |

## Limits

- It cannot tell whether a fix is right, or that a plain line does harm (`if (true)`). The second look at the finding, and the person who presses the button, stand there.
- The lists of files are ours: a build step with an unusual name is not known to be one.

Like every tool, it uses only the platform (`src/platform/`) and the shared pieces (`src/shared/`), and imports no other tool. See [the tool map](../../../docs/tools.md).
