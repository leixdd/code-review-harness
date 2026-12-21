# src: the code, one folder per layer

The folders are the layers, lowest first. A folder may use the ones above it in this table, never the ones below.

| Layer | Folder | What it holds | README |
|---|---|---|---|
| 0 | `platform/` | The model trait, the prompt engine, usage and cost. Knows nothing about code review. | [platform](platform/README.md) |
| 1 | `shared/` | Plain data every layer uses, and running git. | [shared](shared/README.md) |
| 2 | `tools/` | One job each, reusable, never importing each other. | [tools](tools/README.md) |
| 2 | `config/` | The review guidelines and the run's instructions, built on the tools. | [config](config/README.md) |
| 3 | `pipeline.rs` | One review: the tools put together in order. | below |
| 4-6 | `server/` | The shell: what modules stand on, switching them on, the router, migrations, pages. | [server](server/README.md) |
| 5 | `modules/` | The features people use, one folder each. | [modules](modules/README.md) |

Also here: `lib.rs` (the crate), `main.rs` (the `reviewer` CLI) and `bin/server.rs` (`reviewer-server`).

## pipeline.rs

The only place that knows the order of the tools. `run` does a whole review; `estimate` and `show_prompt` do the first two stages and stop without calling a model; `run_with` takes the model as an argument so tests can use a fake one.

1. **Fetching:** `fetch_diff`, or the pasted text.
2. **Splitting:** `split_diff::parse`, `scan_secrets`, `detect_stack`, `config::guidelines::resolve`, `split_diff::plan`.
3. **Reviewing:** `review_changes` per batch, three at a time.
4. **Checking:** `check_finding` per finding, four at a time.
5. **Reporting:** the `Review` is put together with its status.

It returns `RunResult { review, usage, prompts }`, or `RunFailure` with what was used up to the failure.

The rules and how they are checked: [docs/architecture.md](../docs/architecture.md).
