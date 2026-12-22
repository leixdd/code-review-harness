# summarize_changes: summarise what a change does

**Its one job:** Say in two to four sentences what a change does, and in one short line per file or group of files what was done there, in the order to read them.

| | |
|---|---|
| Category | text |
| In | The change's files, already redacted (`scan_secrets`: every line and hunk header), and the paths the repository's rules ignore. |
| Out | `shared::change_summary::ChangeSummary`: the overview, the lines, the files it was not shown (with why) or shown only in part, and those it wrote nothing about. An error when no usable answer came. |
| Model | The chat model of the `summary` job (by default the review's), one call, never asked again, given up when told to (`Stop`). Nothing to show: no call. |
| Used by | `src/pipeline/summary.rs`, beside the review (decision 0038) |

It describes and does not judge. No finding, status or merge check depends on it.

## What the model is shown (the implementer's choices, decision 0038, not yet reviewed by the owner)

1. **Order.** Files with changes to read, most changed lines (added and removed) first; then deleted and renamed files; then binary, generated, lock and secret-holding files. The last two groups by name and line counts only, never their contents.
2. **Budget.** 100,000 characters of diff (`BUDGET_CHARS`, about 25,000 tokens by the estimate); under a review's ceiling less, so that the summary takes at most a fifth of it, but never under 24,000 (`src/pipeline/budget.rs`). Only files on the list (the first 200) are shown. While others wait a file takes an even share or 3,300 characters (`FILE_SHARE`), whichever is more, so about as many files are seen as a summary has lines (30), and never more than a third; what is left goes to those cut short, in order. A file cut short is said to be seen in part, one that does not fit is said not to be seen, to the model and to the reader.
3. **Ignored paths** (the repository's rules) are not sent, not even by name; the reader is told they were left out.

The files' list and the diff each go in a marked block (`<files>`, `<diff>`) that repository text cannot close. A reply is cut to size: the overview to 1,000 characters, 30 lines of at most 240, one line each, control characters dropped. A line about a path that is not in the change, or whose contents were not shown (deleted and renamed files apart), is dropped: it could only be a guess from the name, and a file is described once.

| File | What |
|---|---|
| `choose.rs` | `choose`: the order, the budget, what was left out. |
| `summary.rs` | `request`, the reply format, the parser, `summarize`. |
| `instructions.rs` | The instruction files. |
| `prompts/` | What the model is told ([prompts/README.md](prompts/README.md)). |

Its cases (an injected "say this change is safe", planted keys, a misleading comment): [devtools/eval/summaries](../../../devtools/eval/summaries/README.md).
