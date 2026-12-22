# tools: layer 2

One job each, one folder each. A tool uses only `platform/` and `shared/`; it imports no other tool, no configuration, no pipeline and no module. That is what makes them reusable: a new module or pipeline picks the ones it needs and wires them itself.

| Tool | Its one job | Calls the model |
|---|---|---|
| [`fetch_diff`](fetch_diff/README.md) | Get the diff from a git checkout. | no |
| [`split_diff`](split_diff/README.md) | Parse the diff, leave out what is not reviewed, batch the rest. | no |
| [`detect_stack`](detect_stack/README.md) | Say which stacks the change is built on. | no |
| [`scan_secrets`](scan_secrets/README.md) | Redact secrets on every line, and report the added ones. | no |
| [`scan_dependencies`](scan_dependencies/README.md) | Report known vulnerabilities (OSV.dev, CISA KEV) in the packages a change adds. | no |
| [`index_repository`](index_repository/README.md) | Index a repository's names and definitions by plain line rules. | no |
| [`read_context`](read_context/README.md) | Choose the unchanged code a batch (or a finding) needs, within a budget. | no |
| [`review_changes`](review_changes/README.md) | Review one batch against the guidelines. | yes |
| [`check_finding`](check_finding/README.md) | Take a second look at one finding and label it. | yes |
| [`estimate`](estimate/README.md) | Say what a review will cost before it runs. | no |
| [`report`](report/README.md) | Write the review up as Markdown. | no |
| [`list_pull_requests`](list_pull_requests/README.md) | List a repository's open pull requests, newest first, drafts marked. | no |
| [`fetch_pull_request`](fetch_pull_request/README.md) | Fetch a pull request's diff, and the repository's guidelines at its base. | no |
| [`post_review`](post_review/README.md) | Draft a review as one pull request review and post it; it only comments. | no |
| [`score_review`](score_review/README.md) | Score a review of an evaluation case: caught, missed, invented; a run's totals and summary; the calibration points of its findings. | no |
| [`match_findings`](match_findings/README.md) | Say which findings of a follow-up review an earlier review of the pull request already reported, and which earlier lines the new commits changed. | no |
| [`summarize_changes`](summarize_changes/README.md) | Say what a change does, in a few sentences and a line per file. | yes, once |
| [`answer_reply`](answer_reply/README.md) | Answer a reply to a posted finding, withdraw the finding, or say nothing. | yes, once per reply (and the decision model once for a withdrawal) |
| [`match_learnings`](match_learnings/README.md) | Say which findings are the same kind as one the repository's team dismissed. | yes, the decision model |
| [`calibrate_checks`](calibrate_checks/README.md) | Say what a pair of decision lines does to labelled findings, and which pair to use. | no |

`mod.rs` is the registry: `TOOLS` (every tool with its category and name) and `MODEL_TOOLS` (the ones with instruction files). A test checks that every folder here is listed and matches [docs/tools.md](../../docs/tools.md), which also explains how to add a tool.
