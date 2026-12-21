---
status: accepted
date: 2026-12-21
decision-makers: the owner (leixdd) decided to reuse an existing `gh` login on 2026-12-21; the implementer (Claude) wrote it up, not yet reviewed by the owner
---

# GitHub access with a token, taken from the environment or the machine's `gh` login

## Context and Problem Statement

The reviewer now reads pull requests from GitHub and posts reviews to them, so the server needs to act on GitHub. The owner does not want to build a GitHub sign-in: the machine the backend runs on usually has the GitHub CLI logged in already, and that login can be used as it is.

## Considered Options

- A GitHub App (installation tokens, webhooks, a bot identity)
- An OAuth sign-in flow in the page, a token per person
- A token only, from an environment variable
- A token from the environment, else the machine's GitHub CLI login (`gh auth token`)

## Decision Outcome

Chosen option: a token from the environment, else the `gh` login. At startup (the server) or per run (the CLI, only for `--pr`), `shared::github::resolve_token` takes the first of `REVIEWER_GITHUB_TOKEN`, `GITHUB_TOKEN`, `GH_TOKEN`, then runs `gh auth token` as a program (arguments as a list, no shell, 5 seconds at most; a missing `gh`, a failure or empty output means not logged in, never an error). The calls go through GitHub's REST API (`api_url` is a setting, `REVIEWER_GITHUB_API_URL`, so GitHub Enterprise or a stand-in for tests can be used) with blocking requests, as the model provider is called. The token is sent only in the `Authorization` header: it is never logged, stored or answered. `GET /api/github` says whether there is one and where it came from (`environment` or `gh`); the startup log says the same.

### Consequences

- Good: No sign-in to build or keep; `gh auth login` on the server's machine is the whole setup.
- Good: One trait (`GitHost`) in `shared/` keeps the tools testable with a fake host, and leaves room for other hosts.
- Bad: The server acts on GitHub as whoever's token it has: posted reviews appear under that account, not a bot, and every user of the server acts with that account's access.
- Bad: A `gh` login is a person's broad token, not one scoped to the repositories connected. A fine-grained token in `REVIEWER_GITHUB_TOKEN` is the narrower choice.
- Bad: The token is read once at startup; a new login needs a restart.

## More Information

The owner's reasons (2026-12-21): the desktop app and the web page are only UIs; the backend is a separate REST API (ADR 0017), and it should use the GitHub login already on its machine rather than scaffold GitHub authentication. A GitHub App would give a bot identity and webhooks; revisit it if the server is deployed for a team (backlog B-11, B-12, B-19). `gh auth token` returns the github.com login; for GitHub Enterprise set `REVIEWER_GITHUB_TOKEN`.
