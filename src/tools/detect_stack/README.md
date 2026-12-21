# detect_stack: detect the stacks a change is built on

**Its one job:** Say which stacks a review concerns, so the right default guidelines are used.

| | |
|---|---|
| Category | code |
| In | The paths the diff touches and, when there is a checkout, the text of its manifests (the caller reads them). |
| Out | `Vec<Stack>`: any of JavaScript/TypeScript, React, Next.js, Rust, Python. |
| Model | None. Costs nothing. |
| Used by | `src/pipeline.rs` |

## How it works

- `package.json` dependencies decide first: `next` means Next.js, `react` means React.
- Next.js implies React, and React implies JavaScript/TypeScript: each adds its guidelines to the ones below it.
- Without manifests (a pasted diff) file extensions and names decide (`.tsx`, `next.config.*`, `.rs`, `.py`).

## Files

| File | What |
|---|---|
| `mod.rs` | The tool's job, its `CATEGORY` and `NAME`, and what it exports. |
| `detect.rs` | `detect`, `Manifests`. |

## Limits

- Five stacks only. Adding one is a `Stack` variant, its detection here, and its guidelines file in `src/config/guidelines/`.
- It reads no file itself and never runs anything from the repository.

Like every tool, it uses only the platform (`src/platform/`) and the shared pieces (`src/shared/`), and imports no other tool. See [the tool map](../../../docs/tools.md).
