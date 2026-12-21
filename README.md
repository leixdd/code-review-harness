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

## Where things are

`docs/architecture.md` (the layers and rules), `docs/tools.md` (the tool map), `docs/modules.md` (the module map), `prompts/README.md` (editing what the models are told). Before committing: `cargo test`, `cargo clippy --all-targets -- -D warnings`, `devtools/arch/check-deps.sh`.
