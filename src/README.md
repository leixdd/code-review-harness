# src: the code, one folder per layer

The folders are the layers, lowest first. A folder may use the ones above it in this table, never the ones below.

| Layer | Folder | What it holds | README |
|---|---|---|---|
| 0 | `platform/` | The model trait, the prompt engine, usage and cost. Knows nothing about code review. | [platform](platform/README.md) |
| 1 | `shared/` | Plain data every layer uses, and running git. | [shared](shared/README.md) |
| 2 | `tools/` | One job each, reusable, never importing each other. | [tools](tools/README.md) |
| 2 | `config/` | The review guidelines and the run's instructions, built on the tools. | [config](config/README.md) |
| 3 | `pipeline.rs`, `pipeline/` | One review: the tools put together in order; the evaluation set run through it. | below |
| 4-6 | `server/` | The shell: what modules stand on, switching them on, the router, migrations, pages. | [server](server/README.md) |
| 5 | `modules/` | The features people use, one folder each. | [modules](modules/README.md) |

Also here: `lib.rs` (the crate), `main.rs` (the `reviewer` CLI) and `bin/server.rs` (`reviewer-server`).

## pipeline.rs

The only place that knows the order of the tools. `run` does a whole review of a `Source` (a checkout, a pasted diff, or a GitHub pull request); `estimate` and `show_prompt` do the first two stages and stop without calling a model; `run_with` takes the model, `run_with_host` the model and the git host, and `run_with_sources` also the sources of known vulnerabilities, as arguments so tests can use fakes. `draft` and `post` (`post_with` with a host) put a finished pull request review into words and post it; `run` never posts.

1. **Fetching:** `fetch_diff`, the pasted text, or `fetch_pull_request`.
2. **Splitting:** `split_diff::parse`, `scan_secrets`, `scan_dependencies::extract`, `detect_stack`, `config::guidelines::resolve`, `split_diff::plan`. Then, before reviewing, in the stage `dependencies` (reported only when it runs), `scan_dependencies::scan` looks the packages the change adds up in the sources of known vulnerabilities (no model; its time is `usage.stages["dependencies"]`; a source not reached lists the dependency file as not checked).
3. **Reviewing:** `review_changes` per batch, three at a time.
4. **Checking:** `check_finding` per finding, four at a time.
5. **Reporting:** the `Review` is put together with its status: `incomplete` when anything that should have been looked at was not (a batch, a source of known vulnerabilities), even if no batch was sent.

It returns `RunResult { review, usage, prompts, pull }` (`pull`: the pull request and the commit reviewed, when it was one), or `RunFailure` with what was used up to the failure.

The rules and how they are checked: [docs/architecture.md](../docs/architecture.md).

## pipeline/evaluate.rs

The evaluation set (`devtools/eval/`, decision 0022). `evaluate` loads the cases (`load_cases`: each folder's `change.diff` and `expect.json`, an error naming a bad case), reviews each as a `Source::Diff` through `run_with` (the same path as a real review, checks on), at most three cases at once, watches every request for a case's `never_sent` text, and scores each review with the `score_review` tool. It returns an `EvalReport` (each case's score, findings, tokens, cost and time, and the totals). `evaluate_with` takes the model, for tests. `rescore` scores a stored run's findings again with the current `expect.json`, calling no model. Both put the run's calibration points in the report (`EvalReport.points`: each finding the decision model checked, with its chance and its label, from `score_review::points`) and the decision model's name; `points_of` gives a stored run's points, scoring an older run again to make them.
