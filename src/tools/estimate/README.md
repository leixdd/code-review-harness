# estimate: estimate what a review will cost before it runs

**Its one job:** Say what a review is expected to cost, and the most it could cost, before anything is paid for.

| | |
|---|---|
| Category | general |
| In | The characters of each batch's whole request, whether findings are checked, the prices per million tokens. |
| Out | `Estimate`: tokens and dollars for the review and the checks, `total_usd`, and `up_to_usd` (every request asked three times), and `no_price`, a sentence set by the run when the dollars do not apply (a login with no per-call price; they are then 0). |
| Model | None. Costs nothing. |
| Used by | `src/pipeline.rs` |

## How it works

- Input tokens are the request's characters divided by 4; output and check figures are constants in `cost.rs`.

## Files

| File | What |
|---|---|
| `mod.rs` | The tool's job, its `CATEGORY` and `NAME`, and what it exports. |
| `cost.rs` | `estimate`, `Estimate`, the constants and where they came from. |

## Limits

- The constants come from one real run (2026-12-21). Recalibrate on stored reviews once there are some.
- The number of findings per batch is an assumption (4), so the checks' share can be well off.

Like every tool, it uses only the platform (`src/platform/`) and the shared pieces (`src/shared/`), and imports no other tool. See [the tool map](../../../docs/tools.md).
