# check_finding: check a finding against the code it points at

**Its one job:** Take a second, sceptical look at one finding and label it.

| | |
|---|---|
| Category | code |
| In | A finding, the files that were reviewed, which model checks (`CheckWith`, chosen by the pipeline), and (`check_all_beside`) each finding's exact fix (`Fixes`) and context beyond the diff by its id (`Contexts`: the definition its line is in and the definitions used near it, chosen by `read_context::for_finding` and redacted by the pipeline). |
| Out | A `Check { verdict, confidence, reason, probability, by }` set on the finding: `confirmed`, `unsure`, `rejected`, or `not_checked` when the check could not be made. |
| Model | The decision model (`Classifier`, one yes/no call per finding, up to 2 attempts) or the chat model (`ChatModel`, one call per finding, up to 3 attempts); four findings at a time either way. Instructions in `prompts/`. |
| Used by | `src/pipeline.rs` |

## How it works

- Either model is shown the finding in words and only the hunk it points at, inside marked blocks, with the sentence that they are data, not instructions. When the finding has context beyond the diff, `prompts/context.md` follows: after the diff and before the reply format for the chat model, at the end of what the decision model is shown (`decision_request_beside`). Without it, both requests are byte for byte the ones before context existed.
- **Decision model** (`decide.rs`, `by: decision`, a `CheckedBy`): one `noul` question (`prompts/question.md`) about what `prompts/shown.md` shows. It answers with `p`, the chance that the finding is a real problem, kept as `probability`. The verdict is `confirmed` when `p` is at or above `Confirmed at`, `rejected` when at or below `Rejected at`, else `unsure` (**where the lines come from**, in this order: the flags (`--confirm-at`, `--reject-at`) or else the environment (`REVIEWER_CONFIRM_AT`, `REVIEWER_REJECT_AT`), the decision model's profile saved on the server's Calibration page, then `prompts/settings.md`, the default at 70% and 30%; the pipeline hands the first two over as values through `check_all_with` and `with_lines`, and records which it used; decision 0026). With `Reasoning when unsure: on` the call asks the endpoint to think only when its answer is in the band (`thinking: auto`, threshold 70%), and its reasoning text becomes the check's `reason`; without reasoning text the reason is built from the numbers ("The decision model put the chance that this is a real problem at 91%, above the 70% line."). `confidence` is left empty: the probability is shown instead ("91% likely real · decision model"). A call that fails, or a reply that is not exactly two probabilities each from 0 to 1, is asked once more; then the check is `not_checked`. Each call is counted in a `ClassifierUsage` (input tokens billed; the thinking's output tokens counted, not billed).
- **Chat model** (`check.rs`, `by: chat`): the chat model gives a verdict, its confidence and its reason in its own words.
- An exact fix proposed with the finding and let through by `check_fix` is shown too (`prompts/fix.md`), after the context, as data. The question stays the one about the finding, and so do the lines: nothing here judges whether the fix itself is right (decision 0042).
- It only labels. A rejected finding is shown apart, never removed.
- When the subscription's limit is reached, the check is `not_checked` with that reason, and is not asked again.
- Findings from `scan_secrets` are not checked.

## Files

| File | What |
|---|---|
| `mod.rs` | The tool's job, its `CATEGORY` and `NAME`, and what it exports. |
| `check.rs` | `CheckWith`, `CheckUsage`, `check_all` (both models, four at a time), the chat check: `request` and the reply parser. |
| `decide.rs` | The decision check: `decision_request`, `verdict`, `numeric_reason`, two attempts. |
| `settings.rs` | Reads `prompts/settings.md` (`DecisionSettings`); the prompt engine uses it to refuse a broken file. `with_lines` puts two lines given as values (a flag's, a profile's) in place of the file's; the reasoning band stays the file's; `lines_problem` is the one check of a pair of lines. |
| `instructions.rs` | The tool's `Declaration`. |
| `prompts/` | `system.md`, `task.md` (chat), `question.md`, `shown.md`, `settings.md` (decision), `context.md`, `fix.md` (both) and their README. |

## Limits

- The default lines are not calibrated; set them per decision model on the Calibration page (or with the flags) from an evaluation run's points (`calibrate_checks`). On the first real calls (2026-12-21) the decision model put every planted bug at 99.8% or more and rejected two plainly wrong findings at 0.02% and 0.00%, but confirmed (97%) a subtly wrong one ("returns NaN for an empty list", when the loop throws first) that the chat check rejected. With thinking forced, the same case came down to 72%: still over the line.
- With the chat model, the same model reviews and checks, so the check is a second opinion, not an independent one.

Like every tool, it uses only the platform (`src/platform/`) and the shared pieces (`src/shared/`), and imports no other tool. See [the tool map](../../../docs/tools.md).
