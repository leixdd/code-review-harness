# report: write a review up as Markdown

**Its one job:** Turn a finished review into a report a person reads.

| | |
|---|---|
| Category | text |
| In | A `Review`. |
| Out | Markdown (`markdown`) and a one-sentence `headline`. |
| Model | None. Costs nothing. |
| Used by | `src/pipeline.rs` |

## How it works

- Findings come most serious first; the ones the check rejected are set apart under "Likely false positives".
- An exact fix is shown as the lines before and after in a `diff` block, or why it is not offered with one click; one line counts them (decision 0042).
- Everything that was not reviewed is listed with its reason.
- Only a complete review with no findings reads as clean; an incomplete one says "This is not a clean result."
- Text from a model or a repository is escaped so no viewer takes it for HTML.

## Files

| File | What |
|---|---|
| `mod.rs` | The tool's job, its `CATEGORY` and `NAME`, and what it exports. |
| `markdown.rs` | `headline`, `markdown`. |

## Limits

- Markdown only. Posting findings as comments on a pull request is not built.

Like every tool, it uses only the platform (`src/platform/`) and the shared pieces (`src/shared/`), and imports no other tool. See [the tool map](../../../docs/tools.md).
