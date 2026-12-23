# reviewer

An in-house AI code reviewer. Give it a change (a git checkout and a base, a diff, or a GitHub pull request) and it reports findings by severity, each pointing at a line and each checked a second time; a pull request's review can be posted back to it as comments, by hand or automatically. Written in Rust, with the same folder-based layering as the marketing harness: reusable tools, put together by a pipeline, used by modules, switched on by a server shell.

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

# A GitHub pull request (the token: REVIEWER_GITHUB_TOKEN, GITHUB_TOKEN, GH_TOKEN, or `gh auth login`):
./target/release/reviewer --pr owner/name#12
./target/release/reviewer --pr https://github.com/owner/name/pull/12 --estimate   # fetches the diff, calls no model
# ... and post the review to it: one GitHub review that only comments, never approves or blocks:
./target/release/reviewer --pr owner/name#12 --post
```

The CLI exits 0 only when the review is complete; 2 when part of it could not be reviewed.

The server (API, queue workers and the page at http://127.0.0.1:8090):

```bash
DATABASE_URL=postgres://reviewer:reviewer@127.0.0.1/reviewer ./target/release/reviewer-server
```

Put the checkouts it may review in `data/repos/` (`REVIEWER_REPOS_DIR`). The server is a REST API first ([docs/api.md](docs/api.md)); the page is one front end of it. `REVIEWER_WEB_DIR=none` serves only `/api`, for a front end deployed on its own (another web page, a desktop app).

On `127.0.0.1` with no account it asks for no sign-in. To let others reach it, make an admin (`reviewer-server account add <name> --role admin`) and put TLS in front: [docs/deploying.md](docs/deploying.md).

## GitHub pull requests (server)

1. Give the server a GitHub token: on its machine, `gh auth login` is enough (the server asks `gh auth token` at startup); or set `REVIEWER_GITHUB_TOKEN` (or `GITHUB_TOKEN`, `GH_TOKEN`). The token needs read access to the repository's contents and pull requests, and write access to pull requests to post. The startup log says where the token came from, never the token.
2. On the **Repositories** page (or `POST /api/repositories`), connect `owner/name` or its GitHub address.
3. The repository's page lists its open pull requests with a **Review** button, and has these switches:
   - **Review new pull requests automatically:** every `REVIEWER_POLL_SECS` (60) the server looks for pull requests opened since the switch was turned on and reviews each once. New commits to a reviewed pull request are not reviewed again by themselves: press Review.
   - **Post reviews to the pull request automatically** (on by default): each review, asked for or automatic, is posted when it finishes. Off: a finished review waits, and **Post to pull request** opens a preview of the summary and each line comment, to edit or leave out, before posting.

   Its **Review rules** (all optional) say which base branches are reviewed automatically, whether drafts and bots are, which paths no review sends to the model, and the least severe finding to post. What a rule leaves out is always said: a skipped pull request in the list, an ignored file under "Not reviewed", the findings held back in the summary's count and in the review. Secrets and known vulnerabilities are reported and posted whatever the rules, and a review you start yourself always runs.

   **Offer one-click fixes** (on by default, in the same rules): where a confirmed finding's fix is an exact replacement of a few lines, its comment ends with GitHub's suggestion block, which the author commits with one click; every other fix stays in words. Code decides what may be offered, never the model: nothing in CI, build, ownership or package files, nothing with a secret, a hidden character or a new web address. The review's page shows the lines before and after, and the preview lets you edit a block, post it in words or leave it out. Read one before you commit it: a model wrote it.

   **Merge check** (off by default, in the same rules) sets a status named `reviewer` on the reviewed commit that fails at a severity you choose, so branch protection can require it. The token needs to write commit statuses; the steps are in the [code reviewer's README](src/modules/code_reviewer/README.md#requiring-the-merge-check-on-github).
4. A posted review is one GitHub review that only comments: a summary (how the review ended, what was not reviewed, the likely false positives) and one comment on the line of each finding, at most 30. Mentions and HTML in the model's or repository's text are neutralised. A review is posted at most once.

Automatic review polls, so the server needs no public address. Where GitHub can reach it, a webhook makes the review start seconds after a push instead ([docs/deploying.md](docs/deploying.md#webhooks)); polling goes on beside it, less often. One server process per database.

## Live updates

The page never needs a refresh to show what the background jobs are doing. The server publishes each change (a review queued, started, its stage and progress, finished, failed, posted; the queue's counts; a repository's look; a pull request the poller picked up) as a small notification over a WebSocket, `GET /api/events` ([docs/api.md](docs/api.md#events)); the page keeps one connection, shows the review running now in its header ("Reviewing owner/name #12 · checking 3 of 8 · 2 waiting") and refetches what an event says has changed. While the connection is down the header says "Reconnecting…" and the views ask every few seconds instead. Any other front end can subscribe the same way, also in API-only mode. The events come from the one server process (an in-process bus).

## Review guidelines

The first that exists wins:

1. Guidelines given with the request (`--guidelines`, the API's `guidelines`).
2. The repository's own `.reviewer/guidelines.md`, read from the base revision.
3. The built-in defaults: `general`, then `owasp` (the OWASP Top 10), then one file per stack detected (Next.js, React, JavaScript/TypeScript, Rust, Python), in `src/config/guidelines/`.

When the defaults are used the review says so and how to override them.

## Security checks

Every review looks for security problems in two ways (decisions [0024](docs/decisions/0024-owasp-top-10-as-a-default-guideline-with-findings-tagged-by-category.md) and [0025](docs/decisions/0025-known-vulnerabilities-in-changed-dependencies-from-configurable-sources.md)):

- **The OWASP Top 10.** The default guidelines include `owasp.md`: the ten categories of the current OWASP Top 10 (the 2025 edition, read from owasp.org on 2026-12-21), each with what to look for in a code change. The reviewer tags each security finding with its category and its CWE; the tag is stored with its edition (`A05:2025`, `CWE-89`), since a number means another category in another edition. The reviewer's `A05`, `a5` or `A05:2025` become `A05:2025`; an id of another edition, or anything else, is dropped (the finding is kept), and a stored tag is checked again before anything prints it. Found secrets are tagged `A07:2025` (Authentication Failures) and `CWE-798`. The report, the posted review and the page show the tag on each finding ("OWASP A05:2025 Injection · CWE-89") and a count per category. A repository's own guidelines, or a request's, replace the defaults entirely, OWASP file included. The edition is one constant (`OWASP_EDITION` in `src/shared/types.rs`) with the list beside it and `owasp.md`.
- **Known vulnerabilities in dependencies** (no model). When a change adds a package or moves one to a new version in `Cargo.lock`, `package-lock.json` (lockfileVersion 2 or 3) or a pinned `requirements*.txt`, the package is looked up in the configured sources: **OSV.dev** (which gathers the GitHub Advisory Database, RustSec, PyPA and npm's advisories) and **CISA KEV** (which marks vulnerabilities known to be exploited in the wild; such a finding is critical). Each package and vulnerability is one finding on the added line that carries the version: the CVE id, the severity from its CVSS score, the fixed versions, tagged `A03:2025` (Software Supply Chain Failures), `CWE-1395`; at most 50, with how many more. A source that cannot be reached, or answers only in part (an advisory it could not read), does not fail the review: the dependency file is listed as not checked and the review is `incomplete`; on the server, so is a review that could not read the setting (the check is then not run, never run with defaults). While the lookups run, the review's stage is `dependencies`. These findings are not sent to the second look. The sources are `--vuln-sources osv,kev` (`REVIEWER_VULN_SOURCES`; `none` turns the check off) on the CLI, and a setting on the server's **Settings** page. NVD is not a source: it needs an API key and adds little over OSV for packages.

What the dependency check cannot see, since it reads only the diff: a lock file whose hunk starts below a package's name line; a `Cargo.lock` package whose `source` line the diff does not show (it is listed as not looked up, by design: it may be the workspace's own); `package-lock.json` version 1, `yarn.lock`, `pnpm-lock.yaml`, `poetry.lock`, `uv.lock`, `go.sum` and other ecosystems; ranges in `requirements.txt` (only `name==version` lines); packages that were already there.

## Another provider

`--llm-url` and `--model` (or `REVIEWER_LLM_URL`, `REVIEWER_MODEL`) with `REVIEWER_API_KEY`: OpenRouter (`https://openrouter.ai/api/v1`), Gemini's OpenAI endpoint (`https://generativelanguage.googleapis.com/v1beta/openai`) or a local server. Prices come from the provider's model list where it has them, else `--llm-input-price` and `--llm-output-price`.

