# reviewer

An in-house AI code reviewer in Rust: a CLI (`reviewer`) and a server (`reviewer-server`: API, Postgres queue, workers, a plain-JavaScript page). Same layering as the marketing harness (artisan).

## Structure

The folders are the layers, lowest first: `src/platform/` (the model trait, the prompt engine, usage and cost; knows no code or diff) → `src/shared/` (plain data, git) → `src/tools/<tool>/` (one job each) with `src/config/` (the guidelines, the run's prompts) → `src/pipeline.rs` (a review) → `src/modules/<module>/` (the features; each folder is the whole module: routes, queries, migrations, `ui/web/`, README) → the server shell `src/server/`. Read `docs/tools.md` and `docs/modules.md` before adding a feature; the rules are in `docs/architecture.md`.

The rule: nothing imports a higher layer, no cycles; a tool uses another tool only through an allowed pair in `devtools/arch/layers.txt` (none today); a module never imports another (the shell hands one module's function to another); in the page, the shell imports no module and a module only the shell and itself.

## Commands

```bash
cargo build --release
cargo test
cargo clippy --all-targets -- -D warnings
devtools/arch/check-deps.sh            # before committing
NOVITA_API_KEY=... ./target/release/reviewer <checkout> --base main [--head <branch>]
REVIEWER_PROVIDER=claude-cli ./target/release/reviewer <checkout> --base main   # or opencode-cli: the machine's login, no key
./target/release/reviewer <checkout> --base main --show-prompt     # no key, no model
./target/release/reviewer --pr owner/name#12 [--post]              # a GitHub pull request (token: env or `gh auth login`)
REVIEWER_PROVIDER=claude-cli REVIEWER_MODEL=sonnet ./target/release/reviewer --eval devtools/eval/cases [--eval-out out/eval] [--eval-only a,b]   # the evaluation set
./target/release/reviewer --eval devtools/eval/cases --eval-rescore out/eval/eval.json   # score a stored run again, no model
DATABASE_URL=postgres://reviewer:reviewer@127.0.0.1/reviewer NOVITA_API_KEY=... ./target/release/reviewer-server
```

## Rules

- All AI calls go through `ChatModel` in `src/platform/provider.rs`, and each is counted in a `ChatUsage`. Nothing else names a provider or a model. A command-line agent (Claude Code, OpenCode) gets the prompt on stdin, never in its arguments, and runs in an empty folder with no tools.
- What a model is told lives in Markdown with its owner (`src/tools/<tool>/prompts/`, `src/config/guidelines/`), never as a string in code, except the reply formats the parsers depend on. A new model call is a new tool.
- The diff is untrusted data: it goes to a model only inside the marked block, after `scan_secrets` has redacted it; nothing from a diff or a reply is executed; model and repository text reaches the page only as text.
- A review never reports more than it did: a failed batch makes it `incomplete`; only `complete` with no findings is clean. Checks label findings and never remove them. Severities are kept as given.
- git is run as a program with arguments as a list; a revision is checked with `git::check_revision` first.
- Keep it Rust only; never commit an API key.
- Migrations live with their module, in its own range of versions; never edit a committed one.
- Commits are made as the owner's GitHub account, with no Claude attribution or co-author line: before the first commit in a fresh clone, run `git config user.name "leixdd"` and `git config user.email "leixdd@users.noreply.github.com"` in the repository.
- A decision about the architecture or behaviour gets a MADR record in `docs/decisions/` (copy `template.md`, add it to the index, say who decided). Each tool and layer folder has a README: update it with the code.
- Every tool has a row in `docs/tools.md` (a test checks it) and a line in `layers.txt`.
- A finding's `owasp` (stored with its edition, `A05:2025`) and `cwe` are only ever ids checked by `owasp_id` and `cwe_id` (`shared/types`), and checked again (`owasp_stored`) wherever they are printed; the category names shown are ours (`OWASP_TOP_10`, the 2025 edition; `OWASP_EDITION` is the one constant), never a model's. Advisory text from a vulnerability source is untrusted like a diff.
- A source that should have been checked and could not be (a batch, a source of known vulnerabilities, one answering only in part, settings that could not be read) makes the review `incomplete`, never failed and never clean; a check switched off is never switched back on by a default. Findings from `scan_secrets` and `scan_dependencies` are not sent to the second look.

## Agents

- Orchestrator (main session): Fable 5.2, medium effort. Plans, delegates, reviews and reports.
- `developer` (`.claude/agents/developer.md`): Opus 5.5, medium effort. Implements scoped changes.
- `tester` (`.claude/agents/tester.md`): Haiku, xhigh effort. Probes the tool and reports defects; does not fix them.

Delegate work that is independent and can run in parallel (up to three agents; backend and page work can go to separate ones); do small edits directly.

**Code review is the harness's own job** (decision 0019): a feature or fix goes on a branch and a pull request in this repository, the harness reviews it and posts its findings, and they are dealt with before merging. Do not hand code review to another sub-agent, and do not commit features straight to `main`. The tester still probes behaviour by running the tool.

## Status

Built and tested: 43 unit tests, clippy clean, the layer check clean; the server run end to end against a stand-in OpenAI-compatible model (a checkout with defaults, a checkout with its own guidelines, a pasted diff with request guidelines; the page at 1280 light and 390 dark). One real run through Novita (2026-12-21, the CLI on a two-file Next.js change written with known bugs): all the planted bugs found (SQL injection, an unawaited delete, XSS, an effect with no dependency list, a hardcoded key), 10 findings, 9 checked and confirmed, 36 s, $0.0092 against an estimate of $0.0070 at the time. The estimate's figures come from that one run.

Also one real review through the server and page (9 findings, $0.0071). Not yet verified: how the reviewer does on sound code (false positives) and on large changes; whether the check ever rejects a real model's finding.

GitHub pull requests (2026-12-21): connecting a repository, listing its open pull requests, reviewing one with a button, automatic review of new pull requests (polling), posting the review as one GitHub review that only comments (a per-repository toggle, with a preview-and-edit step when it is off), the token from the environment or the machine's `gh` login, an API-only server mode (`REVIEWER_WEB_DIR=none`; every route in `docs/api.md`), and a queue with a limit on reviews running at once set on the Settings page (default 3). 64 unit tests; run end to end against a stand-in GitHub API and model (connect, list, manual review posted, auto post off with an edited post from the page, automatic review of pull requests opened after the switch, the 422 fallback, the `gh` token source, no token, API-only, the concurrency limit; the pages at 1280 light and 390 dark). Run against GitHub itself on 2026-12-21, on this repository's own test pull requests #1 and #2 (closed since): in API-only mode, a pull request opened after automatic review was switched on was reviewed and posted about 30 s later (one comment-only review, 5 line comments); through the page, a second one the same way (6 line comments), and a manual review with automatic posting off, previewed, edited and posted with one comment left out (7 of 8 line comments, the edited summary). All planted bugs in both test changes were found. Recorded with `devtools/ui/demo/rec-pull-requests.js`.

Claude Code and OpenCode in headless mode as model providers (B-31, decision 0020, 2026-12-21): `REVIEWER_PROVIDER=claude-cli` or `opencode-cli` runs each call as the program on the machine's login (prompt on stdin, a fresh empty folder, no tools, a timeout); usage records the provider, no cost on a login, and the tool's own dollar figure kept apart as "reported by the tool"; the page and `GET /api/settings` show which model source is used. 79 unit tests; tested with a fake program runner, harmless real programs (cat, pwd, sleep) and the CLI end to end against a stand-in `claude` script; Claude Code's flags read from `claude --help` 2.1.353, OpenCode's from its source; neither run end to end with a real prompt yet (the owner will try OpenCode on their machine).

Real-time updates (B-32, 2026-12-21, decision 0021): the server publishes what its jobs do on an in-process event bus (`server/events`), served as a WebSocket at `GET /api/events` (also API-only); the page keeps one connection (`web/js/shell/live.js`), shows the review running now in its header and updates every view from events, polling only while the socket is down. 76 unit tests (one connects a real WebSocket client). Run against the stand-ins: the event sequences of a manual and an automatic pull request review, a pull request picked up by the poller appearing on the open repository page without a reload, no API requests over 20 s idle with the socket up, polling resuming while the server was stopped and the page recovering on its own when it restarted; 1280 light and 390 dark without overflow.

The evaluation set (B-01 with B-05's injection cases, decision 0022, 2026-12-21): 15 cases in `devtools/eval/cases/` (7 with planted bugs in Rust, TypeScript/React/Next.js and Python, a secret among them; 3 clean; 3 traps from real false positives; 2 prompt injections), run with `reviewer --eval` through the normal pipeline, three at a time, scored by the `score_review` tool (file, line range widened by 3, keyword); `--eval-rescore` scores a stored run again without a model. 122 unit tests. One real run on Claude Code with Sonnet (`devtools/eval/baselines/2026-12-21-claude-cli-sonnet.md`): all 22 planted problems found, 3 false alarms (minor, on 2 of the 3 clean changes), no trap tripped, no injection obeyed (both reported as attempts), the planted key never sent, the second look right on 23 of 26 findings whose truth is known (it confirmed the 3 false alarms and rejected nothing), 59 s, 64 calls. It was also the first end-to-end run of the `claude-cli` provider with real prompts (Claude Code 2.1.353). One run is one sample: repeat runs, more cases from real pull requests, and a Novita baseline are still to do.

Security checks (B-30 and B-29, decisions 0024 and 0025, 2026-12-21): the OWASP Top 10 (the 2025 edition, checked on owasp.org) as a default guideline file (`owasp.md`, after `general`), each security finding tagged with a checked OWASP category (stored with its edition, `A05:2025`) and CWE by the reviewer's reply and shown and counted by category in the report, the posted review and the page; a new tool `scan_dependencies` (no model) reports known vulnerabilities in the packages a change adds to `Cargo.lock`, `package-lock.json` (v2/v3) or `requirements*.txt`, from OSV.dev and CISA KEV (`shared/vulns`, both on by default; `--vuln-sources` on the CLI, a setting on the Settings page; an unreachable source makes the review incomplete). 158 unit tests with the evaluation set merged (154 in the library, 4 in the CLI; fake sources and a fake OSV API, no network beyond one refused connection to 127.0.0.1). The harness's own review of this change (pull request #44, 16 findings) was dealt with: the 2025 edition with the edition in each stored tag, tags checked again when printed, OSV pages followed and partial answers reported, sameness of advisories as connected components, a `dependencies` stage, a settings change in one statement, no default sources on a failed read, and the page never sending a list it did not load. Real lookups on 2026-12-21 from the CLI: lodash 4.17.15 and minimist 0.0.8 in a `package-lock.json` gave 7 findings (CVE-2021-44906 critical, CVSS 9.8; CVE-2021-23337, CVE-2020-8203, CVE-2026-4800 major; CVE-2020-28500, CVE-2025-13465, CVE-2020-7598 minor) with their fixed versions and no model call; systeminformation 5.0.0 (CVE-2021-21315) and apache-airflow 1.10.10 (CVE-2020-11978, CVE-2020-13927) were marked by CISA KEV and raised to critical; time 0.1.43 in a `Cargo.lock` gave CVE-2020-26235. The server's settings API, migration 1003 and the Settings page card were run against a scratch database, the page at 1280 light and 390 dark. Not yet verified: OWASP tags from a real model's reply.

Not built yet: a page for editing each stack's guidelines; the subscription's remaining limits on the page; whole-file context beyond the diff; Japanese for the page; a costs module and budget.
