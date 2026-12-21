# reviewer

An in-house AI code reviewer. Give it a change (a git checkout and a base, or a diff) and it reports findings by severity, each pointing at a line and each checked a second time. Written in Rust, with the same folder-based layering as the marketing harness: reusable tools, put together by a pipeline, used by modules, switched on by a server shell.

## Run it

Needs Rust, `git`, and for the server Postgres. The model is any OpenAI-compatible API; Novita is the default.

```bash
cargo build --release
export NOVITA_API_KEY=...          # or REVIEWER_API_KEY; never in a committed file

# Review a branch against main (writes out/review.md and out/review.json):
./target/release/reviewer path/to/checkout --base main --head my-branch
# Review the working tree (uncommitted edits to tracked files included):
./target/release/reviewer path/to/checkout --base main
# Review a diff file, with your own guidelines:
./target/release/reviewer --diff change.diff --guidelines our-rules.md
# What it would cost and which guidelines it would use; nothing is paid for:
./target/release/reviewer path/to/checkout --base main --estimate
# The first request exactly as it would be sent; no key needed:
./target/release/reviewer path/to/checkout --base main --show-prompt
```

The CLI exits 0 only when the review is complete; 2 when part of it could not be reviewed.

The server (API, queue workers and the page at http://127.0.0.1:8090):

```bash
DATABASE_URL=postgres://reviewer:reviewer@127.0.0.1/reviewer ./target/release/reviewer-server
```

Put the checkouts it may review in `data/repos/` (`REVIEWER_REPOS_DIR`).

## Review guidelines

The first that exists wins:

1. Guidelines given with the request (`--guidelines`, the API's `guidelines`).
2. The repository's own `.reviewer/guidelines.md`, read from the base revision.
3. The built-in defaults: `general` plus one file per stack detected (Next.js, React, JavaScript/TypeScript, Rust, Python), in `src/config/guidelines/`.

When the defaults are used the review says so and how to override them.

## Another provider

`--llm-url` and `--model` (or `REVIEWER_LLM_URL`, `REVIEWER_MODEL`) with `REVIEWER_API_KEY`: OpenRouter (`https://openrouter.ai/api/v1`), Gemini's OpenAI endpoint (`https://generativelanguage.googleapis.com/v1beta/openai`) or a local server. Prices come from the provider's model list where it has them, else `--llm-input-price` and `--llm-output-price`.

## How a review runs

```text
you ask for a review  (a checkout + base, or a pasted diff; optionally your own guidelines)
        |
 1. Fetch      fetch_diff                    the diff as text
 2. Prepare    split_diff, scan_secrets,     files and numbered lines; secrets redacted;
               detect_stack, estimate        guidelines chosen; batches; a cost estimate
 3. Review     review_changes   [AI model]   findings: file, line, severity, comment, fix
 4. Check      check_finding    [AI model]   each finding labelled confirmed / unsure / rejected
 5. Report     report                        the review as JSON, Markdown and on the page
```

Only stages 3 and 4 call the model, and only after stage 2 has taken out anything that looks like a secret. A review ends as `complete`, `incomplete` or `nothing_to_review`; only `complete` with no findings means the code came back clean.

## The tools

Each is one folder in `src/tools/` with its own README. They never import each other; `src/pipeline.rs` puts them together.

| Tool | Its one job | Calls the model |
|---|---|---|
| [`fetch_diff`](src/tools/fetch_diff/README.md) | Get the diff from a git checkout. | no |
| [`split_diff`](src/tools/split_diff/README.md) | Parse the diff, leave out what is not reviewed, batch the rest. | no |
| [`detect_stack`](src/tools/detect_stack/README.md) | Say which stacks the change is built on. | no |
| [`scan_secrets`](src/tools/scan_secrets/README.md) | Find and redact secrets on added lines. | no |
| [`review_changes`](src/tools/review_changes/README.md) | Review one batch against the guidelines. | yes |
| [`check_finding`](src/tools/check_finding/README.md) | Take a second look at one finding and label it. | yes |
| [`estimate`](src/tools/estimate/README.md) | Say what a review will cost before it runs. | no |
| [`report`](src/tools/report/README.md) | Write the review up as Markdown. | no |

## The folders

| Folder | What | README |
|---|---|---|
| `src/platform/` | The model trait, the prompt engine, usage and cost. | [src/platform](src/platform/README.md) |
| `src/shared/` | Plain data and running git. | [src/shared](src/shared/README.md) |
| `src/tools/` | The eight tools. | [src/tools](src/tools/README.md) |
| `src/config/` | The review guidelines and the run's instructions. | [src/config](src/config/README.md) |
| `src/pipeline.rs` | One review, stage by stage. | [src](src/README.md) |
| `src/modules/` | The features: `code_reviewer`. | [src/modules](src/modules/README.md), [code_reviewer](src/modules/code_reviewer/README.md) |
| `src/server/` | The shell that switches modules on and serves the API and page. | [src/server](src/server/README.md) |
| `web/` | The web shell. | [web](web/README.md) |
| `prompts/` | A guide to what the models are told. | [prompts](prompts/README.md) |
| `devtools/` | The architecture check. | [devtools](devtools/README.md) |
| `docs/` | Architecture, the tool and module maps, the decisions. | [docs](docs/README.md) |

## Settings

Every setting is a flag and an environment variable.

| Variable | Default | What |
|---|---|---|
| `REVIEWER_API_KEY` (else `NOVITA_API_KEY`) | none | The model provider's key. |
| `REVIEWER_LLM_URL` | `https://api.novita.ai/openai/v1` | Any OpenAI-compatible API. |
| `REVIEWER_MODEL` | `deepseek/deepseek-v4.1-flash` | The chat model. |
| `REVIEWER_LLM_INPUT_PRICE`, `REVIEWER_LLM_OUTPUT_PRICE` | 0.30, 1.20 | Dollars per million tokens, when the provider lists no price. |
| `REVIEWER_PROMPTS_DIR` | `prompts` | A copy of the instructions to use instead of the committed ones. |
| `REVIEWER_BATCH_CHARS` | 24000 | The size of one review request's diff. |
| `DATABASE_URL` | none (server) | Postgres. |
| `REVIEWER_MODULES` | `code_reviewer` | The modules switched on. |
| `REVIEWER_DATA_DIR`, `REVIEWER_REPOS_DIR` | `data`, `<data>/repos` | The server's files; the checkouts it may review. |
| `REVIEWER_BIND`, `REVIEWER_WORKERS` | `127.0.0.1:8090`, 1 | Where the server listens; reviews run at once. |

## Status and limits

Tested with unit tests, the architecture check, and real reviews through Novita from both the CLI and the server on a small Next.js change. Not built yet: connecting a repository by URL, listing its pull requests and posting the review back as comments; whole-file context beyond the diff; a page for editing guidelines. The server is for local use: no sign-in, and it reviews only checkouts already in its repos folder.

## Decisions

Why things are the way they are: [docs/decisions/](docs/decisions/README.md), one MADR record per decision.

## Where things are

`docs/architecture.md` (the layers and rules), `docs/tools.md` (the tool map), `docs/modules.md` (the module map), `docs/decisions/` (the decision records), `prompts/README.md` (editing what the models are told). Before committing: `cargo test`, `cargo clippy --all-targets -- -D warnings`, `devtools/arch/check-deps.sh`.
