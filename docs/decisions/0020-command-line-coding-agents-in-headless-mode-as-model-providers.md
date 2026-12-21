---
status: accepted
date: 2026-12-21
decision-makers: the owner (leixdd) chose the providers; the implementer chose how they are run (marked below)
---

# Command-line coding agents in headless mode as model providers

## Context and Problem Statement

Every model call goes through `ChatModel`, and the only implementation was an OpenAI-compatible API paid per call (decision 0005). The owner wants to run reviews on a subscription they already have, on their own machine, instead of per-call API billing (backlog B-31, issue #12). Claude Code and OpenCode both have a headless mode that answers one prompt and exits, on the login already on the machine, the same idea as the `gh` login for GitHub (decision 0014).

## Considered Options

- Keep the API only
- Claude Code headless as a second provider
- Claude Code and OpenCode headless as providers beside the API, chosen when the reviewer starts

## Decision Outcome

Chosen option (the owner, 2026-12-21): Claude Code (`claude -p`) and OpenCode (`opencode run`) in headless mode as options beside the API, for the owner's own use on their own machine. `REVIEWER_PROVIDER` is `api` (the default, unchanged), `claude-cli` or `opencode-cli`; the API key is needed only for `api`, and the API's default model applies only to it.

How they are run (the implementer's choices, not yet reviewed by the owner):

- **The prompt on standard input, never in the arguments.** A request is 30,000 characters or more and holds the diff; arguments show in process listings. The arguments are a list, never a shell. Claude Code takes the harness's own instructions with `--system-prompt=`; OpenCode's `run` has no such flag, so the instructions and the request go as one message, instructions first, after a `---` line.
- **A fresh empty working folder** per call, removed afterwards, so the agent has no repository to read or change.
- **No tools.** Claude Code runs with `--tools ""`, `--strict-mcp-config` (no MCP servers from any config) and `--no-session-persistence`; it has no max-turns flag in the version checked (2.1.353), so none is passed. OpenCode is never given `--auto`, so its permission requests are rejected; a deny-all agent can be named with `REVIEWER_OPENCODE_AGENT` (the README shows one), and `--archived` keeps the runs out of its session lists.
- **A timeout** (600 s by default, `REVIEWER_CLI_TIMEOUT_SECS`) stops the program and everything it started (its own process group).
- **Honest cost.** A subscription has no per-call price, so no cost is worked out from the configured prices: `cost_usd` is null and `prices.from` is `subscription`. The tokens are counted as for the API. The dollar figure the tool itself reports (`total_cost_usd`, or the sum of OpenCode's step costs) is kept apart as `reported_cost_usd` and shown as "reported by the tool", never as a charge. `Usage` records the `provider`; stored usage from before loads as `api`.
- Failures are sentences: the program not found, a non-zero exit with the first 300 characters of its error output or error event, a timeout. An empty reply is a reply with no text, which is asked again as any other.

### Consequences

- Good: reviews can run on an existing subscription with no API key, and nothing above `platform/provider.rs` knows which provider answered, apart from how usage is shown.
- Good: the page and the API say which model source a review used and never show a subscription's tokens as money.
- Bad: a subscription's usage limits can throttle automatic reviews when many pull requests arrive. The control is the limit on reviews running at once on the Settings page (decision 0018).
- Bad: each call starts a program, which is slower than an HTTP request, and the tools' output formats can change between versions; the readers take what they need defensively.
- Bad: OpenCode's default agent may use tools, and its `run` has no switch to turn them off; the empty folder, the rejected permissions and an optional deny-all agent are the safeguards.
- Bad: the login is the machine's. This is for the owner's own machine, not for a server others share.

## More Information

Tested with a fake program runner (the exact arguments and standard input for each tool, their JSON outputs, errors, timeouts) and with harmless real programs (`cat`, `pwd`, `sleep`) for the runner itself. Not yet run end to end against either tool: Claude Code's flags were read from `claude --help` (version 2.1.353), OpenCode's from its source (anomalyco/opencode at a9c4e4f9); the owner will try OpenCode on their machine.

**2026-12-21, the owner's choice of model:** reviews on Claude Code run on Opus at medium effort. With no `REVIEWER_MODEL`, Claude Code is now passed `--model opus` (before, no model flag was passed and it used the session's default), and `--effort medium` (`REVIEWER_CLI_EFFORT`: `low`, `medium`, `high`, `xhigh`, `max`, or `default` for no flag; Claude Code 2.1.353's `--effort`). An explicit `REVIEWER_MODEL` still wins. OpenCode's `run` has no effort flag, so none is passed, and it still uses its own default model when none is set. The second look under Claude Code uses the decision model when there is a key for it (decision 0023). Run end to end on Claude Code once that day (a 32-line change, 4 findings, 8 s).

Not in scope, follow-ups: showing the subscription's remaining limits and when they reset (how to read them is not established); switching the provider from the page while the server runs; a provider per tool (backlog B-04).
