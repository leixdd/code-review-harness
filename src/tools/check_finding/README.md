# check_finding: check a finding against the code it points at

**Its one job:** Take a second, sceptical look at one finding and label it.

| | |
|---|---|
| Category | code |
| In | A finding and the files that were reviewed. |
| Out | A `Check { verdict, confidence, reason }` set on the finding: `confirmed`, `unsure`, `rejected`, or `not_checked` when the check could not be made. |
| Model | The chat model, one call per finding, four at a time. Instructions in `prompts/`. |
| Used by | `src/pipeline.rs` |

## How it works

- The checker is shown the finding in words and only the hunk it points at.
- It only labels. A rejected finding is shown apart, never removed.
- Findings from `scan_secrets` are not checked.

## Files

| File | What |
|---|---|
| `mod.rs` | The tool's job, its `CATEGORY` and `NAME`, and what it exports. |
| `check.rs` | `request`, `check_all`, the reply parser. |
| `instructions.rs` | The tool's `Declaration`. |
| `prompts/` | `system.md`, `task.md` and their README. |

## Limits

- The same model reviews and checks, so the check is a second opinion, not an independent one.
- On the one real run it confirmed every finding; how often it rejects is not known yet.

Like every tool, it uses only the platform (`src/platform/`) and the shared pieces (`src/shared/`), and imports no other tool. See [the tool map](../../../docs/tools.md).
