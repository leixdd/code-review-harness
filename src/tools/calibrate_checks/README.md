# calibrate_checks: calibrate the decision model's lines on labelled findings

**Its one job:** Say what a pair of lines (confirm at, reject at) does to the findings of an evaluation run whose truth is known, and which pair to use.

| | |
|---|---|
| Category | general |
| In | The points of a run (`Point`, `shared::types::CalibrationPoint`): a finding (case, id, file, line, severity, title), the chance the decision model gave that it is real, and its `Label`: `real` (it matched a `must_find`), `false` (it matched a `must_not_find`, or its case counts it as a false alarm) or `unlabelled`. `score_review::points` writes them into `eval.json`; a person may relabel one on the Calibration page. |
| Out | `calibrate` → `Calibration { counts, curve, recommendation }`; `outcome(points, confirm_at, reject_at)` → `Outcome` (confirmed, unsure and rejected for each label); `sentence(outcome)` in plain words; `summary` for the command line. |
| Model | None. No file, no network. Costs nothing. |
| Used by | the CLI (`reviewer --calibrate`, the end of `--eval`), the code reviewer module (`/api/calibration`) |

## How it works

- A point is **confirmed** by a confirm line `c` when its chance `p >= c`, **rejected** by a reject line `r` when `p <= r`, unsure between: the comparisons `check_finding` makes, so what this tool says a pair does is what a review with that pair does.
- **The curve**: 101 steps, one per whole percent from 0 to 100. Each says how many real, false and unlabelled points a confirm line there confirms (at or above) and a reject line there rejects (at or below). A page reads any pair of whole-percent lines from it without asking again: unsure is the label's count minus the two.
- **The recommendation** (the implementer's rule, decision 0026, not yet reviewed by the owner):
  - Confirm: the lowest whole percent at which no false point is confirmed. If that leaves fewer than half the real points confirmed, the highest line that keeps 90% of them, saying how many false ones it still confirms. With no false point at all, the highest line that keeps every real point confirmed.
  - Reject: the highest whole percent at which no real point is rejected, never above the confirm line minus 5 points.
  - With fewer than 5 false points (`THIN_BELOW`) the reason says plainly that the evidence is thin. No points: no recommendation.
- **The sentence**: "All 21 real findings stay confirmed; the 1 false alarm becomes unsure. Of the 30 not labelled, 22 confirmed, 3 unsure and 5 rejected." The page builds the same sentence from the curve as the sliders move.

## Files

| File | What |
|---|---|
| `mod.rs` | The tool's job, its `CATEGORY` and `NAME`, and what it exports. |
| `calibrate.rs` | `calibrate`, `outcome`, `sentence`, `summary`, the types, the recommendation rule and the tests (ties on a line, no points, all real, all false, a false alarm at 100%, a real finding at 0%). |

## Limits

- The recommendation only separates what the points separate. A wrong finding the decision model puts at 97% next to right ones at 99% needs more context (backlog B-02) or a better question, not a line.
- Unlabelled points do not move the recommendation; they are counted so a person sees what a line would do to them, and can label them.

Like every tool, it uses only the platform (`src/platform/`) and the shared pieces (`src/shared/`), and imports no other tool. See [the tool map](../../../docs/tools.md).
