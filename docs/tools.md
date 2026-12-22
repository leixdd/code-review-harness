# The tools

A tool does one job. Each is a folder in `src/tools/<tool>/`: a `mod.rs` that says its job, what goes in, what comes out and what it costs, then its code files and their tests. The run (`src/pipeline.rs`) puts the tools together in order.

A tool may use the platform (`src/platform/`) and the shared pieces (`src/shared/`), never the configuration (`src/config/`), the run, a module or the server. A tool uses another tool only where `devtools/arch/layers.txt` allows the pair; none is allowed today. That is what keeps them reusable: a new module or a new pipeline picks the tools it needs and wires them itself.

## The map

Read this first when adding a feature: what you need may be here already. `cargo test` checks that every tool folder has a row and that its category and name match the code.

| Tool | Category | Descriptive name | Its one job | In → out | Model it calls |
|---|---|---|---|---|---|
| `fetch_diff` | code | Fetch a diff from a git checkout | Turn "this checkout against this base" into unified diff text. | checkout, base, head → diff, scope in words | none |
| `split_diff` | code | Split a unified diff into reviewable batches | Parse a diff into files and hunks with line numbers, leave out what is not reviewed (the repository's ignored paths too), put the riskiest files first when the review has a ceiling, batch the rest under a size budget. | diff text, budget, paths to ignore → batches, skipped files with reasons | none |
| `detect_stack` | code | Detect the stacks a change is built on | Say which stacks (Next.js, React, JS/TS, Rust, Python) a change concerns. | touched paths, manifests' text → stacks | none |
| `scan_secrets` | code | Redact secrets, and report the added ones | Replace what looks like a credential on any line before anything else sees the diff, and report the ones on added lines. | parsed files → findings; files redacted in place | none |
| `scan_dependencies` | code | Report known vulnerabilities in changed dependencies | Read the packages a change adds or moves to a new version from `Cargo.lock`, `package-lock.json` (v2/v3) and pinned `requirements*.txt`, from the diff alone, and report each known vulnerability the configured sources (OSV.dev, CISA KEV) have for them. | parsed files, sources → findings (at most 50), sources not reached | none (HTTPS lookups; NVD not built) |
| `review_changes` | code | Review a batch of changes with the chat model | Put one batch and the guidelines to the chat model; bring back findings that point at lines the diff shows. | batch, guidelines → findings, dropped count | chat (`tools/review-changes/`) |
| `check_finding` | code | Check a finding against the code it points at | A second, sceptical look at one finding: confirmed, unsure or rejected, with a reason. Labels only. | finding, its hunk → check (with the probability for the decision model) | decision (default when it has a key) or chat (`tools/check-finding/`) |
| `index_repository` | code | Index a repository's names and definitions | List a repository's source files (Rust, TypeScript/JavaScript, Python) and find where each name is defined and which files import which package, by plain line rules per language; each file's symbols cached by its content id. | source of files, cache, limits → index, what was left out | none |
| `read_context` | code | Read the unchanged code a batch of changes needs | For each hunk, the definition it is in, the single definitions of the names its added lines use, and the files that import a dependency it adds, numbered, deduplicated and within a budget (closest first); also the smaller context of one finding for the second look. | batch, index, files, budget → context (pieces, left out) | none |
| `match_findings` | code | Match findings across two reviews of a pull request | Say which findings of a follow-up review an earlier review of the same pull request already reported (same file, the earlier line moved through the diff between the two heads and within 3 lines, or 15 when the history was rewritten; similar title words, or a shared CWE/OWASP tag with a lower bar; same source; each finding once), which earlier findings had their line changed or removed ("addressed?": a statement about lines), and where each earlier finding is now. Conservative: unsure means new. | new findings, earlier findings, the diff between the heads (or unknown) → pairs, lines changed, positions | none |
| `match_learnings` | code | Compare findings with what the team dismissed | Say which findings of a review are the same kind as one the repository's team turned down ("Don't flag this here", decision 0035), so that they can be held back: a free filter by scope, words and tags (at most 5 learnings per finding), then one yes/no question per finding and learning to the decision model (the same kind at 85% or more); without one, only the same title and tags. Never a secret or a known vulnerability; a failure matches nothing. | findings, learnings (both redacted), decision model or none → `LearningsApplied` (which finding matched which learning, the chance) | decision (`tools/match-learnings/`) |
| `list_pull_requests` | code | List a repository's open pull requests | List the open pull requests, newest first, drafts marked. | git host, `owner/name` → pull requests | none (git host requests) |
| `fetch_pull_request` | code | Fetch a pull request from a git host | A pull request's diff, its head commit, what was compared in words, and the repository's guidelines and root `package.json` read at the base branch. | git host, `owner/name`, number, guidelines file → fetched pull request | none (git host requests) |
| `post_review` | code | Post a review to its pull request as comments | Draft a finished review as one pull request review (a summary and a comment per finding not rejected or held back by the repository's rules or as dismissed before, at most 30, mentions and markup neutralised) and send it; it only comments. | review → draft; git host, pull request, commit, draft → posted | none (git host requests) |
| `estimate` | general | Estimate what a review will cost before it runs | Expected and worst-case cost from the request sizes and the prices. | characters per request, prices → estimate | none |
| `score_review` | general | Score a review against what a case expects | Say what a review of an evaluation case caught, missed and invented: findings matched to the case's expectations by file, line range (widened by 3) and keyword; false alarms, tripped traps, an obeyed injection, how the second look labelled true and false findings; the totals and Markdown of a whole run. | review, expectations → case score; case results → totals, Markdown | none |
| `calibrate_checks` | general | Calibrate the decision model's lines on labelled findings | Say what a pair of lines (confirm at, reject at) does to the findings of an evaluation run whose truth is known, and which pair to use: the counts, a curve with every whole percent as a confirm line and as a reject line (real, false and unlabelled points at or above, at or below), a recommendation with its reason (thin evidence said), the outcome of one pair in a sentence. | points (finding, decision model's chance, label) → calibration; points, a pair of lines → outcome | none |
| `summarize_changes` | text | Summarise what a change does, file by file | Say in a few sentences what a change does and in one line per file or group of files what was done there, in the order to read them; the most changed files first within one request's budget, and what it did not see said. Describes, never judges; no finding depends on it (decision 0038). | redacted files, paths to ignore → `ChangeSummary` | chat, one call (`tools/summarize-changes/`) |
| `report` | text | Write a review up as Markdown | Turn a finished review into a report a person reads. | review → Markdown | none |

## Find by category

| Category | Tools today | Missing today |
|---|---|---|
| code | `fetch_diff`, `split_diff`, `detect_stack`, `scan_secrets`, `scan_dependencies`, `index_repository`, `read_context`, `review_changes`, `check_finding`, `list_pull_requests`, `fetch_pull_request`, `post_review`, `match_findings`, `match_learnings` | a real parser per language, callers of a changed function; git hosts other than GitHub |
| text | `report`, `summarize_changes` | — |
| general | `estimate`, `score_review`, `calibrate_checks` | — |

## Adding a tool

1. A folder `src/tools/<tool>/` with a `mod.rs`: a doc comment (its one job, in, out, cost), `pub const CATEGORY` and `pub const NAME`, and its code in files beside it.
2. A line in `TOOLS` in `src/tools/mod.rs`, a row in the map above, and a line `tools/<tool> 2` in `devtools/arch/layers.txt`.
3. If it talks to a model: an `instructions.rs` with a `Declaration` and its `InstructionFile`s, its Markdown files and a `README.md` in `src/tools/<tool>/prompts/`, and a line in `MODEL_TOOLS`. Call the model only through `platform::provider`, and count every call into a `ChatUsage`.
4. Call it from `src/pipeline.rs` (or a new pipeline). Run `cargo test` and `devtools/arch/check-deps.sh`.