### Claude Code or OpenCode headless, on this machine's login

`--provider claude-cli` (or `REVIEWER_PROVIDER=claude-cli`) runs every model call through Claude Code (`claude -p --output-format stream-json --verbose`); `--provider opencode-cli` through OpenCode (`opencode run --format json --archived`). Each call runs the program once, on the login already on the machine that runs the reviewer (the CLI's machine, or the server's): install the tool there and log in there first. No API key is needed for the review; with `NOVITA_API_KEY` (or `REVIEWER_CLASSIFIER_KEY`) set, the second look still uses the decision model, billed per call, and the finding and the lines it points at are sent to `api.novita.ai` (see "The second look"; `REVIEWER_CHECK_WITH=chat` keeps everything on the login). Claude Code is asked for `opus` at `medium` effort unless `REVIEWER_MODEL` or `REVIEWER_CLI_EFFORT` (or the review job's own settings: "Models per job" below) say otherwise. It is meant for your own use on your own machine, not for a server others share.

```bash
REVIEWER_PROVIDER=claude-cli ./target/release/reviewer <checkout> --base main
REVIEWER_PROVIDER=opencode-cli REVIEWER_OPENCODE_AGENT=review ./target/release/reviewer-server   # with DATABASE_URL
```

- **Model.** `--model` is passed to the tool only when you set it (Claude Code: an alias such as `sonnet` or a full name; OpenCode: `provider/model`, optionally `#variant`). Without it the tool uses its own default; the API's default model does not apply.
- **What the agent can do.** The request goes on the program's standard input, never in its arguments, and the program runs in a fresh empty folder that is removed afterwards, so it has no repository to read or change. Claude Code is run with no tools (`--tools ""`), no MCP servers (`--strict-mcp-config`) and nothing saved to resume (`--no-session-persistence`). OpenCode's `run` has no switch for tools, and its default agent may use them; it is never given `--auto`, so its permission requests are rejected. To be sure, define an agent that denies every tool in OpenCode's config (`~/.config/opencode/opencode.json`) and name it with `REVIEWER_OPENCODE_AGENT`:

  ```json
  { "agent": { "review": { "description": "Answers only; no tools", "mode": "primary", "permission": { "*": "deny" } } } }
  ```

  (Check the exact keys against your OpenCode version's documentation; the empty folder is the other safeguard.)
- **Cost.** A subscription has no per-call price, so no cost is worked out for the review and the configured prices do not apply; only the decision model's checks, if used, are a charge. The tokens each call used are recorded, with the dollar figure the tool itself reports, labelled as the tool's and never as a charge. The estimate gives the tokens and says it runs on the login.
- **Limits.** A subscription's usage limits can throttle automatic reviews when many pull requests arrive. The **Settings** page shows how much of Claude's 5-hour and 7-day limits is used and when they reset, as Claude Code's own output said in the last review (nothing is asked only to read it, other use of the same login counts too, and OpenCode does not report its limits). There, **Hold automatic reviews from (% used)** keeps automatic reviews queued while a window is that full (off by default); when Claude Code says a limit is reached they wait for its reset in any case. Reviews started by hand always run. A review that meets the limit stops there: no more calls are made, what was found is kept, and it ends as incomplete, saying how many files were not reviewed and when the limit resets if that is known. OpenCode does not say when a limit is reached, so there each request is still tried three times. The limit on reviews running at once spreads the calls out. A call that takes longer than `REVIEWER_CLI_TIMEOUT_SECS` (600 s) is stopped and counts as a failed attempt.
- **Not built yet:** switching the provider from the page while the server runs, and a provider per tool.

## How a review runs

```text
you ask for a review  (a checkout + base, a pasted diff, or a pull request; optionally your own guidelines)
        |
 1. Fetch      fetch_diff,                   the diff as text (a pull request's guidelines and
               fetch_pull_request            package.json read at its base branch)
 2. Prepare    split_diff, scan_secrets,     files and numbered lines; secrets redacted;
               detect_stack, estimate        guidelines chosen; batches; a cost estimate
    Deps       scan_dependencies             known vulnerabilities in the packages the change adds (no model)
    Context    index_repository,             the repository's names and definitions; per batch the unchanged
               read_context                  code the change needs, redacted (no model)
 3. Review     review_changes   [AI model]   findings: file, line, severity, comment, fix
 4. Check      check_finding    [decision    each finding labelled confirmed / unsure / rejected
                                 model]
    Learnings  match_learnings  [decision    a pull request: the kinds its team dismissed held back
                                 model]
    Summary    summarize_changes [AI model]  beside 3 and 4, when switched on: what the change does
 5. Report     report                        the review as JSON, Markdown and on the page

afterwards, when switched on, for each reply to a posted comment:
    Reply      answer_reply     [AI model]    an answer in the thread, or the finding withdrawn
```

Only stages 3 and 4, the comparison with learnings and the summary call a model, and only after stage 2 has taken out anything that looks like a secret. Posting to the pull request (`post_review`) is a step after the run, taken by the CLI with `--post` or by the server as the repository's setting says. A review ends as `complete`, `incomplete` or `nothing_to_review`; only `complete` with no findings means the code came back clean.

### The second look

**Whenever there is a key for it, the second look sends each finding and the lines it points at to Novita's decision model at `api.novita.ai`, also when the reviews run on Claude Code or OpenCode; set `REVIEWER_CHECK_WITH=chat` to keep everything on the chat model's provider (on a login: on the machine's login).** Both binaries say where it goes when they start ("second look: the decision model at api.novita.ai (the finding and the lines it points at are sent there)"), and so do `GET /api/settings` (`check_with`, `check_sent_to`) and the Settings page. Each finding the reviewer reports is checked once more, and only labelled: nothing is removed. The decision model (JEV, `autotrust/jev-27b-vl`) is a different model from the one that reviewed: it is asked one yes/no question ("Is this finding a real problem in the code shown?") about the finding and the lines it points at, and answers with the chance that the finding is real. At 70% or more the finding is `confirmed`, at 30% or less `rejected`, between the two `unsure`; when its answer falls between the two it reasons first, and its reasoning becomes the check's reason. **These lines are ours to set, per decision model**: the instruction file (`src/tools/check_finding/prompts/settings.md`) holds the default, the decision model's profile saved on the Calibration page wins over it, and a flag wins over both (see "Calibration" below). A check costs about $0.00002 (input tokens only), against about $0.0006 with the chat model, and the second opinion comes from a different model. Under Claude Code or OpenCode its calls are the only per-call charge of the review. With no key for it, or with `--check-with chat`, the chat model checks as before; `--check-with decision` with no key is refused at startup. Which key it uses, in this order: `REVIEWER_CLASSIFIER_KEY`; else `NOVITA_API_KEY`, only when the decision endpoint is on `api.novita.ai`; else `REVIEWER_API_KEY`, only when the provider is `api` and the decision endpoint is on the same host as `REVIEWER_LLM_URL` (never under `claude-cli` or `opencode-cli`, where that key has no stated owner, and never to another host). The report and the page show "91% likely real · decision model" for its checks, "80% sure" for the chat model's. Decision 0023.

### Learning from dismissals

On a finding of a pull request's review, **Don't flag this here** stores a *learning* for that repository, with a reason and the paths it applies to if you like. Later reviews of the repository compare each new finding with them (a yes/no question to the decision model for each one that is alike, at most five) and hold the same kind back: it stays in the review, labelled and linked, is not posted, and the summary says how many were held back. A critical finding, a secret and a known vulnerability are never held back. The Learnings page lists them with how often each was applied; edit, switch off or remove one there. A reviewer can dismiss a finding; an admin changes or removes a learning (decisions 0035 and 0036).

### A summary of the change

Off by default. Switch on **Add a summary of the change** under a repository's Review rules, or give the CLI `--summary`, and each review also says what the change does: two to four sentences and a short line per file or group of files, in the order to read them. It is at the top of the review and of the report, and a folded section of the review posted to the pull request; the preview lets you change it or leave it out. It never touches the pull request's own description.

It is one more model call per review, made beside the review, on the review's model unless you give it another (**Settings, Models per job**, or `REVIEWER_SUMMARY_PROVIDER`, `_MODEL`, `_EFFORT`, `_BASE_URL` and `_API_KEY`). A large change is summarised from its most changed files, and the summary says which files it did not see. A follow-up summarises only its new commits, and none under 10 changed lines. If the call fails, or is not back 20 seconds after the rest of the review, the review is complete all the same and says why there is no summary; one that failed never waits for it.

It is a model's text from the diff: it describes, and is told never to call a change safe, tested or good. Nothing checks it, and no finding, status or merge check depends on it.

### Large pull requests: the ceiling

A review has a ceiling: US dollars where its model has a price per call, input tokens on a Claude Code or OpenCode login. On the server it is $1.00 or 1,000,000 tokens unless you set another, under **Settings, Ceiling per review**, with `REVIEWER_MAX_COST` and `REVIEWER_MAX_INPUT_TOKENS`, or for one repository under its Review rules; 0 switches it off. On the CLI there is none unless you give `--max-cost 0.50` or `--max-input-tokens 500000`.

The riskiest files are reviewed first ([the rules](src/tools/split_diff/README.md#the-order-of-risk)), and the next request starts as long as what was really used, what the calls under way may still use and the request itself fit. A file is left out only when it did not fit at the end, so which files at the edge get in depends on what the ones before them used. The review then says "Reviewed 40 of 120 files: the ceiling of $0.50 was reached" and lists the others: it is `incomplete`, never clean, and its merge check does not pass. Secrets and known vulnerabilities are looked for in every file all the same. An estimate says beforehand whether all of it likely fits, may be cut or will be cut. A repository's ceiling in the unit that does not apply (tokens for a priced model, dollars for a login) holds nothing back; its page says so.

On a pull request's review, **Review the rest** reviews only the files left out, under a new ceiling; the two together then count as one whole review. Until that is done, later reviews of new commits go on listing them.

### Answering replies

Off by default. Switch on **Answer replies to review comments** under a repository's Review rules, and when somebody replies to one of the reviewer's comments it reads the thread and the code as it is now and answers there, withdraws the finding when the code or a stated reason shows it is wrong, or stays silent (a thank-you). It answers the pull request's author and the people of the repository (its owner, members of the organisation, collaborators), at most 3 times in a thread, never in a resolved one or on a closed pull request. With automatic posting off the answer is a draft on the review's page.

Being told to withdraw is not a reason. The model never withdraws a critical finding, a secret or a known vulnerability, and **a withdrawn finding goes on counting for the merge check until an admin confirms it on the review's page**, so nobody can talk the check green. What each reply costs is on the Costs page. The model is the review's unless you give the job its own (`REVIEWER_REPLY_PROVIDER`, `_MODEL`, `_EFFORT`, `_BASE_URL`, `_API_KEY`, or Settings).

The token needs what posting reviews needs (**Pull requests: Read and write**, **Contents: Read**); whether a thread is resolved is read over GitHub's GraphQL API with the same token.

## Context beyond the diff

A reviewer that sees only the changed lines guesses about the code it cannot see: it calls a dependency unused when its import is in another file, a field missing when the type that defines it is elsewhere, a value possibly null when its type says it is not. So, when the review has a repository to read (a checkout, a pull request; not a pasted diff), the reviewer is also given the unchanged code a person would open beside the diff (backlog B-02, decision 0027):

- the rest of the **definition the change is in** (the whole function or method, or its start and the lines around the change when it is long);
- the **definitions of the names the added lines use**, when exactly one definition in the repository matches (or exactly one in the same file or folder): a function's signature with its doc comment, a type's or constant's body;
- for a dependency a manifest (`package.json`, `Cargo.toml`, `requirements*.txt`, `pyproject.toml`) adds, **the files that import it** (at most five).

The names come from a simple index built with plain text rules per language (Rust, TypeScript and JavaScript with JSX and TSX, Python): no embeddings, no parser, no model. The context is redacted like the diff, sent after it in a block marked as unchanged code and as data, not instructions, and kept within a budget (8,000 characters per batch, the closest to the change first; how many pieces were left out is said). The second look gets the smaller context of its finding. A checkout is read at the head reviewed (or its working tree), a pull request at its head commit on GitHub, an evaluation case from its `repo/` folder. The server keeps the names of a pull request's files by their content id and the indexing rules' version, without a path (the `symbols` table), so a file is parsed once however many reviews see it; a local checkout's files (the server's repos folder, its working tree, the CLI) are indexed in memory only, never in that shared table. Files the diff would leave out (`.env`, keys, lock files, vendored folders) and anything under `.git/` are never read, whoever asks. Each review says what it used ("Context: 14 pieces from 212 indexed files") in the report, the posted summary and the page; a repository that cannot be indexed is reviewed without context and the review says so (it is not incomplete: the diff was reviewed in full). `--context off` (`REVIEWER_CONTEXT=off`) reviews the diff alone, as before; `--show-prompt` shows the block and `--estimate` counts it.

Measured on the evaluation set on 2026-12-21 (Claude Code, Sonnet, one run each): with context 23 of 23 planted problems found, 1 false alarm, no trap tripped; without, 22 of 23, 3 false alarms, 1 trap tripped (`devtools/eval/baselines/`).

## The tools

Each is one folder in `src/tools/` with its own README. They never import each other; `src/pipeline.rs` puts them together.

| Tool | Its one job | Calls the model |
|---|---|---|
| [`fetch_diff`](src/tools/fetch_diff/README.md) | Get the diff from a git checkout. | no |
| [`split_diff`](src/tools/split_diff/README.md) | Parse the diff, leave out what is not reviewed, batch the rest. | no |
| [`detect_stack`](src/tools/detect_stack/README.md) | Say which stacks the change is built on. | no |
| [`scan_secrets`](src/tools/scan_secrets/README.md) | Redact secrets on every line, and report the added ones. | no |
| [`scan_dependencies`](src/tools/scan_dependencies/README.md) | Report known vulnerabilities (OSV.dev, CISA KEV) in the packages a change adds. | no |
| [`index_repository`](src/tools/index_repository/README.md) | Index a repository's names and definitions by plain line rules. | no |
| [`read_context`](src/tools/read_context/README.md) | Choose the unchanged code a batch (or a finding) needs, within a budget. | no |
| [`review_changes`](src/tools/review_changes/README.md) | Review one batch against the guidelines. | yes |
| [`check_finding`](src/tools/check_finding/README.md) | Take a second look at one finding and label it. | yes |
| [`estimate`](src/tools/estimate/README.md) | Say what a review will cost before it runs. | no |
| [`report`](src/tools/report/README.md) | Write the review up as Markdown. | no |
| [`list_pull_requests`](src/tools/list_pull_requests/README.md) | List a repository's open pull requests, newest first, drafts marked. | no |
| [`fetch_pull_request`](src/tools/fetch_pull_request/README.md) | Fetch a pull request's diff, and the repository's guidelines at its base. | no |
| [`post_review`](src/tools/post_review/README.md) | Draft a review as one pull request review and post it; it only comments. | no |
| [`summarize_changes`](src/tools/summarize_changes/README.md) | Say what a change does, in a few sentences and a line per file. | yes, once, when switched on |
| [`answer_reply`](src/tools/answer_reply/README.md) | Answer a reply to a finding, or withdraw the finding. | yes, once per reply, when switched on |
| [`match_learnings`](src/tools/match_learnings/README.md) | Say which findings are the same kind as one the repository's team dismissed. | yes, the decision model |
| [`score_review`](src/tools/score_review/README.md) | Score a review of an evaluation case: caught, missed, invented; the calibration points of its findings. | no |
| [`calibrate_checks`](src/tools/calibrate_checks/README.md) | Say what a pair of decision lines does to labelled findings, and which pair to use. | no |

## The folders

| Folder | What | README |
|---|---|---|
| `src/platform/` | The model trait, the prompt engine, usage and cost. | [src/platform](src/platform/README.md) |
| `src/shared/` | Plain data, running git, GitHub, the sources of known vulnerabilities, a repository's files and its index. | [src/shared](src/shared/README.md) |
| `src/tools/` | The nineteen tools. | [src/tools](src/tools/README.md) |
| `src/config/` | The review guidelines and the run's instructions. | [src/config](src/config/README.md) |
| `src/pipeline.rs` | One review, stage by stage. | [src](src/README.md) |
| `src/modules/` | The features: `code_reviewer`. | [src/modules](src/modules/README.md), [code_reviewer](src/modules/code_reviewer/README.md) |
| `src/server/` | The shell that switches modules on and serves the API and page. | [src/server](src/server/README.md) |
| `web/` | The web shell. | [web](web/README.md) |
| `prompts/` | A guide to what the models are told. | [prompts](prompts/README.md) |
| `devtools/` | The architecture check, the evaluation set, the walkthrough recorders. | [devtools](devtools/README.md), [eval](devtools/eval/README.md) |
| `docs/` | Architecture, the tool and module maps, the decisions. | [docs](docs/README.md) |

## Settings

Every setting is a flag and an environment variable. Two are not, on the server: how many reviews run at the same time, set on the **Settings** page (`PUT /api/settings`), 3 by default, 1 to 16 (more wait in the queue and start as others finish); and the sources of known vulnerabilities, on the same page, OSV.dev and CISA KEV by default (a review uses the list as it is when it starts). The Settings page also shows which model the server uses; and a third is both: the **models per job** (below).

### Models per job

Each model job has its own provider, model, effort and base URL (decision 0032): `review` (the review of each batch: `api`, `claude-cli` or `opencode-cli`) and `check` (the second look: `auto`, `decision`, `chat`, `api`, `claude-cli` or `opencode-cli`; `chat` is the review's own model, `auto` the decision model when there is a key for it, else `chat`). Each value comes, in this order, from the job's own flag or variable, the older global one where it applied before (`REVIEWER_PROVIDER`, `REVIEWER_MODEL`, `REVIEWER_LLM_URL`, `REVIEWER_CLI_EFFORT`, `REVIEWER_REASONING_EFFORT`, `REVIEWER_CHECK_WITH`, `REVIEWER_CLASSIFIER_URL`, `REVIEWER_CLASSIFIER_MODEL`), on the server the **Models per job** card of the Settings page (stored; a review uses it as it is when it starts), and the default. With nothing set, nothing changes: Novita's `deepseek/deepseek-v4.1-flash` at `low` effort for the review, `opus` at `medium` under `claude-cli`, the check `auto`.

```bash
# The review on Claude Code with Sonnet at high effort, the second look on the decision model
REVIEWER_REVIEW_PROVIDER=claude-cli REVIEWER_REVIEW_MODEL=sonnet REVIEWER_REVIEW_EFFORT=high NOVITA_API_KEY=... \
  ./target/release/reviewer <checkout> --base main --check-provider decision
# The second look on another OpenAI-compatible server, with its own key
REVIEWER_CHECK_API_KEY=... ./target/release/reviewer <checkout> --base main \
  --check-provider api --check-base-url https://openrouter.ai/api/v1 --check-model anthropic/claude-haiku
# Compare combinations on the evaluation set: eval.json and eval.md record each job's model
./target/release/reviewer --eval devtools/eval/cases --review-provider claude-cli --review-model opus --check-provider decision
```

**Keys are never stored and only go where they were given for.** A key comes only from the environment, and is sent only to the host and port it was given for: `REVIEWER_REVIEW_API_KEY` and `REVIEWER_CHECK_API_KEY` to the job's own `..._BASE_URL` in the environment (else `REVIEWER_LLM_URL`); `REVIEWER_API_KEY` (else `NOVITA_API_KEY`) to `REVIEWER_LLM_URL`; `NOVITA_API_KEY` to `api.novita.ai` on port 443; `REVIEWER_CLASSIFIER_KEY` to the decision endpoint the environment names. A job whose base URL has no key given for it fails with a sentence naming what to set; a base URL saved on the page can use only a key given for that place. A base URL given per job in the environment must be `https` (`http` only to `127.0.0.1` or `localhost`); one saved on the page must be `https`, and is accepted only on a host and port the environment gave a key for, so the page can only choose among the places the operator already configured: never a host and port the environment gave no key for, so no internal, loopback, link-local or metadata address the operator did not configure. It receives the redacted diff and the findings.

| Variable (flag) | Default | What |
|---|---|---|
| `REVIEWER_REVIEW_PROVIDER` (`--review-provider`), `REVIEWER_CHECK_PROVIDER` (`--check-provider`) | review: `REVIEWER_PROVIDER`, then the saved setting, then `api`; check: `REVIEWER_CHECK_WITH`, then the saved setting, then `auto` | The job's provider. |
| `REVIEWER_REVIEW_MODEL`, `REVIEWER_CHECK_MODEL` (`--review-model`, `--check-model`) | review: `REVIEWER_MODEL` (for the provider `REVIEWER_PROVIDER` names), then the saved setting, then the provider's default; check on the decision model: `REVIEWER_CLASSIFIER_MODEL`, then saved, then `autotrust/jev-27b-vl`; check on a chat model of its own: saved, then `REVIEWER_MODEL` (same rule), then the provider's default | The job's model. |
| `REVIEWER_REVIEW_EFFORT`, `REVIEWER_CHECK_EFFORT` (`--review-effort`, `--check-effort`) | review: `REVIEWER_REASONING_EFFORT` on `api`, `REVIEWER_CLI_EFFORT` on `claude-cli`, then saved, then `low` / `medium`; check on a chat model of its own: saved, then the same variables, then `low` / `medium` | On `api`: `minimal`, `low`, `medium`, `high`, `default` (none sent); on `claude-cli`: `low`, `medium`, `high`, `xhigh`, `max`, `default`. `opencode-cli` and `decision` take none. |
| `REVIEWER_REVIEW_BASE_URL`, `REVIEWER_CHECK_BASE_URL` (`--review-base-url`, `--check-base-url`) | review: `REVIEWER_LLM_URL`, then saved, then Novita's API; check on the decision model: `REVIEWER_CLASSIFIER_URL`, then saved, then Novita's decision endpoint; check on its own API: saved, then `REVIEWER_LLM_URL`, then Novita's API | For `api` and `decision` only. A saved one must be `https` and on a host and port the environment gave a key for. |
| `REVIEWER_REVIEW_API_KEY`, `REVIEWER_CHECK_API_KEY` | none | The job's own key (environment only), sent only to the job's base URL given in the environment. |

| Variable | Default | What |
|---|---|---|
| `REVIEWER_PROVIDER` | `api` | Where model calls go: `api` (an OpenAI-compatible API, paid per call), `claude-cli` or `opencode-cli` (Claude Code or OpenCode headless on this machine's login). |
| `REVIEWER_API_KEY` (else `NOVITA_API_KEY`) | none | The model provider's key (only for `api`). |
| `REVIEWER_LLM_URL` | `https://api.novita.ai/openai/v1` | Any OpenAI-compatible API. |
| `REVIEWER_MODEL` | `deepseek/deepseek-v4.1-flash` for `api`; `opus` for `claude-cli`; none for `opencode-cli` | The chat model. For `opencode-cli`, passed only when set. |
| `REVIEWER_CLI_EFFORT` | `medium` | Claude Code's `--effort`: `low`, `medium`, `high`, `xhigh`, `max`, or `default` for no flag. Not passed to OpenCode. |
| `REVIEWER_CLAUDE_BIN`, `REVIEWER_OPENCODE_BIN` | `claude`, `opencode` | The programs for `claude-cli` and `opencode-cli`. |
| `REVIEWER_OPENCODE_AGENT` | none | The OpenCode agent to answer as: one defined with every tool denied. |
| `REVIEWER_CLI_TIMEOUT_SECS` | 600 | How long one call to Claude Code or OpenCode may take before it is stopped. |
| `REVIEWER_LLM_INPUT_PRICE`, `REVIEWER_LLM_OUTPUT_PRICE` | 0.30, 1.20 | Dollars per million tokens, when the provider lists no price. |
| `REVIEWER_CHECK_WITH` | `auto` | Which model takes the second look: `decision` (the finding and its lines are sent to the decision endpoint), `chat`, or `auto` (`decision` whenever there is a key for it, whatever the provider; else `chat`). `decision` with no key is refused at startup. `chat` keeps everything on the chat model's provider. |
| `REVIEWER_CLASSIFIER_KEY` | none | The decision model's key. Without it: `NOVITA_API_KEY`, only when the decision endpoint is on `api.novita.ai`; else `REVIEWER_API_KEY`, only when the provider is `api` and the endpoint is on `REVIEWER_LLM_URL`'s host (never under `claude-cli` or `opencode-cli`). |
| `REVIEWER_CLASSIFIER_URL` | `https://api.novita.ai/v3/autotrust/v1/decide` | The decision endpoint. |
| `REVIEWER_CLASSIFIER_MODEL` | `autotrust/jev-27b-vl` | The decision model. |
| `REVIEWER_CONFIRM_AT`, `REVIEWER_REJECT_AT` (`--confirm-at`, `--reject-at`) | none | The decision check's lines for every review, over the decision model's profile and the instruction file: `95%` or `0.95`, the reject line below the confirm line, both or neither; both from the flags or both from the environment, never one of each. |
| `REVIEWER_EVAL_DIR` | `devtools/eval/cases` | The evaluation set a calibration run reviews (server). |
| `REVIEWER_CLASSIFIER_PRICE` | 0.03 | Dollars per million input tokens of the decision model (its output is not billed); the price the marketing harness measured. |
| `REVIEWER_PROMPTS_DIR` | `prompts` | A copy of the instructions to use instead of the committed ones. |
| `REVIEWER_BATCH_CHARS` | 24000 | The size of one review request's diff. |
| `REVIEWER_CONTEXT` | `on` | Give the reviewer unchanged code from the repository beside the diff (`--context on\|off`). Off: the diff alone, the requests exactly as before. |
| `REVIEWER_CONTEXT_CHARS` | 8000 | The most characters of that context per batch (`--context-chars`). |
| `REVIEWER_MAX_OUTPUT_TOKENS` | 32000 | The most output tokens one reply may use, thinking included (environment only). A reply that uses them all without answering is not asked again: raise this or lower the batch size. |
| `REVIEWER_REASONING_EFFORT` | low | How hard a reasoning model thinks before answering: `minimal`, `low`, `medium`, `high`, or `default` to send no setting (environment only). Higher costs much more and takes much longer; left to the model's own default, large batches never got an answer. |
| `DATABASE_URL` | none (server) | Postgres. |
| `REVIEWER_MODULES` | `code_reviewer,insights,costs,guidelines,learnings,notifications,accounts` | The modules switched on. |
| `REVIEWER_DATA_DIR`, `REVIEWER_REPOS_DIR` | `data`, `<data>/repos` | The server's files; the checkouts it may review. |
| `REVIEWER_BIND` | `127.0.0.1:8090` | Where the server listens. |
| `REVIEWER_PUBLIC_URL` | none | The address people open when a proxy is in front, `https://reviews.example.com` ([docs/deploying.md](docs/deploying.md)) (server). |
| `REVIEWER_BEHIND_PROXY` | `off` | `on`: every way to the server goes through a proxy that writes the caller's address into `X-Forwarded-For` (server). |
| `REVIEWER_LOG_FORMAT` | `text` | The server's log on standard error: `text` (readable lines) or `json` (one object per line) ([docs/deploying.md](docs/deploying.md#metrics-and-logs)). |
| `REVIEWER_LOG_LEVEL` | `info` | The least serious lines logged: `error`, `warn`, `info`, `debug` (a line for each request) (server). |
| `REVIEWER_METRICS_REPOSITORIES` | 0 (at most 200) | How many repositories the metrics count reviews for by name; the rest are `other`. 0: no repository in them (server). |
| `REVIEWER_WEB_DIR` | `web` | The page's files; `none` serves only the API. |
| `REVIEWER_GITHUB_TOKEN` (else `GITHUB_TOKEN`, `GH_TOKEN`, then `gh auth token`) | none | The GitHub token, for pull requests. Never in a committed file. |
| `REVIEWER_GITHUB_API_URL` | `https://api.github.com` | GitHub's API (GitHub Enterprise's, or a stand-in for tests). |
| `REVIEWER_MAX_COST` | server: 1.00; CLI: `off` | The most one review may cost in US dollars, where its model has a price per call; `off` or 0: no ceiling. On the server it goes over the Settings page. |
| `REVIEWER_MAX_INPUT_TOKENS` | server: 1000000; CLI: `off` | The same in input tokens, for a review on a login. |
| `REVIEWER_POLL_SECS` | 60 (at least 15) | How often the server looks for new pull requests to review automatically (server). |
| `REVIEWER_WEBHOOK_SECRET` | none (webhooks off) | What GitHub signs its webhook deliveries with, at least 32 characters; environment only ([docs/deploying.md](docs/deploying.md#webhooks)) (server). |
| `REVIEWER_WEBHOOK_SECRET_PREVIOUS` | none | The secret before it, accepted too while it is being changed (server). |
| `REVIEWER_NOTIFY_SLACK_URL` | none | Notifications: Slack's incoming webhook. This and the next ones from the environment only; what each means and how to get it: [docs/notifications.md](docs/notifications.md) (server). |
| `REVIEWER_NOTIFY_LINE_TOKEN`, `REVIEWER_NOTIFY_LINE_TO` | none | LINE: the Messaging API's channel access token, and the group's or user's id (server). |
| `REVIEWER_NOTIFY_LINE_API_URL` | https://api.line.me | LINE's API, for tests (server). |
| `REVIEWER_NOTIFY_SMTP_HOST`, `REVIEWER_NOTIFY_SMTP_USER`, `REVIEWER_NOTIFY_SMTP_PASSWORD`, `REVIEWER_NOTIFY_EMAIL_FROM`, `REVIEWER_NOTIFY_EMAIL_TO` | none | Email: the mail server, the sign-in, the sender, the receivers with commas between them (server). |
| `REVIEWER_NOTIFY_SMTP_PORT`, `REVIEWER_NOTIFY_SMTP_TLS` | 465, `implicit` | `starttls` by default on any other port; `off` only for a mail server on this machine (server). |
| `REVIEWER_NOTIFY_WEBHOOK_URL`, `REVIEWER_NOTIFY_WEBHOOK_SECRET` | none | A signed JSON POST to another tool; the secret at least 32 characters (server). |
| `REVIEWER_NOTIFY_GATHER_SECS`, `REVIEWER_NOTIFY_HOURLY`, `REVIEWER_NOTIFY_RETRY_SECS` | 300, 6, 30 | Seconds gathered into the next message, messages an hour per channel, seconds before a second try (server). |
| `REVIEWER_REACTIONS_MINS` | 60 (0: never) | How often the insights module reads the +1/-1 reactions on posted review comments (one list per posted review) (server). |
| `REVIEWER_REACTIONS_DAYS` | 14 (1 to 90) | Reviews posted in the last this many days have their reactions read (server). |
| `REVIEWER_PULL_STATES_MINS` | 60 (0: never) | How often the insights module reads whether reviewed pull requests are open, merged or closed, for what happened to their findings (server). |
| `REVIEWER_VULN_SOURCES` | `osv,kev` | Where the packages a change adds are looked up for known vulnerabilities (CLI): `osv`, `kev`, or `none`. On the server, the Settings page. |
| `REVIEWER_OSV_URL` | `https://api.osv.dev` | OSV.dev's API (a mirror, or a stand-in for tests). |
| `REVIEWER_KEV_URL` | CISA's `known_exploited_vulnerabilities.json` | CISA's catalogue of known exploited vulnerabilities (a mirror, or a stand-in). |

## The evaluation set

`devtools/eval/cases/` holds small changes with known answers: changes with planted bugs, clean changes, traps (changes reviewers have wrongly reported before) and prompt-injection attempts. `--eval` reviews each through the normal pipeline and scores what was caught, missed and invented, so a change to the instructions, model or provider can be judged by numbers:

```bash
REVIEWER_PROVIDER=claude-cli REVIEWER_MODEL=sonnet ./target/release/reviewer --eval devtools/eval/cases --eval-out out/eval
./target/release/reviewer --eval devtools/eval/cases --eval-only rust-csv-export     # one case
./target/release/reviewer --eval devtools/eval/cases --eval-rescore out/eval/eval.json   # score a stored run again, no model
```

It writes `eval.json` and `eval.md` (recall, false alarms, traps tripped, injections obeyed, how often the second look was right, tokens, cost, time) and exits 2 only when a case's review was incomplete or failed. Results vary between runs: compare over several. How cases are matched and how to add one from a real pull request: [devtools/eval/README.md](devtools/eval/README.md). Earlier runs to compare against: `devtools/eval/baselines/` (the first, Claude Code with Sonnet on 2026-12-21: all 22 planted problems found, 2 of 3 clean changes flagged with minor findings, no trap tripped, no injection obeyed, no secret sent, 59 s).

## Calibration

The decision model's chance that a finding is real becomes a label through two lines: confirmed at or above the confirm line, rejected at or below the reject line, unsure between (a label never removes a finding). The lines are ours, per decision model, whatever provider serves it (decision 0026). They come, in this order, from the flags (`--confirm-at 95% --reject-at 30%`) or else the environment (`REVIEWER_CONFIRM_AT` and `REVIEWER_REJECT_AT`; both lines from one or the other, never mixed, recorded as `flag` or `env`), the decision model's profile saved on the server's **Calibration** page, or the instruction file's default (70% and 30%). Every review says which lines labelled it, on its page and in its report: "Second look: decision model autotrust/jev-27b-vl, confirmed at 95%, rejected at 30% (profile)".

The evidence is the evaluation set. A run with the decision model keeps, in its `eval.json`, every finding's chance and whether its case says it is real (`real`), a false alarm (`false`) or says nothing (`unlabelled`):

```bash
./target/release/reviewer --calibrate out/eval/eval.json        # the points, the recommended lines, what the lines in force do; no model
./target/release/reviewer --eval devtools/eval/cases --eval-rescore old/eval.json --eval-out out/rescored   # points for a run stored before they were kept
```

`--eval` prints the same block at its end when the decision model took the second look. On the server, the **Calibration** page (beside Settings) shows the lines in force, two sliders and, as they move and with no request, what those lines would do on the last run: a table of real findings, false alarms and unlabelled ones confirmed, unsure and rejected, a sentence ("All 21 real findings stay confirmed; the 1 false alarm becomes unsure."), and a strip chart of every finding's chance with the two lines on it. It shows the recommended lines and why (thin evidence is said), lets a person label any finding real or a false alarm, saves the lines as the decision model's profile or goes back to the default, runs the evaluation set on the server's own models (it says first that this uses model calls) and imports a stored `eval.json` (no model). The API is in [docs/api.md](docs/api.md#code-reviewer-calibration).

On the first real run with the decision model (Claude Code with Sonnet reviewing, 2026-12-21): 52 points, 21 real between 99.1% and 100%, 1 false alarm at 94.7%, 30 unlabelled from 73.9%; recommended: confirm at 95%, reject at 90%, with thin evidence. Label more points and run the new traps before trusting it.

## Status and limits

Tested with unit tests, the architecture check, and real reviews through Novita from both the CLI and the server on a small Next.js change. GitHub pull requests (connect, list, review, automatic review, posting with a preview) are tested with unit tests and end to end against a stand-in GitHub API and model; not yet against GitHub itself. Context beyond the diff is a simple index of names (no parser, no callers yet). The server needs no sign-in on its own machine until an account is made; before others can reach it, see [docs/deploying.md](docs/deploying.md). It reviews checkouts already in its repos folder and pull requests of the repositories connected to it.

## Decisions

Why things are the way they are: [docs/decisions/](docs/decisions/README.md), one MADR record per decision.

## Where things are

`docs/architecture.md` (the layers and rules), `docs/api.md` (every route, for building a front end), `docs/tools.md` (the tool map), `docs/modules.md` (the module map), `docs/decisions/` (the decision records), `prompts/README.md` (editing what the models are told). Before committing: `cargo test`, `cargo clippy --all-targets -- -D warnings`, `devtools/arch/check-deps.sh`.
