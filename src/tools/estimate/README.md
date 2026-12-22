# estimate: estimate what a review will cost before it runs

**Its one job:** Say what a review is expected to cost, and the most it could cost, before anything is paid for.

| | |
|---|---|
| Category | general |
| In | The characters of each batch's whole request, whether findings are checked, the prices per million tokens. |
| Out | `Estimate`: tokens and dollars for the review and the checks, `total_usd`, and `up_to_usd` (every request asked three times), `priced` (true on the API; set false by the run on a login with no per-call price, where the dollars are then 0 and mean nothing) and `no_price`, the sentence saying why. |
| Model | None. Costs nothing. |
| Used by | `src/pipeline.rs` |

## How it works

- Input tokens are the request's characters divided by 4; output and check figures are constants in `cost.rs`. When exact fixes are asked for (decision 0042) a review's reply is counted 23% longer; what the request grows by is in its characters.
- When the review has a ceiling, `Estimate.ceiling` (`CeilingEstimate`) says whether it would be reached, how many files would be reviewed and which would be left out. The run chooses the files with the same figures (`src/pipeline/budget.rs`), so they say the same; only a known vulnerability, which an estimate does not look up, can move a file.

## Files

| File | What |
|---|---|
| `mod.rs` | The tool's job, its `CATEGORY` and `NAME`, and what it exports. |
| `cost.rs` | `estimate`, `Estimate`, `CeilingEstimate`, the constants and where they came from. |

## Limits

- The constants come from one real run (2026-12-21). Recalibrate on stored reviews once there are some.
- A check is counted at 650 input tokens; one on a long new file, whose whole text is one hunk, used about 10,000 on Claude Code (decision 0041). The ceiling counts the hunk; the checks' figure here does not.
- The summary of a large change used 47,001 input tokens where 27,038 (and what the login adds) were estimated, in the one real call there is. Its 2,600 output tokens are what that call wrote; small changes get less.
- The number of findings per batch is an assumption (4), so the checks' share can be well off.

Like every tool, it uses only the platform (`src/platform/`) and the shared pieces (`src/shared/`), and imports no other tool. See [the tool map](../../../docs/tools.md).
