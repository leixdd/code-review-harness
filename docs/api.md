# The API

Everything the reviewer does is behind this API, under `/api`. The web page in `web/` and `src/modules/*/ui/web/` is one front end of it and does nothing the API does not; another (a desktop app, a page served elsewhere) talks to the same routes. Run the server with `REVIEWER_WEB_DIR=none` (or `--web-dir none`) to serve only `/api`.

- Bodies are JSON (`content-type: application/json`). Times are RFC 3339 in UTC. Ids are UUIDs.
- Every error is `{"error": "a sentence a person can act on"}` with a 4xx or 5xx status. An unknown path under `/api` (`/api/` itself included, with or without the page), or a route of a module that is off, is `404 {"error": "no such endpoint"}` for a signed-in caller; for anyone else it is the 401 of every other route. A body that is not valid JSON is `400 "The request body is not the JSON this route expects: it is not valid JSON."`; one with a field missing or of the wrong type is a 400 that says "a field is missing or has the wrong type", with serde's own words in parentheses (at most 160 characters). A body over the limit is a 413 that says the limit: 16 KB for the accounts module's routes (`"The request is too large (over 16 KB)."`), 1 MB for GitHub's webhook, a 4 MB diff for the code reviewer's other routes (`"The request is too large (over 4 MB). Review a smaller change."`), 2 MB for the rest.
- An address with characters a URL may not hold (a raw `<`, `>`, `"` or space: encode them, `%3C`) is a 400 with an empty body: it is refused before any route is looked at.
- Every route needs a signed-in person with the role it names, once the server has an account ([Signing in](#signing-in)); the one GitHub calls needs its signature instead ([Webhooks](#code-reviewer-webhooks)).
- GitHub is reached with one token on the server, taken at startup from `REVIEWER_GITHUB_TOKEN`, `GITHUB_TOKEN`, `GH_TOKEN`, or the server machine's GitHub CLI login (`gh auth token`). A front end never sees it.

## Signing in

The accounts module (decision 0036) and the shell's guard. Accounts are local: a name, a password and a role. The first admin is made on the server's machine, never over HTTP: `reviewer-server account add <name> --role admin` ([deploying.md](deploying.md)).

**While there is no account** the server answers without sign-in, as an admin, and only to its own machine: it refuses to start on an address that is not loopback, and refuses (403) a request that does not come from a loopback address, whose `Host` is not `localhost`, `127.0.0.1` or `[::1]`, or that has a header a proxy adds (`Forwarded`, `X-Forwarded-*`, `X-Real-IP`, `Via`). A proxy on the same machine that adds none of them cannot be told apart ([deploying.md](deploying.md)). The exceptions are `GET /api/health`, answered to anyone, and `POST /api/webhooks/github`, which answers by its signature. **From the first account on, sign-in is always needed**, on a running server too.

**Two ways to be signed in:**

- **An API token**, for scripts and other programs: `Authorization: Bearer rvw_...`. Made on the "Your account" page or by `POST /api/account/tokens`; it has its owner's role, read at each request, and cannot make more tokens.
- **A session cookie**, for a page in a browser: `POST /api/session` sets `reviewer_session` (HttpOnly, SameSite=Strict; behind https `Secure` and named `__Host-reviewer_session`). It ends after 72 hours unused and 30 days in all. A second cookie, `reviewer_device`, only tells the throttle that this browser has signed in before.

**Roles**, each with what the one before may do:

| Role | May |
|---|---|
| `viewer` | read everything but the accounts and the audit log; manage their own password, sessions and tokens |
| `reviewer` | also estimate, start and post reviews, mark findings, dismiss a finding ("Don't flag this here"), send a merge check again |
| `admin` | also repositories and their rules, settings and models, calibration, the budget, guidelines, learnings, notifications, passing a merge check, accounts, the audit log |

Each route below says the role it needs. The open ones: `GET /api/health`, `GET /api/session`, `POST /api/session`, and the page's own files, which hold no data. One route is "Signed": no account opens it, only a signature made with a secret the server shares with GitHub: `POST /api/webhooks/github`.

| Answer | When |
|---|---|
| **401** `"Sign in first."` with `WWW-Authenticate: Bearer` | Not signed in: no cookie or token, or one that ended. Also for an unknown path, so nobody learns which routes exist. |
| **403** | Signed in, but the role is too low (the sentence names the one needed); a request with a cookie, or without any account, that writes and comes from another site's page (`Origin`, `Sec-Fetch-Site`); a route its module did not declare. |
| **429** with `Retry-After` | Too many failed sign-ins. |
| **500** | The accounts could not be read. No data is answered then. |

An open WebSocket is closed (4401) when its sign-in ends, and when that could not be looked at for 60 seconds.

A page of another origin cannot use the cookie; a front end served elsewhere uses a token. Every `/api` answer is `Cache-Control: no-store`.

### `GET /api/health`

Open. To anyone, whatever the `Host`, the address and the headers, also while there is no account. `{"status": "ok"}`: the process answers, and says nothing else. It does not look at the database.

### `GET /api/session`

Open. Whether sign-in is needed and who is signed in: `{"sign_in": true, "account": {"id": "...", "name": "ada", "role": "admin"}, "role": "admin", "notice": null}`. `account` and `role` are null when nobody is; with no account made yet `sign_in` is false, `role` is `admin`, and `notice` says how to make the first one.

### `POST /api/session`

Open. `{"name": "ada", "password": "..."}` → 200 `{"account": {"id", "name", "role"}}` and the cookies, always with a new session id. **401** `"The name or the password is not right."`, the same for an unknown name, a wrong password and a disabled account. **429** with `Retry-After`: after 5 failures on a name, or 20 from an address (an IPv6 /64), the next try waits 30 s, doubling to 15 minutes, forgotten an hour after the last one. A browser that has signed in before is counted by itself (10 free), so strangers cannot lock an owner out. **409** while there is no account.

### `DELETE /api/session`

Role: viewer.

Signs out this session. 204. **400** when asked with a token: revoke that instead.

### `GET /api/account`

Role: viewer.

The caller's own account, with when the password was last changed and how many sessions are open.

### `PUT /api/account/password`

Role: viewer.

`{"current": "...", "new": "..."}`. At least 12 characters, at most 200, not the account's name. 204. Ends every other session and all API tokens at once; the caller's session goes on under a new id (a token that asked ends with the rest). **400** for a wrong current password or a new one refused; **429** after too many wrong ones.

### `DELETE /api/account/sessions`

Role: viewer.

Signs out everywhere, here included. 204. Tokens stay.

### `GET /api/account/tokens`

Role: viewer.

The caller's tokens: `{"tokens": [{"id", "name", "created_at", "expires_at", "expired", "last_used_at"}]}`. Never a token itself.

### `POST /api/account/tokens`

Role: viewer.

`{"name": "nightly report", "expires_in_days": 90}` (`expires_in_days` left out: does not expire) → 201 with `token`, `rvw_` and 64 hex digits, **shown this once**: only its hash is kept. **403** when asked with a token; **409** past 50 tokens.

### `DELETE /api/account/tokens/{id}`

Role: viewer.

Revokes one of the caller's own at once. 204. **404** for another's.

### `GET /api/accounts`

Role: admin.

Every account with its role, whether it is enabled, when it last signed in, and how many sessions and tokens it has.

### `POST /api/accounts`

Role: admin.

`{"name": "rex", "role": "reviewer", "password": "..."}` → 201 the account. A name is 1 to 64 letters, digits and `. _ - @ +`, one person's whatever its case. A role is `viewer`, `reviewer` or `admin`, written exactly so; anything else is a **400**. **409** for a name in use.

### `GET /api/accounts/{id}`

Role: admin.

One account.

### `PUT /api/accounts/{id}`

Role: admin.

Any of `{"role": "viewer", "enabled": false, "password": "..."}`. A new password or disabling ends the account's sessions, tokens and open WebSockets at once; a new role holds from the next request. **409** when it would leave no enabled admin; **400** for a new password of one's own (`PUT /api/account/password` asks for the current one).

### `DELETE /api/accounts/{id}`

Role: admin.

Removes it with its sessions and tokens. 204. The audit log keeps its name. **409** for the last enabled admin.

### `GET /api/audit`

Role: admin.

Who did what, when, to what, newest first. Filters: `who` (a name, or `automatic`), `action` (one of `actions`), `about` (part of the target or the detail), `before` (an entry's id), `limit` (50, at most 200).

```json
{"entries": [{"id": 812, "at": "2026-12-22T05:49:10Z", "actor": "ada", "how": "session", "token": null, "action": "review.posted",
              "target": "review 087f71e8-...", "detail": "https://github.com/ann/shop/pull/2#pullrequestreview-2", "address": "127.0.0.1"}],
 "next": 763, "actions": ["account.added", "..."]}
```

`next` is the `before` of the next page, null on the last. `how`: `session`, `token` (then `token` is its name), `open` (no account existed), `command` (on the server's machine), `sign_in` (somebody trying to), `automatic` (the server by itself). A null `actor` is "not recorded". Entries hold names and ids, never a password, a token, a guideline's text or a diff. No route changes or deletes an entry.

### `GET /api/audit/retention`

Role: admin.

`{"keep_days": null}`: null keeps everything, the default.

### `PUT /api/audit/retention`

Role: admin.

`{"keep_days": 365}` (30 to 3650, or null) → `{"keep_days": 365, "removed": 12}`. Older entries are deleted at once and then hourly; `removed` is null when they could not be deleted now (the value is saved). The change is itself in the log, with the old and the new value, and those entries are never deleted: shortening it leaves a trace for good.

## The shell

The shell's routes: `GET /api/health` above, `GET /api/modules` below, and `GET /api/events`, the live events ([Events](#events)).

### `GET /api/modules`

Role: viewer.

What any front end builds its navigation from.

```json
{"modules": [{"id": "code_reviewer", "enabled": true, "category": "code", "order": 1, "name": "Code reviewer"},
             {"id": "insights", "enabled": true, "category": "general", "order": 2, "name": "Insights"},
             {"id": "costs", "enabled": true, "category": "general", "order": 3, "name": "Costs"}]}
```

## Code reviewer: reviews

### `GET /api/repos`

Role: viewer.

The git checkouts in the server's repos folder that a review may name: `{"repos": ["shop", "api-server"]}`.

### `POST /api/estimates`

Role: reviewer.

What a review would cost and which guidelines it would use. No model is called and nothing is stored.

Request, one of:

```json
{"repo": "shop", "base": "main", "head": "feature/x", "guidelines": "optional text", "checks": true}
{"diff": "diff --git a/x b/x\n...", "guidelines": "optional text", "checks": true}
```

`head` may be left out (the working tree). `checks` defaults to true.

Response:

```json
{"estimate": {"batches": 1, "review_input_tokens": 548, "review_output_tokens": 2600, "check_calls": 4, "check_tokens": 4000, "review_usd": 0.0032, "checks_usd": 0.0025, "total_usd": 0.0057, "up_to_usd": 0.0172, "priced": true, "no_price": null, "checks_by": "chat"},
 "guidelines": {"source": "default", "stacks": ["React"], "defaults": ["general", "react"], "notice": "This repository has no review guidelines of its own ..."}}
```

`guidelines.source` is `request`, `repository`, `repository_override` (guidelines stored on the server for a pull request's repository, [Guidelines](#guidelines)) or `default`; `notice` is set when the defaults are used; `overridden` lists the default files whose override (edited on the server) was used, and `texts` each text sent with its fingerprint (both empty in reviews from before).

For a checkout, the estimate counts the context beyond the diff its review would be given (the checkout is indexed in memory to count it; no model is called): the token figures include it. A pasted diff has none. This route estimates checkouts and pasted diffs only; a pull request's review is indexed at its head commit when it runs (its files read from GitHub), and the CLI's `--pr … --estimate` counts that context the same way.

`estimate.priced` is the one rule for the dollar figures: `true` on the API, where the `*_usd` figures are the estimate; `false` when the server runs on a command-line agent's login (`claude-cli`, `opencode-cli`), where every `*_usd` figure is the number `0` (never null) and means nothing, and `estimate.no_price` says why in a sentence such as `"Runs on the Claude Code login: no per-call price."` (it is `null` on the API). The token figures apply either way. When the checks will use the decision model, `estimate.checks_billed_usd` is what they are expected to be billed, a number on any route, also when `priced` is false and the other `*_usd` figures are 0 (the decision model is billed per call even on a login); it is absent otherwise. A finished review follows the same split, with null where the estimate has 0: see `actual_usd` below.

`estimate.ceiling` (absent when no ceiling is in force; decision 0041) says beforehand whether the server's ceiling would cut the review: `{"limit": {"usd": 0.5}, "outcome": "will_be_cut", "expected": 0.92, "most": 1.6, "files": 120, "last": [{"file": "docs/a.md", "why": "documentation"}], "line": "Will be cut by the ceiling of $0.50: …"}`. `limit` is `{"usd": n}` or `{"input_tokens": n}`, `expected` and `most` (every request at its longest) in the same unit. `outcome` is `likely_all`, `may_be_cut` or `will_be_cut`. `last`: about the files that would not fit, in the order of risk, empty for `likely_all`; which files are left out in the end depends on what the requests before them really use. The estimate uses the models saved on the Settings page, as a review started now would.

The summary of the change (decision 0038) is not in this route's figures: only a repository's rules ask for one, and this route estimates no repository's pull request. The CLI's `--estimate --summary` counts its one request.

`estimate.checks_by` says which model the checks are estimated for: `decision` or `chat`. An estimate stored before this field existed has no `checks_by`, and reads as `chat`. A decision check is estimated at about 650 input tokens, plus a provisional allowance for the checks that reason (15% of them, at 4.6 times the input), at `REVIEWER_CLASSIFIER_PRICE` with no output billed, and at most 2 attempts in `up_to_usd`.

Errors: 400 for both or neither of `repo` and `diff`, a checkout that is not there, a base or head that is not a branch, tag or commit (`"nope" is not a branch, tag or commit in this checkout.` when the checkout has no such revision), guidelines over 20,000 characters, a diff over 4 MB, or text that is no unified diff (`the text given is not a unified diff (no file changes could be read from it)`).

### `POST /api/reviews`

Role: reviewer.

Queues a review of a checkout or a pasted diff. The same body as `/estimates`. Answers `201` with the review (below), `status: "queued"`. Same errors: pasted text that is no unified diff is refused with the same 400 as `/estimates`, before anything is queued or written (a checkout's base and head are read when the review runs).

### `GET /api/reviews`

Role: viewer.

The newest 50, as `{"reviews": [Review], "limits": {…}}` (`limits`: the subscription's, as in `GET /api/settings`), each with `review`, `usage` and `prompts` null (the other keys as below).

### `GET /api/reviews/{id}`

Role: viewer.

One review:

```json
{
  "id": "…", "status": "done", "stage": null,
  "progress": {"batches_done": 1, "batches_total": 1, "checks_done": 1, "checks_total": 1, "guidelines": {…}},
  "request": {"pull": {"repo": "ann/shop", "number": 12}, "repo": null, "base": null, "head": null, "pasted_diff": false, "own_guidelines": false, "checks": true},
  "headline": "Review complete: 1 file reviewed, 2 findings.",
  "review": {"status": "complete", "scope": "pull request #12 of ann/shop: Add search", "files_reviewed": ["app/page.tsx"],
             "findings": [{"id": "f-1", "file": "app/page.tsx", "line": 3, "severity": "critical", "title": "…", "comment": "…", "suggestion": "…" , "source": "review-changes",
                           "check": {"verdict": "confirmed", "confidence": null, "probability": 0.91, "by": "decision", "reason": "…"}, "owasp": "A05:2025", "cwe": "CWE-89"}],
             "skipped": [{"file": "package-lock.json", "reason": "…", "by_design": true}], "dropped": 0, "checked": true, "guidelines": {…},
             "context": {"files_indexed": 212, "symbols": 1430, "pieces": 14, "left_out": 3, "files_left_out": 0, "truncated_tree": false, "seconds": 0.41}},
  "usage": {…}, "actual_usd": 0.0008, "provider": "api", "ran_on": null, "usage_note": null, "prompts": {…}, "error": null,
  "created_at": "…", "started_at": "…", "finished_at": "…",
  "pull": {"repo": "ann/shop", "number": 12, "head_sha": "9f2c…", "html_url": "https://github.com/ann/shop/pull/12"},
  "repository_id": "…", "trigger": "manual", "post": true,
  "posted_at": "…", "posted_url": "https://github.com/ann/shop/pull/12#pullrequestreview-1", "post_error": null, "post_note": null,
  "follows": null, "since_sha": null
}
```

- `status`: `queued`, `running`, `done` or `failed`. `stage` (while running, or where it failed): `fetching` (until the diff is in hand: a fetch that fails, fails here), `splitting`, `dependencies` (only while the packages a change adds are looked up for known vulnerabilities), `indexing` (only when the review is given context beyond the diff: the repository's names and definitions indexed and each batch's unchanged code read), `reviewing`, `checking`, `learnings` (only while findings are compared with what the repository's team dismissed), `summary` (only while the review waits for the summary of the change, which is written beside the stages above), `reporting`. `usage.stages` has the seconds of each stage that ran, `indexing` included.
- `provider` (also in the list, and as `usage.provider`): where the calls went, `api`, `claude-cli` or `opencode-cli`; null until the review has used something. Stored usage from before there was a choice (no `provider` key) is `api`. Any other stored name, an empty one included, is not recognised: it is shown as it was stored, never read as the API.
- `actual_usd` is the cost billed per call: on `api`, `usage.cost_usd`. On a command-line agent's login, which has no per-call price (the review's counterpart of the estimate's `priced: false`), it is null, unless the second look used the decision model, which is billed per call: then it is that cost alone (`usage.classifier_cost_usd`). Null for a provider that is not recognised. A client needs one rule: a number is a charge, null is not.
- On a command-line agent's login: `usage.cost_usd` is null, `usage.prices.from` is `subscription` (both prices 0), and `usage.reported_cost_usd` (and `reported_cost_usd` per tool in `usage.by_tool`) is the dollar figure the tool itself reported, which is the tool's and not a charge. `ran_on` (also in the list) is `"ran on the Claude Code login"` or `"ran on the OpenCode login"`; `usage_note` is a sentence with the tokens used and the tool's figure, e.g. `"It ran on the Claude Code login: 3512 input and 250 output tokens in 2 call(s); $0.0421 reported by the tool, not a charge."`.
- For a provider that is not recognised: `ran_on` is `"provider not recognised: cost not shown"` and `usage_note` says the same with the tokens used; no dollar figure is shown.
- On the API, `ran_on` and `usage_note` are null.
- `review.status`: `complete`, `incomplete` or `nothing_to_review`. Only `complete` with no findings and none dropped is a clean result; `headline` says so in words. When the reviewer proposed at least one finding and every one of them pointed at no line of the diff and was dropped (not when it proposed none: that is a clean result), it says "Review complete: N files reviewed, no findings on its lines; M findings the reviewer proposed pointed at no line of the diff and were dropped. This is not a clean result." ("1 finding … was dropped" for one).
- `review.context` says what context beyond the diff the reviewer was given (decision 0027): `files_indexed` (source files whose names and definitions were indexed), `symbols` (definitions found), `pieces` (pieces of unchanged code given, over every batch), `left_out` (pieces of context left out to stay within the budget), `files_left_out` (source files the index left out: over its limits, not text, or unreadable; 0 in reviews stored before it was counted apart), `truncated_tree` (GitHub listed only part of the repository's files), `seconds` (indexing and reading). When the repository could not be indexed it has `error` (a sentence) and zeros: the review went on without context and is not incomplete for it (the diff was reviewed in full). The key is absent (never `null`) when context was off (`REVIEWER_CONTEXT=off`), for a pasted diff (no repository to read), and in reviews stored before it. A front end shows it as one line: "Context: 14 pieces from 212 indexed files, 3 pieces left out for the size budget, 2 files not indexed." or "Context: none (the repository could not be indexed: …); the diff was reviewed without it." The report and the posted summary carry the same line.
- A finding whose `check.verdict` is `rejected` is a likely false positive: it is kept, never removed. Severities are `critical`, `major`, `minor`, `trivial`, `info`.
- A finding's `source` is the tool that made it: `review-changes` (the model), `scan-secrets` or `scan-dependencies` (a known vulnerability in a package the change adds; never checked a second time). `owasp` is the OWASP Top 10 category of a security finding with its edition, `A01:2025` to `A10:2025` (the 2025 edition), and `cwe` its CWE (`CWE-` and a number); both are null for any other finding and for reviews stored before they existed. The ids are validated when stored and again before a report or a post prints them; the category's name is the front end's to show (the ten names are in `src/shared/types.rs`, `OWASP_TOP_10`). A tag of another form or edition is not shown.
- When a source of known vulnerabilities cannot be reached, answers only in part, or the setting could not be read, the dependency file is in `skipped` with `by_design: false` and a reason starting `known vulnerabilities could not be checked`, and the review is `incomplete`. A `Cargo.lock` package whose source line the diff does not show is listed with `by_design: true` (not looked up).
- `check.by` says which model took the second look: `decision` (the decision model) or `chat` (the chat model; also every check stored before there was a choice). For `decision`, `probability` is the model's chance that the finding is a real problem (0 to 1) and `confidence` is null; the verdict follows from the probability and the tool's lines (today, provisionally: `confirmed` at 0.7 or more, `rejected` at 0.3 or less, `unsure` between). `reason` is the model's own reasoning when it gave some (only in the unsure band), else a sentence built from the numbers. For `chat`, `confidence` is the chat model's own confidence in its verdict and `probability` is absent. A front end shows "91% likely real · decision model" or "90% sure".
- `usage.classifier_by_tool` (present only when the decision model was used) has its calls per tool: `{"check-finding": {"calls", "failed_calls", "calls_without_usage", "prompt_tokens", "completion_tokens"}}` (input tokens are billed; `completion_tokens` is its thinking, not billed); `usage.classifier_model` the model, `usage.classifier_price_per_m` its price (dollars per million input tokens), `usage.classifier_cost_usd` what its calls cost. On the API that cost is also part of `usage.cost_usd` and `actual_usd`. On a command-line agent's login, `usage.cost_usd` stays null and `actual_usd` is the decision model's cost alone (it is billed per call there too), and `usage_note` ends with "The second look used the decision model: $0.0001."; a login review checked with the chat model still has `actual_usd` null. `usage.by_tool` has no `check-finding` entry when the decision model checked.
- `pull` is null unless the review was of a pull request. `pull.head_sha` is the head when it was queued, then the commit that was reviewed. `repository_id` is null once its repository is removed.
- `trigger`: `manual` (asked for) or `auto` (found by automatic review). `post`: whether it is posted when it finishes. `posted_at`/`posted_url` once posted; `post_error` is the sentence when posting failed. `post_note`: a sentence when it was posted but GitHub would not take a part of it as drafted (the one-click fixes, then posted in words; the comments on their lines, then posted in the summary); null when it took everything, and for reviews posted before this was kept.
- A **follow-up** (decision 0029) reviews the commits a pull request got since an earlier review: `follows` is that review's id and `since_sha` the head it covered (a full commit id). Both are null only for a first review and for a review of the whole pull request asked for with `full`; a follow-up that fell back to the whole pull request keeps them, and its `review.follow_up.whole` says why. The worker uses the earlier review only after checking that it is a finished review of the same repository and pull request at `since_sha`; otherwise the follow-up fails with a sentence. Its `review.follow_up`:

  ```json
  {"since": "c1aa…", "head": "c2bb…", "whole": null, "earlier": 3,
   "already_reported": [{"finding_id": "f-1", "review_id": "…", "earlier_id": "f-2"}],
   "lines_changed": [{"review_id": "…", "finding": Finding}],
   "carried": [{"review_id": "…", "finding": Finding}]}
  ```

  - `review.scope` ends with `(the commits c1aaaaa..c2bbbbb)`: the diff reviewed is from `since` to `head` (GitHub's comparison), and the context beyond the diff is read at `head`. When `head` does not descend from `since` (the history was rewritten: a force-push), when the base branch was merged into the pull request since (its merge base with the base branch moved, so the range would hold the base's changes), or when the comparison failed, the whole pull request (its own diff, from its merge base) was reviewed instead: `whole` says why in a sentence, the scope ends with `(the whole pull request again)`, the findings are still matched against the earlier ones (lines not moved), and nothing is said about which earlier lines changed.
  - `already_reported`: this review's findings that an earlier review of the pull request already reported (`review_id` and `earlier_id`: the review and finding that first reported it). The rule is `match_findings`' (docs/tools.md): same file, the earlier line moved through the new commits and within 3 lines (15 after a rewrite), similar title words or a shared CWE/OWASP tag, same source; unsure means new. Every other finding is new. A front end labels each finding "new" or "already reported".
  - `lines_changed`: earlier findings (as they were reported, at the earlier head) whose line the new commits changed or removed (or whose file they deleted), and that this review did not find again: "addressed?". A statement about the lines, never a claim that the problem is fixed.
  - `earlier`: how many earlier findings were compared against (the earlier review's findings not rejected, and those it carried). `carried`: earlier findings not found again whose lines the new commits left as they were, moved to `head`, for the next follow-up (none after a whole review).
  - The headline is the review's as usual (a follow-up with only findings already reported still says how many it found); the report and the posted summary add one line: "Follow-up of the commits since c1aaaaa (now c2bbbbb): 1 new finding, 2 already reported (not repeated), 1 earlier finding whose lines were changed."

- `review.learnings` (decision 0035; left out when the repository has none on, or the review is not of a pull request): which findings are the same kind as one the team dismissed.

  ```json
  {"known": 3, "by": "decision", "failed": 0,
   "matches": [{"finding_id": "f-3", "learning": "<id>", "chance": 0.96, "compared": 1}]}
  ```

  A match is in `review.held_back` with the reason `dismissed`; one that is not there is critical: labelled and posted. `by` is `decision` or `same_title` (no decision model: only the same title and tags match, no `chance`). `compared`: how many learnings the model answered about, a question each; `learning` is the one with the highest chance. `failed` findings could not be compared, and `error` says why; they are not held back as dismissed.

Errors: 404 for an id that is not a review.

`exact_fixes` (on `GET /api/reviews/{id}`; empty in the list, when none was proposed and for a review stored before them): what became of each exact fix the reviewer proposed with a finding (decision 0042), `{"finding_id", "fix", "not_offered"}`. Offered with one click: `fix` is `{"first", "last", "before": […], "after": […]}` (the lines replaced, numbered in the new file, as they are in the diff; the lines in their place, `[]` when they are deleted) and `not_offered` is null. Otherwise `fix` is null and `not_offered` says why, to read after "No one-click fix: "; the text itself is not kept. `after` is a model's text, `before` the author's: show them as text, and make characters that cannot be seen visible in `before`. `review.exact_fixes` has them as stored, with the reason's name in `dropped`: `unreadable`, `not_in_one_hunk`, `not_on_the_finding`, `too_long`, `no_change`, `redacted`, `secret`, `hidden_characters`, `protected_file`, `package_file`, `generated_file`, `line_endings`, `not_code`, `new_address`, `not_confirmed`; more may be added. The finding's `suggestion` in words is there either way.

For a queued review, `GET /api/reviews/{id}` also has `queued_ahead`: how many reviews were queued before it (for one started by hand, without the automatic ones that wait for a limit).

`waiting` (also in the list, and on a pull request's `review`): `{"why", "until", "read_at"}` for a queued automatic review held for the subscription's limit: a sentence, the time it goes on, and when the figure behind it was read; else null. The answer to `POST /api/reviews` and to a pull request's review has `limit_warning`, a sentence, when the subscription is near or past a limit; the review runs all the same.

`models` (on `GET /api/reviews/{id}` and in the list): the models each job used, in one line ("review: claude-cli sonnet (effort high) · check: decision autotrust/jev-27b-vl at api.novita.ai"); null for a review stored before they were recorded. `usage.jobs` has, per job, `{provider, model, effort, base_url, asked, from}`, `from` saying where each value came from (`env`, `saved`, `default`; decision 0032). A second look on a chat model of its own is priced as its provider: `usage.tool_prices` and `usage.other_billed_usd`, which `actual_usd` includes on a login.

`ceiling` (on `GET /api/reviews/{id}`; null in the list, and when the ceiling cut nothing, neither a file nor a second look, and nothing is left from an earlier review): what the review's ceiling cut, or an earlier review's and nothing has reviewed since (decision 0041).

```json
{"line": "Reviewed 40 of 120 files: the ceiling of $0.50 was reached.", "detail": "It used $0.47; …",
 "not_reviewed": [{"file": "docs/a.md", "why": "documentation"}], "can_review_rest": true, "why_not": null}
```

`line` and `detail` are null when this review itself was not cut. `not_reviewed` is whole, riskiest first, each file with why it comes where it does. A review whose ceiling left a file out is `incomplete`, never clean, and the merge check is never `success` until the files are reviewed. When only second looks did not fit, `not_reviewed` is empty, `line` says how many, the status stays as it was, and each such finding has the verdict `not_checked` with that reason. `can_review_rest` and `why_not` (a sentence): whether the request below would review them now. `review.cut` has it as stored (`limit`, `used`, `files`, `reviewed`, `taken`, `left_out`, `unchecked`), and `review.follow_up.not_reviewed` the files an earlier review left out.

`review.limited` (absent when it did not happen): the subscription's limit was reached and the rest of the review was not sent (decision 0039): `{"window": "five_hour", "until": "2026-12-22T09:30:00Z", "files": 37, "unchecked": 2}`. `window` and `until` (when it resets) are null when they were not reported; `files` were not reviewed, each also in `review.skipped`, and the review is `incomplete`; `unchecked` findings had no second look and have the verdict `not_checked`. With `files` 0 every file was reviewed and the status is as without it. `headline` says all of it.

`rest`: true for a review of the files the one it follows left out, at the same commit; its `review.follow_up.rest` is `{"files": [...], "before": 40}` (`before`: the files reviewed before it, 0 when that is not known).

`change_summary` (on `GET /api/reviews/{id}`; null in the list and when none was asked for): the summary of the change (decision 0038).

```json
{"title": "Summary of the change", "none": null, "failed": false, "detail": null,
 "overview": "Adds a search page and the query behind it. …",
 "files": [{"files": ["app/search/page.tsx", "app/db.ts"], "what": "Reads q from the address and shows the matches."}],
 "notes": [{"text": "Not seen by the summary (a lock file (generated))", "files": ["package-lock.json"], "more": 0}],
 "written_by": "Written by a model from the diff, …"}
```

`title` is "Summary of the new commits since abc1234" for a follow-up of the commits since. When there is none, `none` is the sentence saying why, `failed` whether it was to be made and could not be, and `detail` the error. `notes`: what it was not shown, was shown only in part, or says nothing about; `more` files beyond the 20 named. It is a model's text: show it as text. `review.change_summary` has it as stored. It never changes the review's status, findings or merge check. Its call is `usage.by_tool["summarize-changes"]`, its model `usage.jobs.summary`, and the time the review waited for it `usage.stages.summary`: at most 20 s, then the call is given up (`none`: "it was not ready in time"), counted in `usage.by_tool["summarize-changes"].given_up`, and `given_up_note` says that what it used and cost is not known (null when no call was given up; `actual_usd` is then the least it was).

`rules` (on `GET /api/reviews/{id}` and in the list): the repository's review rules in force when the review started, in words ("Review rules: automatic reviews only into main; drafts not reviewed automatically; findings below major not posted."); null when they were the defaults, when there were none, and for a review stored before them. `review.rules` has them whole. `held_back` (on `GET /api/reviews/{id}`; empty in the list): the findings held back from posting, each `{"finding_id": "f-4", "why": "…", "posted_by_hand": false}`: below the repository's minimum severity (decision 0034) or the same kind as one its team dismissed (decision 0035), which is the reason given when both hold; `review.held_back` has the `reason` as in the preview below. They are in `review.findings` like any other, and a follow-up does not count them as already reported unless they were posted by hand.

`second_look` (on `GET /api/reviews/{id}` and in the list): "Second look: decision model autotrust/jev-27b-vl, confirmed at 95%, rejected at 30% (profile)", null when the decision model did not check (or for a review stored before the lines were recorded).

### `POST /api/reviews/{id}/rest`

Role: reviewer.

Reviews the files this review's ceiling left out (`ceiling.not_reviewed`), and any it could not review for another reason, at the same commit, under the ceiling in force now, a new one. Nothing already reviewed is asked again; the free checks (secrets, known vulnerabilities) run on the whole change again, and what an earlier review reported is labelled so and not posted twice. No summary of the change. When it covers them all, it is `complete` and stands for the whole pull request at that head, with what the first part found still counted by the merge check; when its own ceiling is reached, what is left is listed again. No body. Answers `201` with the new review (`rest: true`, `follows`: this one), posted when it finishes as the repository's `auto_post` says. For pull requests only.

Errors, each with a sentence: 404; 409 when nothing was left out, the review is not finished or is not of a connected repository's pull request, a newer review of the pull request finished, one is queued or running, or the pull request has new commits (review those first: the files stay listed there); 400 when GitHub does not have the pull request.

### `GET /api/reviews/{id}/report`

Role: viewer.

For a follow-up it carries the follow-up line, each finding labelled `_new_` or `_already reported_`, and "Earlier findings whose lines were changed". It says the repository's review rules when they are not the defaults, and lists the findings held back from posting apart, each labelled with why; the counts per OWASP category include them, and the heading says so, as in the posted summary.

(When the decision model checked, the report says under the guidelines which model and which lines labelled the findings, and where the lines came from.)

The finished review as Markdown (`text/markdown`). 400 when it has not finished.

### `GET /api/reviews/{id}/post-preview`

Role: viewer.

The words a finished pull request review would be posted with, to show and edit before posting. Nothing is sent.

```json
{"body": "**Review complete: …**\n\nCompared: …",
 "comments": [{"finding_id": "f-2", "path": "app/page.tsx", "line": 3, "body": "**CRITICAL**: …"}],
 "listed_in_body": ["f-31"],
 "held_back": [{"finding_id": "f-4", "path": "app/page.tsx", "line": 9, "body": "**MINOR**: …", "severity": "minor",
                "reason": {"kind": "below_severity", "minimum": "major"},
                "why": "below this repository's minimum severity to post, major"}]}
```

`change_summary` (absent when the review has none): `{"title", "text"}`, the summary of the change as Markdown. It is posted as one folded section of the same review, right after the headline. What the model wrote in it is made inert as in `comments` below; a person's own text in its place is posted as written.

`held_back`: the findings held back (decisions 0034 and 0035), as they would be posted. They are not posted unless their ids are sent in `comments`; `body` says how many there are and why ("Held back, not posted here: …"). `reason` is `{"kind": "below_severity", "minimum"}` or `{"kind": "dismissed", "learning": "<id>"}`; it may gain kinds: show `why`.

A comment (a held-back one too) whose finding has an exact fix also has `fix`: `{"first", "last", "before", "text", "prose"}`: the lines it replaces, what they say now, and the new text of those lines (empty: they are deleted). It is posted after `body` as a block the author applies with one click, on exactly those lines, in a fence longer than any run of backticks in it. `prose` is what the comment ends with instead when it is posted in words; empty when `body` says the fix in words already.

`comments` are one per finding the check did not reject, most serious first, at most 30; the rest are in `body` and named in `listed_in_body`. Mentions (`@name`, `#12`) are broken with a zero-width space, `<` is escaped, links are made inert (`https:` + a zero-width space + `//`, `www` + a zero-width space, `](` written `]\(`) and a heading's `#` gets a `\` in everything the model or the repository wrote (not in a suggestion's fenced block). A title is one line; an unclosed code fence in a comment is closed.

Errors (400, the same as posting): not a pull request review; not finished; failed; already posted.

### `POST /api/reviews/{id}/post`

Role: reviewer.

Posts a finished pull request review to its pull request now, as one GitHub review that only comments (never approves or requests changes). A review is posted at most once. Answers `200` with the review, `posted_url` set.

The body is optional. Empty, the draft is posted as it is. Otherwise:

```json
{"body": "The summary, as the person wrote it",
 "comments": [{"finding_id": "f-2", "body": "The comment, as the person wrote it",
               "fix": {"as": "one_click", "text": "  const start = page * size;"}}]}
```

- `body`, when given, replaces the summary: not empty, at most 60,000 characters. Its line on the merge check, when it stands there as drafted or as the preview showed it, is made true for what is ticked and confirmed now, and said once; one a person changed is left, and none is added.
- `change_summary`: absent, the summary of the change is posted as drafted; `null` or blank, it is left out; text (at most 4,000 characters) replaces it. 400 for a text when the review has none.
- `comments`, when given, are the only line comments posted, with this text: each `finding_id` must be one of the draft's `comments` or `held_back`, at most once, the text not empty and at most 10,000 characters. `[]` posts no line comments. The file and line always come from the stored review, never from the request.
- `fix` of a comment: what to do with its one-click block. Absent, or `{"as": "one_click"}`: posted as drafted (400 for `one_click` on a comment that was drafted without a block). With `text`: posted with that text, which passes the same checks a model's does (400 with a sentence when it does not; nothing is posted). `{"as": "prose"}`: the fix in words. `{"as": "leave_out"}`: only `body`. The lines cannot be changed. 400 for a `text` when the comment has no fix.
- The text is posted as written (it is the person's own words), but for the sentence on held-back findings: a line that starts "Held back, not posted here: " and a number is corrected to count exactly those not posted (and left out when there are none), also when the number was edited. A `body` without it gets none. The ones posted are marked `posted_by_hand` in the review's `held_back`, and a later follow-up counts them as already reported.
- A review whose repository was removed can still be posted this way (a person chose it); only posting by itself stops when the repository is removed.
- Two requests for the same review never both post: the guard for the review is taken before its row is read and checked.
- If GitHub refuses a review that has one-click blocks, it is posted once more with every fix in words, each comment on its finding's line. If GitHub refuses the line comments of that, or of one without blocks (a line it does not show), the review is posted once more with every comment in the summary under its `path:line`. The answer's `post_note` says which.

Errors: 400 for any of the preview's reasons, a bad edit (each a sentence naming the comment), or a post already under way; 502 with the sentence when GitHub refused or could not be reached (the sentence is also stored as `post_error`, and the review can be posted again).

## Code reviewer: settings

### `GET /api/settings`

Role: viewer.

How many reviews may run at the same time, the queue now, and (read-only) which model the server uses:

```json
{"max_concurrent_reviews": 3, "running": 2, "queued": 5,
 "vulnerability_sources": ["osv", "kev"],
 "known_vulnerability_sources": [
   {"id": "osv", "name": "OSV.dev", "about": "OSV.dev: gathers the GitHub Advisory Database, RustSec, PyPA and npm advisories", "covers": "crates.io, npm and PyPI packages: ..."},
   {"id": "kev", "name": "CISA KEV", "about": "CISA KEV: marks vulnerabilities known to be exploited", "covers": "marks a vulnerability another source found as exploited in the wild, ..."}],
 "provider": "api", "model": "deepseek/deepseek-v4.1-flash",
 "model_source": "deepseek/deepseek-v4.1-flash through the OpenAI-compatible API, paid per call",
 "check_with": "decision", "check_sent_to": "api.novita.ai",
 "check_source": "second look: the decision model at api.novita.ai (the finding and the lines it points at are sent there)"}
```

`vulnerability_sources` are the sources the packages a change adds are looked up in for known vulnerabilities (empty: the check is off); `known_vulnerability_sources` lists every source this server knows, with a line on what it is and what it covers. A review uses the list as it is when the review starts.

`ceiling` is what one review may use, every model call counted (decision 0041): `{"in_force": {"max_cost": 1.0, "max_input_tokens": 1000000}, "from": {"max_cost": "default", "max_input_tokens": "default"}, "saved": {"max_cost": null, "max_input_tokens": null}, "default": {…}, "applies": "max_cost", "line": "A review may use up to $1.00."}`. `max_cost` (US dollars) holds for a review whose model has a price per call, `max_input_tokens` for one on a command-line agent's login; `applies` names the one that holds now. 0 is no ceiling. `from` is `env`, `saved` or `default`. A repository's own (`rules`) goes over both, 0 included: both are an admin's to set, so neither guards against the other.

`provider` is `api`, `claude-cli` or `opencode-cli`; `model` is null when a command-line agent uses its own default; `model_source` says it in words. `check_with` is the model that takes the second look at each finding, `decision` or `chat`; `check_sent_to` is where the finding and the lines it points at are sent for it when that is not where the reviews already go: the decision endpoint's host; the check's own API's host (its base URL, else the API's) unless the review is on that API at the same host and port; or "the Claude Code login" (or OpenCode's) when the check has its own command-line agent and the review is not on it; null when the check runs where the review does; `check_source` says it in words. All of these are as a review started now would have them: the server's environment, the stored models per job, the defaults.

`models` is every job's model in one line (`"review: api deepseek/deepseek-v4.1-flash (effort low) at api.novita.ai · check: decision autotrust/jev-27b-vl at api.novita.ai"`), and `job_models` says, per job, what is in force and where each value comes from (decision 0032):

```json
"job_models": {
  "jobs": [
    {"job": "review", "about": "Reviews each batch of the diff …", "env_prefix": "REVIEWER_REVIEW",
     "providers": ["api", "claude-cli", "opencode-cli"], "default_provider": "api",
     "in_force": {"asked": "api", "provider": "api", "model": "deepseek/deepseek-v4.1-flash", "effort": "low",
                  "base_url": "https://api.novita.ai/openai/v1",
                  "from": {"provider": "default", "model": "default", "effort": "default", "base_url": "default"},
                  "line": "api deepseek/deepseek-v4.1-flash (effort low) at api.novita.ai"},
     "saved": null, "fixed": [], "fixed_by_provider": {"api": [], "claude-cli": [], "opencode-cli": []}, "problem": null},
    {"job": "check", "providers": ["auto", "decision", "chat", "api", "claude-cli", "opencode-cli"], "default_provider": "auto", "…": "…"},
    {"job": "summary", "providers": ["chat", "api", "claude-cli", "opencode-cli"], "default_provider": "chat", "…": "…"},
    {"job": "reply", "providers": ["chat", "api", "claude-cli", "opencode-cli"], "default_provider": "chat", "…": "…"}],
  "providers": [
    {"name": "api", "efforts": ["minimal", "low", "medium", "high", "default"], "takes_base_url": true,
     "default_model": "deepseek/deepseek-v4.1-flash", "default_base_url": "https://api.novita.ai/openai/v1", "installed": null},
    {"name": "claude-cli", "efforts": ["low", "medium", "high", "xhigh", "max", "default"], "takes_base_url": false,
     "default_model": "opus", "default_base_url": null, "installed": true},
    {"name": "opencode-cli", "efforts": [], "…": "…", "installed": false},
    {"name": "decision", "efforts": [], "takes_base_url": true, "default_model": "autotrust/jev-27b-vl", "…": "…"}]}
```

- `in_force.asked` is what was asked for (`auto`, the check's only, is the decision model when there is a key for it, else the review's model; `chat`, the check's, the summary's or the reply's, is the review's model); `provider` what it resolves to. `effort` is null when none is sent. `from` says where each value comes from: `env` (a flag or environment variable, the job's own such as `REVIEWER_REVIEW_MODEL` or an older one such as `REVIEWER_MODEL`), `saved` (stored here) or `default`.
- `saved` is the stored choice (`{provider, model, effort, base_url}`, each optional) or null. `fixed` lists the values the server's environment sets, which cannot be changed here; `fixed_by_provider` the same for each provider a person may choose.
- `problem` is why the job cannot run, as a sentence (most often: no key in the environment for its base URL); null when it can. A review that needs it fails with that sentence; for the `summary` job, reviews are complete without a summary instead; for `reply`, a reply is left unanswered and says why.
- `installed` is whether a command-line agent's program was found on the server's machine (null for the others).
- Never a key: keys come only from the server's environment.

When the stored choice cannot be read, `job_models` is `{"error": "<sentence>"}`.

`limits` is what is known of the Claude subscription's limits (decision 0039), and `hold_auto_at_percent` the share that holds automatic reviews (null: off):

```json
"hold_auto_at_percent": 80,
"limits": {
  "provider": "claude-cli", "applies": true, "reported": true, "read_at": "2026-12-22T07:04:51Z", "extra_usage": false,
  "windows": [
    {"window": "five_hour", "label": "5-hour limit", "used_percent": 84, "resets_at": "2026-12-22T09:30:00Z",
     "reset_since": false, "status": "allowed", "read_at": "2026-12-22T07:04:51Z"},
    {"window": "seven_day", "label": "7-day limit", "used_percent": 34, "…": "…"}],
  "hold": {"why": "The Claude subscription's 5-hour limit is 84% used; automatic reviews wait from 80%.", "until": "2026-12-22T09:30:00Z", "read_at": "2026-12-22T07:04:51Z"},
  "problem": null,
  "warning": "… A review started by hand still runs, and may fail if the limit is reached.",
  "note": "Other use of the same Claude login counts too, …"}
```

- Read from the output of reviews that ran on Claude Code; nothing is asked only to read them. `read_at` says how old a figure is. `provider` is the review job's; `applies` is true when it is `claude-cli`, the only one automatic reviews are held for. OpenCode reports no limits, and `note` says so.
- `reported` false: Claude Code has not said (an older version, or no review yet); `windows` is empty. `used_percent` (rounded down), `resets_at` and `status` (`allowed`, `allowed_warning`, `rejected`) are null when not reported: never read null as 0.
- `reset_since` true: the window has reset since, so its share is not known.
- `window` can be a name not listed here (`monthly`): its `label` is that name ("monthly limit"), and its share holds nothing.
- `problem`: a sentence when the stored reading cannot be read, so nothing is held until a review brings a new one; else null.
- `hold` is why automatic reviews wait now, until when, and when that figure was read, else null; `warning` what to know before starting one by hand, else null. `extra_usage`: calls run past the limits, on extra usage.

More than `max_concurrent_reviews` wait in the queue, oldest first, and start as others finish.

### `PUT /api/settings`

Role: admin.

Request: `{"max_concurrent_reviews": 4}`, a whole number from 1 to 16, and/or `{"vulnerability_sources": ["osv", "kev"]}`, a list of known source ids (`[]` turns the check off), and/or `{"job_models": {"review": {"provider": "claude-cli", "model": "sonnet", "effort": "high"}, "check": null}}`, and/or `{"max_cost": 0.5, "max_input_tokens": 500000}` (the ceilings for a review: from 0.001 to 10,000 US dollars, from 1,000 to 1,000,000,000 input tokens; 0: none; `null`: the default; one the environment sets is stored but not used); only the keys given change, all are checked first, and they are written together (all or nothing). Answers the same as `GET`. The limit applies to the next review that starts (reviews already running are never stopped); the sources, the ceilings and the models per job to the next review that starts (a running review keeps what it started with).

`job_models` stores, per job given, its `provider` (required; one of the job's `providers`), `model`, `effort` and `base_url` (each optional; empty means the default), replacing what was stored for that job; `null` removes it (back to the environment's values and the defaults); jobs not given keep theirs. Each is checked as a review would use it, against the server's environment, and refused with a sentence: an unknown provider or job; `decision` for the review or the summary job; an effort the provider does not take; a base URL for a provider that has none, one that is not `https` (`http` to this machine is taken only from the server's environment, never stored), or one with a user name or password; a command-line agent not installed on the server's machine; a value the server's environment fixes; a base URL no key in the environment is given for (a key is only sent to the host and port it was given for, so a stored base URL can only name a place the server's environment already gave a key for: never a new host, nor an internal, loopback, link-local or metadata address the operator did not configure; `"No key in the environment is given for 127.0.0.1:9102 (the check job's base URL): keys are only sent to the place they were given for. Set REVIEWER_CHECK_BASE_URL=http://127.0.0.1:9102/v1 and REVIEWER_CHECK_API_KEY in the environment."`); any key (`api_key` and the like: `"Keys are never stored: …"`). With `auto` or `chat`, a job (the check; the summary, for `chat`) runs on the review's model with its effort and base URL, and one of these given with it is refused with a sentence, not ignored. A changed base URL receives the redacted diff and the findings.

`{"hold_auto_at_percent": 80}`, a whole number from 1 to 100, keeps automatic reviews queued while a window of the Claude subscription is at least that full, until it resets; `null` switches it off. It applies at once, to queued reviews too. Whatever it is, they wait when Claude Code said a limit is reached and gave its reset time.

Errors: 400 with a sentence for anything else (an unknown source: `"nvd" is not a known vulnerability source; the known ones are osv, kev.`; none of the keys given).

## Code reviewer: GitHub repositories

### `GET /api/github`

Role: viewer.

Whether the server can reach GitHub, and how it got its token (never the token):

```json
{"configured": true, "source": "gh"}
```

`source` is `environment` (one of the variables), `gh` (the GitHub CLI's login on the server's machine) or null. When `configured` is false, connecting repositories and reviewing pull requests do not work: log in on the server's machine with `gh auth login`, or set `REVIEWER_GITHUB_TOKEN`, then restart the server.

### `POST /api/repositories`

Role: admin.

Connects a repository after checking the server's token can see it.

Request: `{"url": "owner/name"}` or `{"url": "https://github.com/owner/name"}` (a trailing `.git` or `/` is fine). Answers `201` with the repository:

```json
{"id": "…", "full_name": "ann/shop", "auto_review": false, "auto_since": null, "auto_post": true,
 "last_polled_at": null, "last_error": null, "replies_error": null, "created_at": "…", "reviews": 0, "review_new_commits": true, "auto_paused": null, "ceiling_note": null,
 "rules": {"base_branches": [], "skip_drafts": true, "skip_bots": false, "ignore_paths": [], "min_severity": null, "fail_check_at": null, "summary": false, "one_click_fixes": true, "answer_replies": false,
           "max_cost": null, "max_input_tokens": null}}
```

`replies_error`: why the replies to its review comments could not be read at the last try; null when they could, or when `rules.answer_replies` is off.

`rules`: its review rules (decision 0034), always whole; these are the defaults. See `PUT /api/repositories/{id}`.

`ceiling_note`: the sentence saying that the ceiling in `rules` holds nothing back now, because it is in the unit that does not apply to the reviews' model (`max_input_tokens` for a priced one, `max_cost` on a login), and which one applies instead; null when it applies or none is set. Always null in the answer that connects a repository.

`auto_paused`: with automatic review on, the sentence saying why nothing is queued automatically now (the costs module's monthly budget is spent and set to `pause_auto`, [Costs](#costs)); null otherwise, and always null with the costs module off. While it is set the poller does not look at the repository, so `last_polled_at` stays as it was; a pull request opened meanwhile is reviewed at the first look once it is null again.

Errors: 400 for an address that is not a GitHub repository, GitHub not connected, or a repository GitHub does not have or the token cannot see (GitHub's own reason in the sentence: bad token, no access, rate limit); 409 when it is connected already (names compare without case).

### `GET /api/repositories`

Role: viewer.

`{"repositories": [Repository]}`, by name.

### `GET /api/repositories/{id}`

Role: viewer.

One repository. 404 when there is none.

### The merge check

With `rules.fail_check_at` set (decision 0037), the server sets a commit status named `reviewer` on the head of each pull request it reviews: `pending` when the review is queued; then, on the head it covered, `success` (complete, nothing at or above the line), `failure` (something is) or `error` (the review failed, was incomplete, or followed an incomplete one without reviewing the whole again; also while files a ceiling left out are not reviewed). Its link is the posted review, when there is one.

- **Withdrawn findings** (decision 0043) are counted like any other until an admin confirms the withdrawal; then the description ends with "; 1 withdrawn, confirmed by a person".
- **Counted:** findings the second look did not reject, also those held back below the minimum severity, but not those held back as a kind dismissed before in the repository (decision 0035), unless a person posted one by hand; critical findings the second look did not reject, secrets and known vulnerabilities always. A finding an earlier review posted and that was dismissed since still counts until the check is passed or the whole pull request is reviewed again. For a follow-up also the earlier findings whose lines have not changed; one whose lines changed and that was not found again no longer counts. An earlier finding found again on unchanged lines still counts when it is now doubted or graded lower, at the graver of the two severities.
- `check` on `GET /api/reviews/{id}`, null when there is none (the check off, no pull request) and always null in the list:

  ```json
  {"state": "failure", "description": "1 finding at or above major (1 from earlier commits)", "context": "reviewer",
   "fail_at": "major", "sha": "c2bb…", "set_at": "…", "send_error": null, "shown_for": null,
   "passed": null, "can_pass": true, "later_review": false,
   "earlier": [{"review_id": "…", "severity": "major", "file": "app/db.ts", "line": 12, "title": "…"}], "dismissed": 0}
  ```

  `set_at`: when GitHub took it; `send_error`: why it did not (a token that may not write statuses, say). `shown_for`: another pull request with the same commit whose worse check GitHub shows instead. `passed`: `{"at", "reason", "by"}` when a person passed it. `later_review`: a later review of the same commit decides it now. `earlier`: the counted findings of earlier reviews. `dismissed`: how many of this review's findings at or above the line do not count because their kind was dismissed; the description says it too ("No findings at or above major; 1 dismissed finding not counted"). For a review that ended before the check was switched on: only `state` (null), `context`, `fail_at` and `sha`; it can be set with the request below.
- `check` on a pull request's newest review in `GET /api/repositories/{id}/pulls`: `{state, description, send_error, shown_for, passed}` or null.
- Failing to set it never fails a review. No answer, a 5xx or a rate limit (a 429, or GitHub's 403 for one) is tried twice more, after the seconds `Retry-After` names (or until the limit starts again), else after 5 and then 30; a wait over 120 seconds is not waited for. Any other refusal is not tried again by itself. What stopped it is `send_error`.
- `follow_up` may have, for this: `still_open` (`{review_id, finding, unposted?, same_as?}`: earlier findings that still stand though the other lists do not show them so), `unposted_changed` (severities of held-back earlier findings whose lines changed) and `earlier_incomplete`; each absent when empty.

### `POST /api/reviews/{id}/check`

Role: reviewer.

Works the check out again at the repository's `fail_check_at` now and sends it, one try. Answers the review; `check.send_error` says when GitHub refused again. Errors: 404; 400 when the review is of no pull request or the check is off; 409 while it is queued or running, or when a later review is of the same commit.

### `POST /api/reviews/{id}/check/pass`

Role: admin.

`{"reason": "a false alarm: the query is parameterised"}`: a person passes the failing check. The status becomes `success`, "Passed by hand. It was: …"; the reason (required, at most 300 characters) is kept in `check.passed` and not sent to GitHub. For this review's commit only: new commits, or another review of the same one, are judged anew. Who passed it is kept (`check.passed.by`, null when not recorded), and the audit log has it (the review and pull request, and that a reason was given, not the reason). Answers the review. Errors: 404; 400 for no reason or a long one; 409 when nothing is failing, while the review runs, or when a later review is of the same commit.

### Replies to review comments

With `rules.answer_replies` on (decision 0043), a reply on GitHub to one of the harness's own review comments is read, and answered in its thread, or the finding is withdrawn. Answered are the pull request's author and the people of the repository, those GitHub calls `OWNER`, `MEMBER` or `COLLABORATOR` (which does not say that they can write to it); never a bot, never the harness itself, nothing in a resolved thread or on a closed pull request, and each reply once (one edited later is not read again). After 3 answers in a thread, or 10 replies of a pull request read by the model within an hour, it says once that a person should take over. While the month's budget is spent with `pause_auto`, or automatic reviews wait for the subscription's limit, replies wait too. With the repository's `auto_post` off every answer is a draft.

Withdrawn is a finding only when the model quotes a reason that is in the code or in a person's message and, with the check job on, the decision model agrees. A critical finding, a secret and a known vulnerability are never withdrawn by it. A withdrawn finding is not repeated by follow-ups while its lines stay as they are, and **still counts for the merge check until an admin confirms it**.

### `GET /api/reviews/{id}/replies`

Role: viewer.

```json
{"on": true, "held": null,
 "replies": [{"id": "…", "finding_id": "f-1", "author": "ann", "body": "It is checked above.", "url": "https://github.com/…#discussion_r12", "written_at": "…",
              "status": "answered", "why": null, "decision": "withdraw", "reason": "…", "evidence": "…",
              "answer": "**Withdrawn.** …", "answer_url": "https://github.com/…#discussion_r13", "answered_at": "…", "handled_by": null}],
 "withdrawn": [{"finding_id": "f-1", "first": {"review_id": "…", "finding_id": "f-1"}, "file": "src/a.rs", "line": 12, "title": "…", "severity": "major",
                "reason": "…", "evidence": "…", "after": "ann", "url": "https://github.com/…#discussion_r13", "sent_by": null, "withdrawn_at": "…",
                "confirmed_at": null, "confirmed_by": null, "counts": true}]}
```

- `status`: `waiting`, `working`, `posting`, `answered`, `draft` (for a person to send), `nothing` (it needs no answer), `skipped` (not one to answer), `dropped`, `failed`. `why` says why not, in words, or what the last try failed with. A reply that cannot be read or answered is tried 3 times and then `failed`; an answer that cannot be posted is tried 3 times and then a `draft`, for a person to send. GitHub's rate limit is waited out and is no try, for a day at most. `held`: why waiting replies wait, or null.
- `decision`: `answer`, `withdraw`, `nothing`, `take_over`. `reason` is set only for a withdrawal, `evidence` what it stands on. `handled_by`: the person who sent or dropped a draft; null when nobody did.
- `withdrawn`: every withdrawn finding this review knows of; `finding_id` is null for one an earlier review reported and this one did not find again. `counts`: the merge check still counts it. A finding found again on changed lines is no longer in it.
- `body`, `answer`, `reason` and `evidence` are other people's or a model's text: show them as text.

404 for no such review.

### `PUT /api/replies/{id}`

Role: reviewer.

`{"text": "…", "withdraw": false}`: changes a draft. `text`: at most 10,000 characters, posted as written. `withdraw: false` makes a withdrawal an answer only; an answer cannot be made a withdrawal. Answers the reply. Errors: 400 for an empty or long text or an unknown key; 404; 409 when it is not a draft any more.

### `POST /api/replies/{id}/send`

Role: reviewer.

Posts the draft in its thread, with the same optional body. Answers the reply, `answered`, with `handled_by`. Errors as above; 409 also when somebody else is sending it; 502 when it was not posted, with why: refused by GitHub, or the thread is resolved or gone, it is a draft again; with no response, or a rate limit, it stays `posting` and is tried again. An answer an earlier try posted, its response lost, is found in the thread and not posted twice (`answer` is then what is there). For a withdrawal 409 also when a later review found the finding again on changed lines: send it with `withdraw: false`, or drop it.

### `POST /api/replies/{id}/drop`

Role: reviewer.

`{}`: the draft is not posted and the reply is not answered. Errors: 404; 409 when it is not a draft.

### `POST /api/reviews/{id}/findings/{finding}/withdrawal/confirm`

Role: admin.

`{}`: a person agrees that a withdrawn finding does not hold. The merge check no longer counts it and is worked out and sent again for this review and the pull request's newest. There is no way back but a new review of the whole pull request. Answers `{"withdrawn": […]}` as above. Errors: 404 for a finding that is not withdrawn; 409 when it is confirmed already.

### `PUT /api/repositories/{id}`

Role: admin.

Changes its settings; only the keys given change.

```json
{"auto_review": true, "auto_post": false, "review_new_commits": true,
 "rules": {"base_branches": ["main", "release/*"], "skip_drafts": true, "skip_bots": true,
           "ignore_paths": ["dist/**", "*.snap"], "min_severity": "major", "fail_check_at": "critical", "summary": true, "one_click_fixes": true, "answer_replies": true, "max_cost": 0.5}}
```

- `auto_review`: review each pull request opened from now on, once, as soon as the server sees it (every `REVIEWER_POLL_SECS`). Switching it on sets `auto_since` to now; pull requests opened before get no first review. Off clears `auto_since`. With `review_new_commits` on, new commits on any pull request reviewed here are reviewed, also on one opened before `auto_since` (see below).
- `review_new_commits` (on by default; it acts only while `auto_review` is on): when a pull request reviewed here (by hand or automatically) has a head other than the one its newest finished review covered, a follow-up of the commits since is queued (`trigger: "auto"`), never while a review of it is queued or running; commits that arrive meanwhile are reviewed once, at the newest head, after it. A head whose newest review failed is not tried again on every look (the next commit is). Not limited by `auto_since`: a pull request opened before automatic review was switched on and reviewed by hand gets follow-ups too. Off: new commits are reviewed only with Review again.
- `auto_post` (on by default): each review of its pull requests, asked for or automatic, is posted when it finishes. Off: a finished review waits to be posted with `POST /api/reviews/{id}/post`. A review takes the setting as it is when the review is queued.
- `rules`: the review rules; only the keys given change, and all are checked before anything is written; the whole request is written or none of it.
  - `base_branches`: automatic review, first reviews and follow-ups, takes only pull requests into a branch one of these patterns matches whole; `[]`: every branch.
  - `skip_drafts` (on by default), `skip_bots` (off by default; GitHub's user type `Bot`, not the name): automatic review leaves those. A draft that becomes ready is taken on the next look.
  - `ignore_paths`: files not sent to the model, in every review, manual ones too. They are in `review.skipped` with `by_design: true` and the reason "ignored by this repository's review rules (dist/**)"; secrets and known vulnerabilities in them are still reported.
  - `min_severity`: `critical`, `major`, `minor`, `trivial`, `info` or `null` (post everything). Findings below it are held back from posting (`held_back` on the review), in every review; secrets and known vulnerabilities never are.
  - `fail_check_at`: `critical`, `major`, `minor` or `null` (off, the default). The merge check: a commit status named `reviewer` on the reviewed head that fails when a finding is at that severity or above ([below](#the-merge-check)). Set whether or not reviews are posted.
  - `summary` (off by default): each review adds a short summary of the change, one more model call (decision 0038): `change_summary` on the review, and a folded section of the post.
  - `max_cost` (US dollars), `max_input_tokens` (for a review on a login): this repository's own ceilings for a review (decision 0041). `null` (the default): the server's; 0: none; the same ranges as in `PUT /api/settings`.
  - `one_click_fixes` (on by default): the reviewer is asked for an exact fix where one is possible, and those that pass the checks are posted as a block the author applies with one click (decision 0042). Off: nothing is asked for, and every fix is in words.
  - `answer_replies` (off by default): replies to the harness's review comments are read and answered ([below](#replies-to-review-comments), decision 0043). Off, neither GitHub nor a model is asked anything for them. Replies written before it was switched on are not answered.
  - Patterns: `*` is any run of characters but `/`, `?` one of them, `**` as a whole part between slashes any number of folders (`dist/**`, `src/**/gen.ts`); every other character is itself. A path pattern with no `/` matches the file's name in any folder; a leading `/` means the repository's root. At most 100 per list, 200 characters each; blanks and repeats are left out.
  - `ignore_paths`, `min_severity`, `fail_check_at`, `summary`, `one_click_fixes` and the ceilings are read when a review starts; `base_branches`, `skip_drafts` and `skip_bots` when the server looks for pull requests to queue, and a manual review is never held to those. `answer_replies` is read when a reply is seen, when its turn comes and before anything is posted; it holds for the comments of every posted review, manual ones too.

Answers `200` with the repository. Errors: 400 when no key is given, a value is not true or false, or a rule is not usable (a sentence naming the pattern or value; an unknown key in `rules` too); 404. Publishes `repository.changed`.

### `DELETE /api/repositories/{id}`

Role: admin.

Removes it: `204`. Its reviews are kept (their `repository_id` becomes null). Its queued reviews fail, in the same transaction, with `error` "The repository was removed before this review ran."; one already running finishes but is not posted by itself (`post_error`: "The repository was removed, so the review was not posted."). Once the transaction is committed it publishes `repository.changed`, `review.failed` for each queued review it failed, and one `queue.changed`. 404 when there is none.

### `GET /api/repositories/{id}/pulls`

Role: viewer.

**Changed with the review rules (decision 0034):** drafts used to be left out and are now listed with `draft: true`. A client that took every pull request here to be ready for review must filter or label on `draft`.

Its open pull requests from GitHub now, drafts included (`draft: true`), newest first, each with its newest review here:

```json
{"repository": Repository,
 "pulls": [{"number": 12, "title": "Add search", "author": "ann", "author_is_bot": false, "draft": false, "head_sha": "9f2c…", "base_ref": "main", "head_ref": "feature/search",
            "html_url": "https://github.com/ann/shop/pull/12", "created_at": "…", "updated_at": "…",
            "review": {"id": "…", "status": "done", "headline": "…", "head_sha": "9f2c…", "trigger": "auto", "post": true,
                       "posted_at": "…", "posted_url": "…", "post_error": null, "error": null, "stale": false, "check": null},
            "reviews": [PullReview], "auto_skipped": []}]}
```

`auto_skipped`: with automatic review on, the rules that keep it from a pull request its next look would otherwise take, each `{"rule": "draft" | "base_branch" | "bot_author", "why": "base branch not in the rules"}`; empty for one it takes, or would not take anyway (reviewed with no new commits, opened before automatic review was switched on). Such a pull request can be reviewed with the request below.

`review` is null when the pull request has none. `stale` is true when the pull request has new commits since that review. `reviews` is every review of it here, oldest first (the first review, then follow-ups), each a `PullReview`:

```json
{"id": "…", "status": "done", "created_at": "…", "trigger": "auto", "head_sha": "c2bb…", "follows": "…", "since_sha": "c1aa…", "rest": false, "not_reviewed": 0,
 "headline": "…", "follow_up_counts": {"new": 1, "already_reported": 2, "lines_changed": 0, "whole": null},
 "post": true, "posted_url": "…", "post_error": null, "error": null}
```

`follows` and `since_sha` are null only for a first review and for one asked for with `full: true`; a follow-up that fell back to the whole pull request keeps them, and its `follow_up_counts.whole` holds the reason. `follow_up_counts` (numbers, not the arrays of a review's `follow_up`) is null for a review that is no follow-up, and until a follow-up has finished. `rest`: it reviews the files the one it follows left out, at the same commit. `not_reviewed`: how many files a ceiling left out and nothing has reviewed since. The list carries no findings' text.

Errors: 404; 502 with the sentence when GitHub refused or could not be reached.

### `GET /api/repositories/{id}/pulls/{number}/reviews`

Role: viewer.

`{"number": 12, "reviews": [PullReview]}`: every review of that pull request here, oldest first, without asking GitHub (also for a pull request no longer open). 404 for no such repository or a number that is not a positive integer.

### `POST /api/repositories/{id}/pulls/{number}/reviews`

Role: reviewer.

Queues a review of the pull request now (the Review and Review again buttons). When a review of it has finished here before, it is a follow-up of the commits since the head the newest finished one covered (`follows`, `since_sha`; that review is chosen in the same transaction and under the same per-pull-request lock as the check that none is queued or running); `"full": true` reviews the whole pull request instead (Review whole again). Whether it is posted when it finishes is the repository's `auto_post` at this moment.

Request (all optional): `{"guidelines": "text that wins over the repository's own", "checks": true, "full": false}`. Answers `201` with the review (`trigger: "manual"`).

Errors: 404 for no such repository or a number that is not a positive integer; 400 for guidelines over 20,000 characters, or a pull request GitHub does not have or the token cannot see; 409 when a review of the pull request is queued or running ("A review of this pull request is queued or running already; …"; an automatic one that waits for the subscription's limit gives way instead: this one takes its row and its place), and when there are no new commits since the last review ("There are no new commits since the last review (c2bbbbb), so there is nothing to review again; send {"full": true} to review the whole pull request again.").

## Code reviewer: webhooks

Decision 0040. Where GitHub can reach the server, it says itself that a pull request opened or changed, and that one is looked at a few seconds later by the same rules as automatic review's polling. Off until `REVIEWER_WEBHOOK_SECRET` is set. The webhook is made on GitHub by hand; the server never does ([deploying.md](deploying.md#webhooks)).

### `POST /api/webhooks/github`

Signed.

For GitHub only. The body is what GitHub sends (`application/json`, at most 1 MB), with `X-Hub-Signature-256: sha256=<64 hex digits>`, the HMAC-SHA256 of the raw body under `REVIEWER_WEBHOOK_SECRET` or `REVIEWER_WEBHOOK_SECRET_PREVIOUS`, `X-GitHub-Event` and `X-GitHub-Delivery` (a UUID). The signature is checked before the body is parsed; without one of the right form the body is not read at all. A cookie or a token changes nothing here, nor does the `Host`, the address or a proxy's headers.

**202** `{"status": "accepted"}` for every delivery with a right signature that can be read, before anything is done with it: the same for a repository that is not connected, an event nothing depends on, and a delivery that came before (its id is kept 7 days; it is not acted on again). What came of it is in `GET /api/webhooks`.

Of the payload only the event, its action, the repository's full name, the pull request's number and whether an edit changed the base branch are used, as a hint. `pull_request` with `opened`, `reopened`, `synchronize`, `ready_for_review`, or `edited` when the base branch changed, makes the server ask GitHub for that pull request and queue a review if automatic review would. It waits until the pull request has been quiet for 3 seconds (at most 10), so a burst of pushes is one review of the last head. `pull_request_review_comment` with `created`, on a comment that answers another, makes the server ask GitHub for that one comment and take it up as a [reply](#replies-to-review-comments), when the repository's rules ask for that; of it only the comment's id is used besides. Everything else, `ping` included, is only listed.

| Answer | When |
|---|---|
| **400** | The signature is right, but the delivery cannot be used: a missing or malformed header, another content type (GitHub's form encoding), a payload without the fields above. |
| **401** `"The signature is missing or not right."` | Also for GitHub's older SHA-1 header alone. Nothing is written down. |
| **404** `"Webhooks are off on this server."` | No secret is set, whatever is sent. |
| **408** | The body took longer than 10 seconds to arrive. |
| **413** | The body is over 1 MB. Nothing is written down; the next poll sees the pull request. |
| **429** with `Retry-After` | In place of the 401, after 30 wrong signatures from an address (an IPv6 /64) within a minute. A right signature is accepted all the same. |
| **500** | The delivery could not be written down. GitHub lists it as failed and does not send it again by itself; the next poll sees the pull request. |

### `GET /api/webhooks`

Role: viewer.

```json
{
  "secret_set": true, "previous_secret_set": false,
  "path": "/api/webhooks/github", "address": "https://reviews.example.com/api/webhooks/github",
  "polled_every_mins": 15, "kept_days": 7,
  "refused": {"count": 0, "last_at": null},
  "deliveries": [
    {"id": "72d3162e-cc78-11e3-81ab-4c9367dc0958", "received_at": "2026-12-22T10:00:00Z", "event": "pull_request", "action": "opened",
     "repository": "ann/shop", "number": 12, "outcome": "queued", "says": "Review queued", "review_id": "6f1c..."}
  ]
}
```

- `address` is null when `REVIEWER_PUBLIC_URL` is not set. The secrets are never given, only whether they are set.
- `deliveries`: the last 30 with a right signature, newest first. No payload is kept.
- `outcome`: `waiting` (being looked at), `queued` (with `review_id`), `in_flight` (a review of it is queued or running; what is new comes after it), either with "held until ..." and why in `says` when that review waits for the subscription's limit, as it was at that moment (`limits` in `GET /api/settings` is now), `nothing_new`, `skipped` (by a rule: draft, base branch, bot), `not_open`, `auto_off`, `not_connected`, `paused` (the budget), `failed`, `left_to_poll` (the server stopped first), `reply` (a reply to be read), `replies_off`, `ignored`, `ping`. `says` is the same in words, with the reason.
- `refused`: wrong signatures since the server started.

## Code reviewer: calibration

The decision model's lines (decision 0026): where its chance that a finding is real makes the finding confirmed (at or above `confirm_at`) or rejected (at or below `reject_at`). They come, in this order, from the server's flags (`--confirm-at`, `--reject-at`) or else its environment (`REVIEWER_CONFIRM_AT`, `REVIEWER_REJECT_AT`; both lines from one or the other, never mixed), the current decision model's profile (saved here), or the instruction file (`check_finding/prompts/settings.md`, the default). A review reads them when it starts and records them (`usage.decision_lines`, and `second_look` on `GET /api/reviews/{id}`). Lines are fractions from 0 to 1. A point is one finding of an evaluation run that the decision model checked: `{key, case, finding_id, file, line, severity, title, probability, label, relabelled}`, `label` one of `real`, `false`, `unlabelled`, `key` is `<case>:<finding id>`.

### `GET /api/calibration`

Role: viewer.

```json
{"decision_model": "autotrust/jev-27b-vl", "check_with": "decision", "check_source": "second look: ...", "review_model": "...",
 "lines": {"confirm_at": 0.95, "reject_at": 0.3, "source": "profile"}, "default_lines": {"confirm_at": 0.7, "reject_at": 0.3},
 "eval_dir": "devtools/eval/cases", "cost_notice": "A calibration run reviews every case ...",
 "run": {"id", "created_at", "status", "source", "provider", "review_model", "decision_model", "counts", "error", "usage"} ,
 "calibration": {"run_id", "created_at", "source", "review_model", "counts": {"real", "false", "unlabelled"},
                 "curve": [{"at": 0, "confirmed": {"real", "false", "unlabelled"}, "rejected": {...}}, ...],
                 "recommendation": {"confirm_at", "reject_at", "why", "thin"}, "points": [...]}}
```

- `lines.source`: `flag`, `env`, `profile` or `file`. The reasoning band is always the instruction file's. `check_with`: `decision` or `chat`; with `chat` there is nothing to calibrate.
- `run`: the newest run of the current decision model, any status (`queued`, `running`, `done`, `failed` with `error`), or null. `source`: `run` (run here) or `import`.
- `calibration`: from the newest **finished** run of the current decision model (null with none). `curve` has 101 steps, one per whole percent: `confirmed` counts the points at or above that line, `rejected` those at or below it, so what any pair of whole-percent lines does is read without another request (unsure = the label's count minus both). `points` are sorted by probability, highest first. `recommendation` is null with no points; `thin` is true with fewer than 5 false points, and `why` says so.

### `POST /api/calibration/runs`

Role: admin.

`{}` → **202** the run (`run`'s shape, `status: "queued"`, and `notice`, the cost sentence). Runs every case of the evaluation set (`REVIEWER_EVAL_DIR`, default `devtools/eval/cases`) on the server's own provider and decision model, off the request, with the lines a review would use now. **It uses model calls**: as many as reviewing every case once and checking every finding (on the API they are paid; the decision model's calls are paid on any provider). One at a time: **409** `"A calibration run is already queued or running: wait for it to finish."`. A run left queued or running with no task behind it (its last write failed, or its task stopped) does not block: the next start marks it failed and goes ahead. A run is claimed only while still queued, and its end is written only over `running`, so a failed run is never turned back to done. **400** when the second look is not the decision model, or when the evaluation set's folder is missing. `calibration.changed` is published as it is queued, starts running, and ends (`done` or `failed`). A run still going when the server stops is marked failed at the next start.

### `POST /api/calibration/runs/import`

Role: admin.

Body: a stored `eval.json` → **201** the run (`source: "import"`, `status: "done"`) with its `calibration`. No model is called. A run stored before points were recorded is scored again with the server's evaluation set to make them. **400** when it has no decision probabilities (checked by the chat model, or not checked), when its `decision_model` is another model than the server's, or when it is not an `eval.json`.

### `PUT /api/calibration/lines`

Role: admin.

`{"confirm_at": 0.95, "reject_at": 0.3}` → 200, the whole `GET /api/calibration` answer. Stores the lines as the current decision model's profile; reviews started from now on use them (unless the server's flag is set, which wins). **400**: `"Give both lines: ..."`, `"Each line is a fraction from 0 to 1 (0.95 for 95%)."`, `"The reject line (30%) must be below the confirm line (30%)."`. Publishes `calibration.changed`.

### `DELETE /api/calibration/lines`

Role: admin.

→ 200, the `GET /api/calibration` answer: the profile is removed and the instruction file's lines apply again. Publishes `calibration.changed`.

### `PUT /api/calibration/runs/{id}/points/{key}`

Role: admin.

`{"label": "real" | "false" | "unlabelled"}` → 200 the run's `calibration` worked out again. A person labels or relabels one point of a finished run (`relabelled: true` from then on); this is how unlabelled findings become evidence. The label is kept with the run, not written back to the case. **404** for an unknown or unfinished run (`"finished calibration run not found"`) or point (`"point not found"`); **400** for another label. Publishes `calibration.changed`.

## Insights

The insights module (decision 0028): each finished review's record added up, a person's mark on a finding, the server's health. It is on by default (`REVIEWER_MODULES` defaults to every module: `code_reviewer,insights,costs,guidelines,learnings,notifications,accounts`): a server upgraded without that variable runs its migration (2001, the `finding_feedback` table) and serves these routes, the marking ones included; `REVIEWER_MODULES=code_reviewer` keeps it off. A mark carries who gave it (`marked_by`, null when not recorded: given before accounts existed, or while there was none); any reviewer can change or take back another's. It reads the code reviewer's reviews through the shell; with the code reviewer off its routes still answer, with no reviews (`reviews_available: false`). Every rate is answered as its two counts (`incomplete` of `done`, `feedback.useful` of `feedback.marked`), never as a fraction alone.

**What happened afterwards** (decision 0033). Each finding of a pull request review has an outcome, worked out on demand (no model, nothing stored) from the later reviews of its pull request and the pull request's state as last read from GitHub:

| `outcome` | When |
|---|---|
| `addressed` | A later follow-up listed it among the earlier findings whose lines the new commits changed, and did not find it again. Its lines were changed afterwards; whether the problem is gone was not checked. |
| `still_there` | Later follow-ups found it again or left its lines as they were, and the pull request was open when last read. |
| `left_as_is` | The pull request was merged or closed at the head the last review covered, with the finding still there (found again, its lines left as they were, or reported by that review). |
| `dismissed` | A person turned it down ("Don't flag this here", decision 0035), whatever became of its lines; it is no other outcome then. `dismissed` says it: `{learning, by, at}` (`by` null when not recorded). Removing the learning brings the outcome before it back; switching it off does not. Not for a finding held back from posting (decision 0044). |
| `unknown` | No later review yet; a whole review after a force-push (or a merge of the base branch) did not find it again; a fresh whole review came after it; the second look rejected it and a later review did not follow it; the pull request was closed after commits no review covered; or its state was not read. Never a guess. |

Each comes with `why`, a sentence of ours saying how it is known (the badge's tooltip), `told_by` (the later review that last said something about it) and, for a finding a follow-up found again, `first` (`{review_id, finding_id}` of the finding as first reported, whose outcome it is). Counts count each finding once, as first reported. A follow-up changing outcomes is announced by its own `review.finished`; a pull request's state changing by `insights.outcomes`.

**Reactions** on the posted line comments are a second source of marks (`source: "github"`), kept apart from the marks given in the page (`source: "page"`): both are answered and counted, neither overwrites the other. Only the `+1` and `-1` counts are kept (no author, no text). The server reads them every `REVIEWER_REACTIONS_MINS` (default 60; 0: never) for the reviews posted in the last `REVIEWER_REACTIONS_DAYS` (default 14), one list of a posted review's comments each, and the reviewed pull requests' states every `REVIEWER_PULL_STATES_MINS` (default 60; 0: never): one list of open pull requests per repository with a pull request reviewed in the last 90 days, and one read of a pull request that left the list. A run stops while GitHub's rate limit, as last seen, is under 500 before its reset (with no reset time given, for an hour after it was seen). A comment is matched to its finding by the review it belongs to, its path and the line it was posted on (GitHub's `original_line`; its `line` is null once new commits make it outdated). A failed read or write for one pull request or review is logged and the rest are still read. Migration 2002 adds `pull_states`, `finding_reactions` and `github_reads`.

### `GET /api/insights?days=30`

Role: viewer.

The dashboard over the reviews that **finished** (done or failed) in the last `days` calendar days in UTC, today included (`since` is midnight of the first day). `days` is a whole number from 1 to 365, default 30 (the page offers 7, 30 and 90); anything else is a 400.

```json
{"days": 7, "since": "2026-12-15T00:00:00Z", "until": "2026-12-21T12:00:00Z", "reviews_available": true, "truncated": false,
 "totals": {"key": null, "finding_level": false, "reviews": 3, "done": 2, "failed": 1, "incomplete": 1, "findings": 3,
            "feedback": {"useful": 2, "wrong": 1, "marked": 3},
            "verdicts": {"confirmed": 1, "unsure": 0, "rejected": 1, "not_checked": 0, "unchecked": 1},
            "cost_usd": 0.03, "cost_known": 2, "cost_per_useful_usd": 0.015, "median_secs": 40.0, "timed": 2,
            "held_back": {"findings": 0, "dismissed": {"findings": 0, "useful": 0, "wrong": 0}, "below_severity": {"findings": 0, "useful": 0, "wrong": 0}},
            "withdrawn": 0, "withdrawn_dismissed": 0,
            "requests": 12, "no_answer": 3, "out_of_tokens": 0, "unusable": 0, "retries": 3, "decision_requests": 0, "decision_no_answer": 0, "dropped": 3,
            "reactions": {"read": 2, "useful": 1, "wrong": 0, "even": 0, "none": 1, "up": 2, "down": 1},
            "outcomes": {"addressed": 1, "still_there": 0, "left_as_is": 1, "dismissed": 0, "dismissed_marked_wrong": 0, "unknown": 1, "known": 2},
            "outcomes_by_verdict": {"confirmed": {"addressed": 1, "still_there": 0, "left_as_is": 0, "dismissed": 0, "dismissed_marked_wrong": 0, "unknown": 0, "known": 1},
                                    "unsure": {"addressed": 0, "still_there": 0, "left_as_is": 0, "dismissed": 0, "dismissed_marked_wrong": 0, "unknown": 0, "known": 0},
                                    "rejected": {"addressed": 0, "still_there": 0, "left_as_is": 1, "dismissed": 0, "dismissed_marked_wrong": 0, "unknown": 0, "known": 1}},
            "cost_per_addressed_usd": 0.03},
 "by": {"repository": [{"key": "o/a", ...}, {"key": null, ...}], "stack": [...], "severity": [...], "tool": [...], "model": [...], "instructions": [...]},
 "daily": [{"day": "2026-12-15", "reviews": 0, "cost_usd": null, "cost_known": 0}, {"day": "2026-12-16", "reviews": 2, "cost_usd": 0.01, "cost_known": 2}, ...],
 "github_reads": {"reactions_mins": 60, "reactions_days": 14, "pull_states_mins": 60}}
```

- `outcomes`: the findings of the group's pull request reviews, each once as first reported (in the example, the three findings are of pull request reviews: the confirmed one addressed, the rejected one left as is, and the one never sent to the second look unknown, which `outcomes_by_verdict` has no row for) (one a follow-up found again is the earlier one): `known` is `addressed + still_there + left_as_is + dismissed` (so turning a finding down never raises the acted-on rate); `dismissed_marked_wrong` is how many of `dismissed` also have the page's mark `wrong`, and so are in `feedback.wrong` too: take it off once when adding the two; the acted-on rate is `addressed` of `known`. `outcomes_by_verdict`: the same per second-look verdict (`confirmed`, `unsure`, `rejected`), so the decision model's labels can be judged against what people did. `cost_per_addressed_usd`: `cost_usd` over `outcomes.addressed`, `null` with none (and in `finding_level` groups).
- `held_back`: findings held back from posting (decisions 0034 and 0035), each under one reason, and the marks on them. They are in `findings` and `verdicts`, never in `feedback`, `reactions` or `outcomes`.
- `withdrawn`: findings the model withdrew after a reply (decision 0043), each once as first reported, confirmed or not. A count beside the others, which it does not change: a withdrawn finding is in `findings`, `verdicts`, `outcomes`, `feedback` and `reactions` as any other, and the withdrawal itself is no mark of a person's in `feedback`. `withdrawn_dismissed`: those of them a person also dismissed, in `outcomes.dismissed` too: take them off once when adding the two.
- `reactions` (source `github`, apart from `feedback`, source `page`): of the `read` findings whose posted comment's reactions were read, `useful` with more `+1` than `-1`, `wrong` with more `-1`, `even` with as many (at least one), `none` with neither; `up` and `down` the reactions themselves.
- `github_reads`: how often GitHub is read for them (0: never; all 0 with the code reviewer off).

- A group has the shape of `totals`, with `key` its name: `by.repository` the pull request's `owner/name` or the checkout's folder (`null`: a pasted diff), `by.stack` each stack detected (a review of two counts under each; `null`: none), `by.severity` and `by.tool` (`review-changes`, `scan-secrets`, `scan-dependencies`) per finding, `by.model` `"<provider> · <chat model>"` with `" · decision: <model>"` when the decision model checked (`null`: no model used), `by.instructions` the instructions' fingerprint. Groups come most reviews first; severities most serious first.
- `finding_level` is true for severity and tool: `reviews` counts the reviews with such a finding, and the review-level figures (`cost_*`, `median_secs`, `timed`, the request counts, `dropped`) are `null` or 0, as cost and time are not shared out between findings.
- `incomplete`: done reviews that ended `incomplete`. `feedback.marked`: findings with a mark; `useful` and `wrong` are of those. `verdicts`: the second look's labels; `unchecked` were never sent to it (secrets, dependencies, checks off).
- `cost_usd`: what the reviews were billed, summed over the `cost_known` reviews whose cost is known (on a command-line agent's login only the decision model's calls are billed; with none, the cost is unknown); `null` with none known. `cost_per_useful_usd`: `cost_usd` over `feedback.useful`, `null` with none.
- `median_secs`: the median run time of the `timed` done reviews.
- `requests`: chat requests that got a reply; `no_answer`: those that got none (provider errors); `out_of_tokens`, `unusable` (a reply that could not be used) and `retries` (asked again) were counted from this change on: reviews stored before read 0. `dropped`: proposals pointing at no line of the diff.
- `daily`: one entry per day of the period, oldest first, by the day a review finished; `cost_usd` as in a group: summed over the day's `cost_known` reviews, `null` when none is known.
- `truncated`: more than 10,000 reviews finished in the period; only the newest 10,000 are counted.

### `GET /api/insights/reviews?days=30`

Role: viewer.

`{"days", "reviews_available", "truncated", "reviews": [record, ...]}`: each review finished in the period, newest first, as its record. A record holds no model text (no title, comment or reason):

```json
{"id": "6f1c...", "status": "done", "outcome": "incomplete", "created_at": "...", "started_at": "...", "finished_at": "...",
 "wait_secs": 5.0, "duration_secs": 38.5, "stages": {"fetching": 0.4, "splitting": 0.01, "reviewing": 30.0, "checking": 6.1},
 "source": "pull", "repository": "o/n", "pull_number": 3, "trigger": "auto",
 "provider": "api", "chat_model": "m", "decision_model": "jev", "instructions": "a1b2c3d4", "guidelines": "default",
 "guideline_files": ["general", "owasp", "rust"], "stacks": ["Rust"], "cost_usd": 0.01,
 "requests": {"chat_calls": 4, "no_answer": 1, "out_of_tokens": 0, "unusable": 0, "retries": 1, "decision_calls": 3, "decision_no_answer": 0, "decision_retries": 0},
 "dropped": 2, "not_reviewed": 1,
 "second_look": {"by": "decision", "lines": {"confirm_at": 0.95, "reject_at": 0.3, "source": "profile"}, "confirmed": 1, "unsure": 0, "rejected": 1, "not_checked": 0, "unchecked": 1},
 "severities": {"critical": 1, "major": 1, "minor": 1, "trivial": 0, "info": 0},
 "findings": [{"id": "f-1", "severity": "major", "tool": "review-changes", "verdict": "confirmed", "probability": 0.97, "confidence": null, "owasp": "A05:2025"}],
 "head_sha": "c1aa...", "posted_at": "...",
 "follow_up": {"follows": "5b2e...", "whole": false, "already_reported": [{"finding_id": "f-1", "first": {"review_id": "5b2e...", "finding_id": "f-3"}}],
               "lines_changed": [{"review_id": "5b2e...", "finding_id": "f-2"}], "carried": []},
 "feedback": [{"review_id": "6f1c...", "finding_id": "f-1", "mark": "useful", "marked_at": "...", "marked_by": "ada", "source": "page"}],
 "reactions": [{"finding_id": "f-1", "up": 2, "down": 1, "read_at": "...", "source": "github"}],
 "outcomes": [{"finding_id": "f-1", "outcome": "still_there", "why": "The follow-up of ... found it again, and the pull request was open when last read (...).", "told_by": "9d0a...", "first": {"review_id": "5b2e...", "finding_id": "f-3"}}]}
```

A finding also has `held_back: true` when it was held back from posting and nobody posted it (its author was not shown it), or `posted_by_hand: true` when it was held back and a person posted it; never both, and neither key when not true (decisions 0034 and 0035). One like a dismissed finding has `learning` (its id): with `held_back` that is why, without it the finding was critical, or posted by hand. `head_sha`, `posted_at` and `follow_up` are left out when there is none. `follow_up` is a follow-up's relation to the earlier findings by ids only (`review.follow_up` without words). Everywhere (this list, the dashboard, `/insights/findings`, one review and its `/outcomes`), a finding's outcome is worked out from every finished review of its pull request, whatever the period, so it reads the same in each; they are read in one query for all the period's pull requests (at most 10,000 reviews; `truncated` says when that cut some).

`second_look.by` is `decision`, `chat`, `mixed` (findings checked by each) or `null` (none checked). `source` is `pull`, `checkout` or `pasted`; `outcome` is `null` for a failed review; `duration_secs` is the run's own clock (else start to finish); `chat_model` is `null` when a command-line agent used its own default; `models` is the models of each job in one line (null for a review stored before; the `model` breakdown groups by it, so two combinations never read as one); `lines` is set when the decision model checked.

### `GET /api/insights/reviews/{id}`

Role: viewer.

One finished review's record with its marks, reactions and outcomes (worked out from every finished review of its pull request). 404 `"finished review not found"` when it is not there, not finished, or the code reviewer is off.

### `GET /api/insights/reviews/{id}/feedback`

Role: viewer.

`{"review_id": "...", "feedback": [{"review_id", "finding_id": "f-1", "mark": "useful", "marked_at": "...", "marked_by": "ada", "source": "page"}], "reactions": [{"finding_id", "up", "down", "read_at", "source": "github"}]}`: the marks given in the page on a review's findings (one per finding), and apart, the reactions read on its posted comments.

### `GET /api/insights/reviews/{id}/outcomes`

Role: viewer.

What happened to a finished review's findings afterwards, for the review page's badges:

```json
{"review_id": "...", "pull": {"repository": "ann/shop", "number": 7, "state": {"repository": "ann/shop", "number": 7, "state": "open", "head_sha": "f23a...", "closed_at": null, "checked_at": "..."}},
 "outcomes": [{"finding_id": "f-2", "outcome": "addressed", "why": "A later follow-up found that the new commits changed its lines, and did not find it again. Whether the problem is gone was not checked.", "told_by": "0a09..."}],
 "reactions": [{"finding_id": "f-2", "up": 0, "down": 1, "read_at": "...", "source": "github"}],
 "github_reads": {"reactions_mins": 60, "reactions_days": 14, "pull_states_mins": 60}}
```

`pull` is `null` and `outcomes` empty for a review that is not of a pull request; `pull.state` is `null` until the state was read (its `state` is `open`, `closed` or `merged`). 404 as for the record.

### `GET /api/insights/findings?days=30`

Role: viewer.

Each finding of the reviews finished in the period, newest review first, by ids only (no model text), with what a later change needs to calibrate the decision model on real pull requests:

```json
{"days": 30, "reviews_available": true, "truncated": false,
 "findings": [{"review_id": "...", "finding_id": "f-1", "finished_at": "...", "repository": "ann/shop", "pull_number": 7, "severity": "major", "tool": "review-changes",
               "verdict": "confirmed", "chance": 0.97, "held_back": false, "posted_by_hand": false, "withdrawn": false, "mark": "useful", "reactions": {"up": 2, "down": 1}, "outcome": "still_there", "first": null}]}
```

`held_back` and `posted_by_hand` mean what they do in the list of reviews, but are always there. `withdrawn`: by the model after a reply. `chance` is the decision model's chance that the finding is real (`null` when it did not check it); `mark` the page's mark (`null`: none); `reactions` `null` when none were read; `outcome` `null` for a review that is not of a pull request; `first` set when a follow-up found it again (count such a finding once, as first reported).

### `PUT /api/insights/reviews/{id}/findings/{finding}/feedback`

Role: reviewer.

`{"mark": "useful"}` or `{"mark": "wrong"}`: a person marks a finding of a finished review; a mark replaces the one given before. Answers the mark as stored (`{review_id, finding_id, mark, marked_at, marked_by}`) and publishes `insights.feedback`. 400 for another mark; 404 when the review is not there or not finished, or it has no such finding (`f-` and a number).

### `DELETE /api/insights/reviews/{id}/findings/{finding}/feedback`

Role: reviewer.

Takes the mark back (undo): 204 whether or not there was one; `insights.feedback` with `mark: null` when there was.

### `GET /api/metrics`

Role: viewer.

The server's health now, as JSON; there in API-only mode too. The same figures as `/api/metrics/prometheus`.

```json
{"at": "2026-12-21T12:00:00Z", "reviews_available": true, "database_reads_failed": [],
 "queue": {"queued": 2, "running": 3, "limit": 3, "oldest_wait_secs": 41.2},
 "last_hour": {"done": 4, "failed": 0, "incomplete": 1, "requests": 20, "no_answer": 2, "out_of_tokens": 0, "unusable": 1, "retries": 3, "decision_requests": 9, "decision_no_answer": 0},
 "last_day": {...}, "truncated": false,
 "github": {"rate_limit": {"remaining": 4321, "limit": 5000, "resets_at": "2026-12-21T12:40:00Z", "seen_at": "2026-12-21T11:59:02Z"}},
 "subscription": {"windows": [{"window": "five_hour", "used": 0.24}], "automatic_reviews_held": {"subscription": false, "budget": false}},
 "started_at": "2026-12-20T08:00:00Z",
 "since_start": {"reviews": {"complete": 40, "incomplete": 3, "nothing_to_review": 1, "failed": 2}, "cut_by_ceiling": 1, "review_secs": 3120.5, "cost_unknown": 0,
                 "models": [{"job": "review", "provider": "api", "answered": 180, "no_answer": 6, "out_of_tokens": 1, "unusable": 2, "given_up": 0, "retries": 8, "input_tokens": 900000, "output_tokens": 61000, "cost_usd": 0.21}],
                 "findings": [{"severity": "major", "verdict": "confirmed", "count": 21}, "..."],
                 "webhook_deliveries": {"queued": 12, "refused": 0, "...": 0}, "polls": {"queued": 3, "nothing_new": 900, "failed": 1, "paused": 0},
                 "replies": {"answered": 4, "withdrawn": 1, "nothing": 2, "skipped": 3, "failed": 0, "dropped": 1},
                 "notifications": [{"channel": "slack", "result": "sent", "count": 7}, "..."]}}
```

`queue`, `last_hour` and `last_day` are `null` with the code reviewer off. The windows count reviews by when they finished; `no_answer` is the provider errors (requests that got no reply), of `requests + no_answer` attempts. `oldest_wait_secs` is `null` with nothing queued. `github.rate_limit` is what GitHub's last answer to this process said (its `x-ratelimit-*` headers), `null` until one did. `since_start.cut_by_ceiling` is how many of the `incomplete` reviews are so only because their ceiling left files out (decision 0041); a review of the rest is counted as a review of its own, here and in the insights. `since_start` is counted in memory: it starts at 0 with the server (`started_at`). It and `subscription` are `null` with the code reviewer off. The queue is read from the database at most every 5 seconds and the windows at most every minute, however many ask. When the database does not give one of them, the answer is still **200** with the rest: what is missing is `null` and named in `database_reads_failed` (`queue`, which also leaves out `subscription`, or `last_day`, which is both windows). `polls` has one for each repository in each round, `webhook_deliveries` one for each delivery, and `replies` one for each reply to a review comment once it is dealt with (a draft when a person sends or drops it).

### `GET /api/metrics/prometheus`

Role: viewer.

The same figures in Prometheus's text format (version 0.0.4), there in API-only mode too. A scraper signs in with an API token: [deploying.md](deploying.md#metrics-and-logs) has the scrape settings and alerts.

| Metric (`reviewer_…`) | Type | Labels | From |
|---|---|---|---|
| `build_info` | gauge | `version` | the build |
| `start_time_seconds` | gauge | | memory |
| `queue_reviews` | gauge | `state` (`queued`, `running`) | database |
| `queue_running_limit`, `queue_oldest_wait_seconds` | gauge | | database |
| `metrics_read_failed` | gauge | `read` (`queue`, `last_day`) | 1 when the last read of the database for these metrics failed: its gauges are then missing, the counters are not |
| `reviews_last_day` | gauge | `outcome` | database; falls as reviews age |
| `reviews_finished_total` | counter | `outcome` (`complete`, `incomplete`, `nothing_to_review`, `failed`) | memory |
| `reviews_cut_by_ceiling_total` | counter | | memory; of the `incomplete` ones, those incomplete only because their ceiling left files out |
| `repository_reviews_finished_total` | counter | `repository`, `outcome` | memory; only with `REVIEWER_METRICS_REPOSITORIES` |
| `review_duration_seconds` | histogram | `le` | memory |
| `model_requests_total` | counter | `model_job`, `provider`, `outcome` (`answered`, `no_answer`, `out_of_tokens`, `unusable`, `given_up`) | memory |
| `model_retries_total` | counter | `model_job`, `provider` | memory |
| `model_tokens_total` | counter | `model_job`, `provider`, `direction` (`input`, `output`) | memory |
| `model_cost_usd_total` | counter | `model_job`, `provider` | memory; the least it was when `model_cost_unknown_total` grew |
| `model_cost_unknown_total` | counter | | memory; reviews, and tries at a reply, with calls whose cost is not known |
| `model_info` | gauge | `model_job`, `provider`, `model` | the settings of the last review, or the last reply |
| `findings_total` | counter | `severity`, `verdict` | memory |
| `webhook_deliveries_total` | counter | `result` | memory |
| `polls_total` | counter | `result` (`queued`, `nothing_new`, `failed`, `paused`) | memory |
| `replies_total` | counter | `outcome` (`answered`, `withdrawn`, `nothing`, `skipped`, `failed`, `dropped`) | memory; each reply once, when it is dealt with |
| `notifications_total` | counter | `channel` (`slack`, `line`, `email`, `webhook`), `result` (`sent`, `refused`, `gave_up`, `unsure`, `expired`) | memory; each message once, when it ends; tests too |
| `github_rate_limit_remaining`, `github_rate_limit`, `github_rate_limit_reset_time_seconds` | gauge | | GitHub's last answer; not there before one |
| `subscription_used_ratio` | gauge | `window` | the last review on the subscription; not there when not reported |
| `automatic_reviews_held` | gauge | `reason` (`subscription`, `budget`) | the database, and the last poll |

What comes from memory starts at 0 with the server, which `rate()` and `increase()` expect; a review's model calls are added when it ends, a reply's after each try. `model_job` is `review`, `check`, `summary`, `reply`, `learnings` or `other`. No label holds a review, a pull request, a person, a file or a text.

## Costs

The costs module (decision 0030): what the reviews cost and one monthly budget. On by default (`REVIEWER_MODULES` defaults to every module, `code_reviewer,insights,costs,guidelines,learnings,notifications,accounts`; its migration is 3001, the `cost_budget` table); every route works in API-only mode. It reads the code reviewer's reviews through the shell; with the code reviewer off its routes still answer, with no reviews (`reviews_available: false`), and the budget can still be set. Months are calendar months in UTC, by when a review finished; failed reviews count.

**Who can change the budget:** an admin. Each change is in the audit log.

**What is billed.** `billed_usd` = `chat_usd` + `decision_usd` (`summary_usd` is the part of `chat_usd` that summaries of changes cost; `at_least` counts the known reviews that gave up a call that may have been billed, so the sums are the least it was; in `top`, `given_up` is the number of those calls, and `summary_usd` is null when the summary was one of them or its model has no price), over the reviews whose cost is known (`known`). A review on a login (Claude Code, OpenCode; `login`) has no charge for the chat model; its decision-model calls are billed. The tool's own figure on a login is `reported_usd` (`reported`: how many had one): **reported by the tool, not a charge**, never part of `billed_usd`. A review whose cost is not known (a provider this build does not know, a missing price, nothing stored though it ran) is counted in `unknown` and in no sum, never as 0. A month is read whole, page by page (10,000 reviews a page, at most 50 pages); a month that could not be read whole is said (`truncated: true` on the month, `complete: false` on the budget) and its sums are a lower bound.

A **sums** object: `{reviews, billed_usd, chat_usd, summary_usd, decision_usd, known, at_least, unknown, api, login, reported_usd, reported, replies, replies_usd, replies_unknown, replies_at_least, replies_reported_usd, replies_reported}`. `replies`: the replies to review comments a model was asked about (decision 0043), by when, with `replies_usd` what of `billed_usd` they cost, `replies_unknown` how many have no known cost (in no sum), `replies_at_least` how many of the others gave up a call that may have been billed (in the sums with the least it was), and `replies_reported_usd` what the tool reported for the `replies_reported` of them on a login (not a charge). They are in none of the counts of reviews, `reported_usd` and `reported` included.

### `GET /api/costs?month=YYYY-MM`

Role: viewer.

One month; the current one without `month`. 400 for a month that is not `YYYY-MM` (2000-01 to 2100-12).

```json
{"month": "2026-12", "timezone": "UTC", "reviews_available": true, "truncated": false,
 "totals": {"reviews": 6, "billed_usd": 0.96, "chat_usd": 0.96, "summary_usd": 0.02, "decision_usd": 0.0, "known": 5, "at_least": 0, "unknown": 1, "api": 4, "login": 1, "reported_usd": 0.012, "reported": 1, "replies": 0, "replies_usd": 0.0, "replies_unknown": 0, "replies_at_least": 0, "replies_reported_usd": 0.0, "replies_reported": 0},
 "by_repository": [{"repository": "ann/shop", "reviews": 6, "billed_usd": 0.96, "...": "the same sums"}],
 "top": [{"id": "…", "finished_at": "…", "status": "done", "repository": "ann/shop", "pull_number": 4, "trigger": "auto",
          "billing": "api", "billed_usd": 0.24, "chat_usd": 0.24, "summary_usd": 0.01, "given_up": 0, "decision_usd": 0.0, "reported_usd": null}],
 "reported_note": "Reported by the tool, not a charge: …"}
```

`truncated: true`: the month was not read whole, so its sums are a lower bound. `by_repository`: most billed first; `repository` is null for pasted diffs. `top`: the 10 most billed reviews of the month (billed above 0); `billing` is `api`, `login`, `none` (never started) or `unknown`.

### `GET /api/costs/months`

Role: viewer.

The last 12 months, oldest first, the current one last: `{"timezone": "UTC", "reviews_available": true, "truncated": false, "months": [{"month": "2026-01", "truncated": false, ...sums}], "reported_note": "…"}`. Each month is read on its own; its `truncated` says it was not read whole (its sums are a lower bound), and the top-level `truncated` is true when any month is.

### `GET /api/costs/budget`

Role: viewer.

```json
{"budget_usd": 1.1, "warn_at_percent": 80, "on_exceed": "pause_auto", "month": "2026-12", "timezone": "UTC",
 "spent_usd": 0.96, "unknown_reviews": 1, "percent_used": 87.3, "remaining_usd": 0.14, "state": "warning",
 "projection_usd": 1.44, "projection_note": "A straight-line estimate: …", "auto_paused": false, "paused_reason": null,
 "complete": true, "problem": null, "reviews_available": true}
```

`budget_usd` null: no budget (the default); then `percent_used` and `remaining_usd` are null and `state` is `none`. `state`: `ok`, `warning` (at or above `warn_at_percent`), `over` (at or above the budget). `spent_usd` is the month's billed sum; the reviews with an unknown cost are not in it (`unknown_reviews`). `projection_usd` is a straight-line estimate (the spend so far divided by the share of the month gone), null in the first 3 days of the month. `auto_paused` is true when `on_exceed` is `pause_auto` and `state` is `over`: automatic reviews and follow-ups are not queued (manual reviews still run); `paused_reason` is the sentence the repository pages show.

`complete: false` with `problem` (a sentence): the month was not read whole, so `spent_usd` is a lower bound and `state` may be too low, never too high (an `over` it shows is real and pauses). When this month's spend could not be read at all, `spent_usd`, `percent_used`, `remaining_usd` and `projection_usd` are null, `state` is `unknown` (with a budget set), `problem` says so, and automatic review is not held back for it (the reading failure is logged); the page and its header say the budget could not be checked.

### `PUT /api/costs/budget`

Role: admin.

`{"budget_usd": 25, "warn_at_percent": 80, "on_exceed": "warn"}`; only the keys given change. `budget_usd`: above 0 and at most 1,000,000 US dollars a month, rounded to cents, or null to remove the budget. `warn_at_percent`: a whole number from 1 to 99. `on_exceed`: `warn` (reviews go on) or `pause_auto`. Answers as `GET`, with the settings as saved. 400 for a value out of range, an unknown key or an empty object. The keys given are changed in one statement, so two updates of different keys at once never undo each other. Publishes `costs.changed`, then checks the month (which may publish `costs.budget`); if that check cannot be made the answer still has the saved settings, with `state: "unknown"` and `problem` saying the month could not be checked.

## Guidelines

The guidelines module (decision 0031): the review guidelines kept on the server and edited in the page.

**An admin decides what the reviewer is told**: a changed `general` or `owasp` can switch off whole classes of findings for every later review. Each change is in the audit log by file name, never its text, and the file says who saved it last (`updated_by`, null when not recorded). A change also shows afterwards: each review records which default files were overridden and a fingerprint of every guideline text it sent (`review.guidelines.overridden`, `.texts`), and its instructions fingerprint (`prompts.fingerprint`) changes with any override. To switch the module off, leave `guidelines` out of `REVIEWER_MODULES`: reviews then use the files only.

On by default (`REVIEWER_MODULES` defaults to every module): a server upgraded without that variable runs its migration (4001: `guideline_defaults`, `guideline_repositories`) and serves these routes. Works in API-only mode.

**Which guidelines a review uses**, the first that exists: the request's (`guidelines` in the body); the repository's own `.reviewer/guidelines.md`, read from the base branch (it is reviewed with the code, so it wins); the guidelines stored here for the repository (pull request reviews only: a local checkout or a pasted diff has no connected repository); the default files (`general`, `owasp`, then each stack detected), each replaced by its override when one is stored. The stored texts are read once, when a review starts: a change applies to reviews started after it, never to one running. What a review used is in its `review.guidelines` (`GET /api/reviews/{id}`): `source` (`request`, `repository`, `repository_override`, `default`), `overridden` (the default files whose override was used) and `texts` (each text sent, with a fingerprint: the first 8 hex digits of FNV-1a), and its instructions fingerprint (`prompts.fingerprint`, what Insights groups by) changes with any override. If the stored texts cannot be read, the review fails with a sentence and nothing is sent to a model. The CLI has no database: it always uses the files.

A text is Markdown, at most 20,000 characters, sent as written with `<!-- comments -->` left out, where the built-in guidelines go (before the diff's block; every opening and closing tag of the blocks in it, `<diff`, `</diff`, `<context`, `</context`, in any case and with spaces after `<` or `/`, is written with `&lt;`, so it can never open or close a block). It is never executed or interpreted, and the page shows it only as text.

### `GET /api/guidelines`

Role: viewer.

```json
{"limit_chars": 20000,
 "defaults": [{"name": "react", "label": "React", "overridden": true, "differs": true, "updated_at": "…", "fingerprint": "4bc3c37b"}],
 "repositories": [{"repository": "ann/shop", "connected": true, "stored": false, "updated_at": null}],
 "repositories_known": true}
```

`defaults`: every default file in the order a review sends them (`general`, `owasp`, `typescript`, `react`, `nextjs`, `rust`, `python`). `repositories`: the connected ones and any with guidelines stored here; `connected` is null and `repositories_known` false while the code reviewer is off.

### `GET /api/guidelines/defaults/{name}`

Role: viewer.

```json
{"name": "react", "label": "React", "built_in": "- Hooks called conditionally …", "text": "- Our rules …" , "overridden": true, "differs": true,
 "updated_at": "…", "fingerprint": "4bc3c37b", "built_in_fingerprint": "a1b2c3d4", "limit_chars": 20000}
```

`built_in`: the file's text as the server's files have it (comments left out). `text`: the override as stored, or null. `fingerprint`: of the text a review is told now. 404 for a name that is not a default file.

### `PUT /api/guidelines/defaults/{name}`

Role: admin.

`{"text": "…"}`. Stores the override (answers the file as above). The same text as the file's (comments and surrounding space aside) removes the override instead (`overridden: false`). 400 with a sentence for a text over 20,000 characters ("The text is 20,001 characters long; guidelines may be at most 20,000 characters per file. Shorten it and save again."), a comment never closed, or an empty text: `general` and `owasp` can be replaced but never switched off ("The OWASP Top 10 guidelines cannot be switched off: an empty text is refused. …"); an empty stack file is refused too (go back to the built-in instead).

### `DELETE /api/guidelines/defaults/{name}`

Role: admin.

Back to the file's text for reviews started afterwards. Answers the file (`overridden: false`), whether or not there was an override.

### `GET /api/guidelines/repositories/{owner}/{name}`

Role: viewer.

```json
{"repository": "ann/shop", "connected": true, "text": "…", "stored": true, "updated_at": "…", "fingerprint": "dc69d6e7", "limit_chars": 20000}
```

`text` null and `stored` false when none is stored. Names compare without case. 404 for a name that is not `owner/name`.

### `PUT /api/guidelines/repositories/{owner}/{name}`

Role: admin.

`{"text": "…"}`. Stores guidelines for a connected repository (kept under its name as connected), used when it has no `.reviewer/guidelines.md`. 404 with a sentence for a repository that is not connected; 409 with a sentence while the code reviewer is off (which repositories are connected cannot be known, so nothing is stored for any); 400 as for a default file (an empty text: remove them instead).

### `DELETE /api/guidelines/repositories/{owner}/{name}`

Role: admin.

Removes them, connected or not. Answers the repository (`stored: false`).

### `GET /api/guidelines/preview?stacks=react,nextjs&repository=ann/shop`

Role: viewer.

What the reviewer will be told: the first request of a review, built by the run's own code (`pipeline::preview`) with the stored texts read as a review reads them, and no model call. `stacks`: a comma list of `typescript`, `react`, `nextjs`, `rust`, `python` (none: the general guidelines and the OWASP Top 10 only); `repository` optional.

```json
{"system": "You are a careful senior engineer …", "user": "Review the change below. …<diff>\n\n</diff>…",
 "guidelines": {"source": "default", "stacks": ["React"], "defaults": ["general", "owasp", "react"], "notice": "…", "overridden": ["react"], "texts": […]},
 "instructions": "92b8e532", "repository": null, "note": null, "one_click_fixes": true}
```

`user` is exactly what a review sends except that the diff's block is empty (a review puts each part of the change there). `instructions`: the fingerprint a review would record. With a repository, `note` says that its own `.reviewer/guidelines.md`, if it has one, would be used instead: the preview does not read the repository. `one_click_fixes`: whether the request asks for exact fixes, as that repository's rules say; true with no repository or one that is not connected. 400 for an unknown stack or a repository name that is not `owner/name`.

## Learnings

What a repository's team turned down (decision 0035). On by default (migration 5001).

> **A reviewer can silence a kind of finding**: a learning holds it back in every later review of its repository, and a later merge check does not count it (decision 0037). Who added it is kept (`made_by`, null when not recorded) and each change is in the audit log, never its text. A critical finding, a secret and a known vulnerability are never held back. Changing or removing a learning, and adding one typed by hand, is an admin's.

### `GET /api/learnings?repository=ann/shop&review_id=...`

Role: viewer.

Both filters are optional. Newest first:

```json
{"learnings": [Learning], "repositories": ["ann/shop"], "repositories_known": true,
 "limit_reason_chars": 500, "limit_per_repository": 500}
```

A `Learning`:

```json
{"id": "…", "repository": "ann/shop", "title": "Console logging left in the handler", "comment": "…",
 "file": "app/a.ts", "severity": "minor", "tool": "review-changes", "owasp": null, "cwe": null,
 "reason": "Request logs are wanted here.", "scope": "", "enabled": true,
 "review_id": "…", "finding_id": "f-1", "made_by": "rex", "created_at": "…", "updated_at": "…",
 "held_back": 4, "labelled": 0, "last_applied_at": "…", "last_review_id": "…"}
```

- `title`, `comment` are a model's words and `reason` a person's: show them only as text.
- `scope`: empty is the whole repository; one path pattern, read as `ignore_paths` of the review rules is (`*.test.ts` in any folder, `src/legacy/**`) and refused with the same sentences, except that a folder's path (`src/legacy`) is also everything under it and one that ends with `/` is stored with `**` added; at most 197 characters without that ending.
- `held_back`: findings held back because of it (posted by hand since or not); `labelled`: critical ones, posted all the same. Counted from the stored reviews; `null`, like `last_*`, when the code reviewer is off, and in the answer to a change when they could not be read (the change is made).
- `made_by`: who added it, `null` when not recorded. `review_id`, `finding_id`, `severity`, `tool` are `null` for one added by hand. `repositories`: the connected ones (`repositories_known: false` when the code reviewer is off).

### `POST /api/learnings`

Role: reviewer.

`{"review_id": "…", "finding_id": "f-1", "reason": "…", "scope": "…"}` dismisses a finding of a finished pull request review (`reason` and `scope` optional). Or by hand, for a connected repository, which needs an **admin** (403 for a reviewer): `{"repository": "ann/shop", "title": "…", "comment"?, "owasp"?, "cwe"?, "reason"?, "scope"?}`. Answers `201` with the learning. Reviews that compare their findings from then on use it.

Errors: 400 with a sentence (a reason over 500 characters, a scope that is not one, a secret or a known vulnerability, a review that is not of a pull request); 404 for a review or finding that is not there, or a repository not connected; 409 when that finding was dismissed already, the repository has 500 learnings, or the code reviewer is off.

### `GET /api/learnings/{id}`

Role: viewer.

One learning. 404 when it is not there.

### `PUT /api/learnings/{id}`

Role: admin.

Any of `{"reason", "scope", "enabled"}`; answers the learning. `enabled: false` keeps it and stops applying it. 404 when it is not there.

### `DELETE /api/learnings/{id}`

Role: admin.

204. Findings held back earlier stay so in their reviews. 404 when it is not there.

## Notifications

What is told to a channel (Slack, LINE, email, a signed webhook) when a review finds something serious, fails or needs a person (decision 0046). Off until ticked. How to connect a channel, the errors, and the webhook's form for its receiver: [notifications.md](notifications.md).

> Every address, token and password is the server's environment. No answer holds one, and nobody with a sign-in can make the server call an address of their choice.

### `GET /api/notifications`

Role: viewer.

```json
{"channels": [{"name": "slack", "label": "Slack", "state": "ready", "variables": [], "problem": null, "waiting": 0},
              {"name": "line", "label": "LINE", "state": "missing", "variables": ["REVIEWER_NOTIFY_LINE_TO"], "problem": null, "waiting": 0}],
 "kinds": [{"name": "findings", "label": "A serious finding", "help": "…", "channels": ["slack"]}],
 "findings_at": "critical", "include_titles": false,
 "deliveries": [Delivery], "public_url_set": true, "gather_secs": 300, "hourly": 6, "expires_hours": 24, "kept_days": 30}
```

- `channels`: always `slack`, `line`, `email`, `webhook`. `state`: `ready`; `missing` (`variables`: those not set); `wrong` (one is set and cannot be used; `problem` says how, never its value). `waiting`: notices for the next message.
- `kinds`: `findings`, `failed`, `incomplete`, `check` (the merge check does not pass), `waiting` (a draft answer, or a withdrawal the merge check still counts), `budget`, `held` (automatic reviews held for the subscription's limit, and going on again); a review the limit stopped is `incomplete`, one that went back to the queue for it is told only by `held`; `channels`: where each goes. Only reviews of pull requests are told of.
- `deliveries`: the last 30 messages, newest first.

A `Delivery`:

```json
{"id": "…", "channel": "slack", "test": false, "at": "…", "ended_at": "…", "result": "refused", "says": "Refused", "tries": 1, "next_try_at": null,
 "answered": 404, "why": "Slack does not know this webhook any more: make a new one and set REVIEWER_NOTIFY_SLACK_URL.",
 "what": [{"kind": "findings", "label": "A serious finding", "repository": "ann/shop", "number": 12, "review_id": "…"}], "more": 0}
```

`result`: `waiting` (for its first or next try), `sending`, `sent` (the service took it), `refused` (it will not take it), `gave_up` (5 tries), `unsure` (no answer came: it may have arrived), `expired` (not within 24 hours). `why` is a sentence of ours, never the service's words.

### `PUT /api/notifications`

Role: admin.

Any of `{"findings_at": "critical" | "major", "include_titles": true, "switches": {"findings": {"slack": true, "line": false}}}`: only the keys and switches given change. Answers as `GET`. What happened before a switch is on, or before `findings_at` changes, is not told; what waits for a switch that goes off is dropped, but not a message already made that is being tried again; titles switched off go from that one too. 503, and nothing changed, when what happened until now could not be read and the change (`findings_at`, titles on, `held` or `budget` on) would tell it wrongly or lose it. 400 with a sentence for an unknown kind, channel or key, or to switch on a channel that is not set up.

### `POST /api/notifications/channels/{channel}/test`

Role: admin.

Sends one fixed sentence now, once, whatever the switches and the pace. Answers its `Delivery` when the service has answered (at most 18 seconds): 200 also when it was refused, which `result` and `why` say. 404 for an unknown channel; 409 when it is not set up, or a test is on its way.

### `GET /api/notifications/repositories`

Role: viewer.

`{"repositories": [{"repository": "ann/shop", "silent": false}], "repositories_known": true}`: the connected ones (`repositories_known: false` when the code reviewer is off).

### `PUT /api/notifications/repositories/{owner}/{name}`

Role: admin.

`{"silent": true}`: nothing about this repository is told until it is `false` again; what happened in between is not told then. Names compare without case. 404 for a repository that is not connected.

## Events

### `GET /api/events` (WebSocket)

Role: viewer.

What the background jobs are doing, as it happens, for any front end; there in API-only mode too. Connect with a WebSocket upgrade (`ws://host/api/events`, `wss://` behind TLS); a plain GET without the upgrade is `426 {"error": "This is a WebSocket: ..."}`. It takes the session cookie (from the server's own page only) or an `Authorization: Bearer` header; when that sign-in ends the server closes it with code 4401: sign in again, do not just reconnect.

Every frame from the server is one JSON text message:

```json
{"kind": "review.stage", "data": {"id": "6f1c...", "stage": "checking"}, "at": "2026-12-21T10:22:01.123Z"}
```

- First, on connect: `{"kind": "hello", "data": {"server_time": "..."}}`.
- Then every event, in the order published. A review's `review.queued` comes before its `review.started`. The server pings every 25 s; a browser answers by itself. What the client sends is ignored, apart from closing.
- **`resync`** (`data` is null): this connection fell behind and missed events (more than 1,024 waiting). Refetch what you show over the REST routes; do not trust the gap. Treat a reconnect the same way: events published while you were away are not replayed.

**Events are notifications, not data.** A payload carries ids, counts, a stage, a headline; never a review's findings, an error's text, a diff, guidelines or a token. Fetch the rest from the routes above. Each event is published right after the change is written, so a refetch on it sees the new state. The bus is inside the server process: one process per database, as the queue assumes.

| Kind | `data` | When |
|---|---|---|
| `review.queued` | `{id, pull: {repo, number} \| null, trigger: "manual" \| "auto", queued_ahead, follows}` | A review was queued (`POST /reviews`, the Review button, automatic review). `follows`: the earlier review a follow-up follows, else null. |
| `review.started` | `{id}` | A worker claimed it: it is `running`. |
| `review.stage` | `{id, stage}` | `fetching`, `splitting`, `dependencies` (only when packages are looked up for known vulnerabilities), `indexing` (only when the review is given context beyond the diff), `reviewing`, `checking`, `learnings` (only when findings are compared with what the repository dismissed), `summary` (only when the summary of the change is waited for), `reporting`. |
| `review.progress` | `{id, batches_done, batches_total, checks_done, checks_total}` | A part reviewed, a finding checked (also once when the guidelines are chosen, with zeros). |
| `review.finished` | `{id, pull: {repo, number} \| null, status: "done", headline, findings, posted_url \| null, follow_up_counts}` | It is `done`; `findings` is a count. `posted_url` when it was posted as it finished. `follow_up_counts`: for a follow-up, `{new, already_reported, lines_changed, whole}`, else null; a follow-up may change the outcomes of its pull request's earlier findings. |
| `review.failed` | `{id}` | It is `failed`; the sentence is the review's `error` (`GET /reviews/{id}`). |
| `review.posted` | `{id, posted_url}` | Posted to its pull request (as it finished, or by `POST /reviews/{id}/post`). |
| `review.post_failed` | `{id}` | Posting failed; the review stays done, and the sentence is its `post_error`. |
| `queue.changed` | `{running, queued, max_concurrent_reviews}` | After a review is queued, claimed, finished or failed, and after a settings change; once per repository for the reviews one look of automatic review queued. |
| `repository.changed` | `{id}` | Connected, removed, switched (`PUT`), or a look by automatic review changed what it shows (its first look, an error appearing or going, reviews queued); not on a look that changed only its time. |
| `pulls.changed` | `{repository_id}` | A review of one of its pull requests was queued (by the Review button; by automatic review, once per look however many it queued), or a merge check of one was set on GitHub or refused. |
| `limits.changed` | `{provider}` | The subscription's limits were read from a call's output, a window reset, or automatic reviews began or stopped waiting for one: read `GET /settings` (or `/reviews`). |
| `settings.changed` | `{max_concurrent_reviews, vulnerability_sources}` | `PUT /settings` (also a change of the ceilings or the models per job, which are not in the event: read `GET /settings`). |
| `webhooks.changed` | `{outcome}` | A delivery with a right signature arrived (`waiting`, or `ping` or `ignored` when it asks for nothing), or was dealt with: an `outcome` as `GET /webhooks` lists them. Which one is not said: read `GET /webhooks`. |
| `calibration.changed` | `{id, status, what}` | `what: "run"`: a calibration run was queued, started, finished or failed (`id`, `status`); `what: "labels"`: a point of run `id` was relabelled; `what: "lines"`: the decision model's lines were saved or put back to the default (`id` and `status` null). |
| `reply.changed` | `{id, review_id, finding_id, status}` | A reply to a review comment was taken up, answered, left as a draft or alone, or a person changed, sent or dropped its draft: read `GET /reviews/{review_id}/replies`. |
| `finding.withdrawn` | `{review_id, finding_id, confirmed}` | The model withdrew a finding after a reply (`false`), or an admin confirmed it (`true`). The ids are those it was first reported under; every review of the pull request may show it. |
| `insights.feedback` | `{review_id, finding_id, mark: "useful" \| "wrong" \| null, marked_by}` | A person marked a finding, or took the mark back (`null`). `marked_by` is their name, null when not recorded or taken back. |
| `insights.reactions` | `{review_id, findings}` | The reactions read on a posted review's comments changed (`findings`: how many findings' counts changed, or were read the first time). |
| `insights.outcomes` | `{repository, pull_number, state: "open" \| "closed" \| "merged"}` | A reviewed pull request's state, as read from GitHub, changed (outcomes worked out from it change). |
| `costs.budget` | `{month, state: "warning" \| "over", percent_used, warn_at_percent, auto_paused}` | This month crossed the warning threshold or the budget, upward; once per crossing (kept across restarts). A fall (the budget raised) publishes nothing, so a later crossing is published again. Checked after each review finishes or fails, when the budget is saved, at start and every 5 minutes. |
| `costs.changed` | `{month}` | The budget's settings were saved (`PUT /costs/budget`). |
| `guidelines.changed` | `{scope: "default" \| "repository", name, overridden}` | A default file's override was saved or removed (`name`: `react`), or a repository's guidelines were stored or removed (`name`: `owner/name`); `overridden` says whether a stored text is now in force. Never the text. |
| `learnings.changed` | `{id, repository, change: "added" \| "updated" \| "removed"}` | A learning was added, changed or removed; never its text. |
| `notifications.changed` | `{}` | A notification setting changed, a notice was written, or a message was sent, refused or put off. |

New kinds may be added; a client ignores kinds it does not know.

## How a pull request review runs

1. Queued (by the button, the API, or automatic review) with the pull request's current head; at most one review of a pull request is queued or running at a time. A follow-up is queued with the earlier review it follows and the head that one covered.
2. A worker fetches the pull request's diff from GitHub (for a follow-up: the comparison of the earlier head and the head now, or the whole pull request when the history was rewritten or the base branch was merged in), reads `.reviewer/guidelines.md` and `package.json` at its base branch (never its head), redacts secrets, reviews and checks, as for any review. A follow-up's findings are then matched against the earlier ones (`review.follow_up`).
3. When it is `done` and `post` is true, it is posted, and only then is it marked done, with `posted_url` or `post_error`. A failed review posts nothing; posting failing never fails the review. It is posted only if its repository is still connected at that moment. A follow-up posts one comment-only review with only its new findings as line comments and a summary with the counts; with nothing new, the summary alone (still saying when the review is incomplete). The preview and the edited post (`post-preview`, `post`) are the same draft.
