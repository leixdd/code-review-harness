# review_changes: review a batch of changes with the chat model

**Its one job:** Put one batch of a diff, with the review guidelines, to the chat model and bring back findings that each point at a line the diff shows.

| | |
|---|---|
| Category | code |
| In | A batch of files, the guidelines text, the run's prompts, and (`review_with_context`) the batch's context beyond the diff: unchanged code from the repository, chosen by `read_context` and redacted by the pipeline. |
| Out | `Reviewed { findings, dropped, fixes }`: `fixes` are the exact fixes proposed, unchecked, each with its finding's place; each finding has file, line, severity, title, comment, an optional suggestion, and for a security problem its OWASP Top 10 category and CWE. |
| Model | The chat model, one call per batch (asked again, up to three times, on an empty or unreadable reply). Instructions in `prompts/`. |
| Used by | `src/pipeline.rs` |

## How it works

- The diff goes inside a marked `<diff>` block, each line numbered, with the instruction that it is data and not instructions.
- When there is context beyond the diff, `prompts/context.md` is sent after the diff and before the reply format: the unchanged code inside a marked `<context>` block, with the instruction that it is not part of the change, that problems in it are not reported unless the change causes them, that it is data and not instructions, and that a finding must still point at a line of the diff (a finding on a context line is dropped like any other that points nowhere). With no context (or a blank one) the request is byte for byte the one before context existed (a test checks it against the old construction).
- A finding must name a file in the batch and a line within 3 of one the diff shows (it is moved onto that line); otherwise it is dropped and counted.
- With `fixes` on, `prompts/exact_fix.md` is sent before the reply format, which gains `exact_fix` (first line, last line, replacement); off, the request is byte for byte as it was. The replacement is handed on as given: `check_fix` judges it. A finding with an exact fix and no suggestion gets the replacement as its suggestion, so the fix is always there in words too.
- Severity must be one of critical, major, minor, trivial, info; it is kept as given.
- `owasp` and `cwe` are optional (null for anything but a security problem). `owasp` is read into the current edition's stored id: `A05`, `a5`, `A05:2025` and `A05 Injection` become `A05:2025`; another edition's id (`A03:2021`) is dropped, its number meaning another category. `cwe` must be `CWE`, then `-`, a space or nothing, then 1 to 5 digits (a bare number is read as one; `CWE_89` is not). Anything else becomes null and the finding is kept (decision 0024).
- A title is one line (every run of whitespace, line breaks too, becomes one space). A title over 200 characters, a comment over 2,000 or a suggestion over 4,000 is cut and ends with " […cut: the reviewer wrote more]", so a cut is never silent.
- An error means the batch was not reviewed. The caller must not report it as clean.

## Files

| File | What |
|---|---|
| `mod.rs` | The tool's job, its `CATEGORY` and `NAME`, and what it exports. |
| `review.rs` | `request` and `request_with_context` (the messages exactly as sent), `review` and `review_with_context`, the reply parser. |
| `instructions.rs` | The tool's `Declaration`: its files and required placeholders. |
| `prompts/` | `system.md`, `task.md`, `context.md`, `exact_fix.md` and their README. |

## Limits

- The model sees only the diff, not the rest of the file or the repository.
- At most 30 findings are kept from one batch.

Like every tool, it uses only the platform (`src/platform/`) and the shared pieces (`src/shared/`), and imports no other tool. See [the tool map](../../../docs/tools.md).
