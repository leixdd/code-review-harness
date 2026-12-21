# tools: layer 2

One job each, one folder each. A tool uses only `platform/` and `shared/`; it imports no other tool, no configuration, no pipeline and no module. That is what makes them reusable: a new module or pipeline picks the ones it needs and wires them itself.

| Tool | Its one job | Calls the model |
|---|---|---|
| [`fetch_diff`](fetch_diff/README.md) | Get the diff from a git checkout. | no |
| [`split_diff`](split_diff/README.md) | Parse the diff, leave out what is not reviewed, batch the rest. | no |
| [`detect_stack`](detect_stack/README.md) | Say which stacks the change is built on. | no |
| [`scan_secrets`](scan_secrets/README.md) | Find and redact secrets on added lines. | no |
| [`review_changes`](review_changes/README.md) | Review one batch against the guidelines. | yes |
| [`check_finding`](check_finding/README.md) | Take a second look at one finding and label it. | yes |
| [`estimate`](estimate/README.md) | Say what a review will cost before it runs. | no |
| [`report`](report/README.md) | Write the review up as Markdown. | no |

`mod.rs` is the registry: `TOOLS` (every tool with its category and name) and `MODEL_TOOLS` (the ones with instruction files). A test checks that every folder here is listed and matches [docs/tools.md](../../docs/tools.md), which also explains how to add a tool.
