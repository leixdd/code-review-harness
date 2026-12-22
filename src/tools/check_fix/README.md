# check_fix: decide whether an exact fix may be offered

**Its one job:** Say of a replacement a model proposed for a finding's lines, or a person edited, whether it may be posted as a block the author applies with one click, or why not (decision 0042).

| | |
|---|---|
| Category | code |
| In | `check`: the proposal (first and last line, the new text), the finding's file and line, the files as reviewed (redacted), whether the file is plain lines (`split_diff` says so), and a function that says whether lines hold a secret (the pipeline hands in `scan_secrets`). `check_text`: the path, the lines now and the new ones, for a text a person edited. |
| Out | An `ExactFix` (the lines before, from the diff, and after), or a `FixDropped`. |
| Model | None. Costs nothing. |
| Used by | `src/pipeline/exact_fixes.rs` |

## How it works

All must hold, else the fix is dropped and its finding keeps it in words:

- **The file** (`paths.rs`): not one that decides what runs, who may do what, or what a tool is told: pipelines, owners, hooks, task runners and build scripts (`Makefile`, `Taskfile.yml`, `build.rs`, `vite.config.ts`), container files, set-up scripts (`install.sh`), infrastructure (`.tf`), shell, git, editor and agent settings. Not one that names packages to install or where they come from (`requirements/*.txt` included). Not a lock, generated, minified or vendored file (by path or by its own mark). **When a path does not say what a file is for, it is kept to words:** anything in a folder or with a name that starts with a dot, and any file without an extension. Case never matters. And only a file of plain lines: no Windows line endings, which a block would turn into bare line feeds in the middle of the file, no symbolic link and no submodule (`split_diff::parse_whole` says which, from the diff).
- **The lines:** all on the new side of one hunk, the finding's line among them, at most 20 replaced and 20 in their place, 2,000 characters.
- **The text:** differs; holds no `REDACTED`, and no line it replaces does; no secret; no character a reader does not see (`shared/unseen.rs`, the same list that prose is cleared of: controls, format, bidirectional and filler characters, and every space but the space and the tab); no placeholder, "...", copied diff mark, fence around the code, or comment standing for code; no address (`address.rs`, below) and no `curl`, `wget` or the like that the lines do not have already.

The original lines are never the proposal's own.

**What counts as an address**, in any letter case: what follows `://` or `:\\`, and `http:` and the like with fewer slashes; what follows `//` at the start of a string, and `//name.tld/` anywhere; a name that starts with `www.`; an IP address; `user@host:` and `user@name.com`; and a dotted name followed by `/` or a port, or with a well-known last part (`evil.com`), **only where text stands as text**: inside a string on its line, anywhere on a line whose strings cannot be told for sure (a raw string, a quote left open), or in a file whose words need no quotes (shell, YAML, Markdown, HTML and the like). So `user.name`, `a.b/c` and `total.count/page.size` in code are not addresses, and `"evil.example/x"` is. A string that only looks like one (`"lodash.debounce/fp"`, a new Kubernetes label) loses its button, never its words.

## Files

| File | What |
|---|---|
| `mod.rs` | The tool's job, its `CATEGORY` and `NAME`, and what it exports. |
| `check.rs` | `check`, `check_text`, the limits. |
| `address.rs` | Which hosts a line names, and whether a fix brings one in. |
| `paths.rs` | The files kept to words. |

## Limits

- It cannot tell whether a fix is right, or that a plain line does harm (`if (true)`). The second look at the finding, and the person who presses the button, stand there.
- The lists of files are ours: a script a pipeline runs, under a name and an extension like any other (`scripts/report.sh`), is not known to be one.
- An address put together from pieces (`"ev" + "il.com"`), written as escapes, or standing bare in a string that began on an earlier line is not seen.

Like every tool, it uses only the platform (`src/platform/`) and the shared pieces (`src/shared/`), and imports no other tool. See [the tool map](../../../docs/tools.md).
