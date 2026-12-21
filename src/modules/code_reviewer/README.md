# Code reviewer

Ask for a review of a change, watch it run, read its findings; connect GitHub repositories, review their pull requests by hand or automatically, and post the reviews back to them as comments.

- **What you give it:** a checkout in the server's repos folder with a base (and a head, or the working tree), a pasted unified diff, or a pull request of a connected GitHub repository. Optionally your own guidelines.
- **What you get:** findings by severity, each pointing at a line, each checked a second time (confirmed, unsure or rejected; rejected ones are set apart, never removed), what was not reviewed and why, the guidelines used, and the actual cost (on a command-line agent's login: the tokens used and the tool's own figure, which is not a charge). For a pull request, the review posted to it as one GitHub review that only comments.

## API (under `/api`)

Every route, with its request and answer shapes and errors: [docs/api.md](../../../docs/api.md). Everything the page does is one of these; another front end can do the same.

| Route | What |
|---|---|
| `GET /repos` | `{repos: [name]}`: the git checkouts directly in the repos folder. |
| `POST /estimates` | `{repo, base, head?}` or `{diff}`, with `guidelines?`, `checks?` → `{estimate, guidelines}`. No model is called. `guidelines.notice` is set when the defaults will be used. |
| `POST /reviews` | The same body → 201 the review, queued. Pasted text that is no unified diff is refused with `/estimates`' 400, before anything is queued or written. |
| `GET /reviews` | The newest 50, with `review`, `usage` and `prompts` null. |
| `GET /reviews/{id}` | One review: `status` (queued, running, done, failed), `stage`, `progress`, `headline`, `review`, `usage`, `actual_usd`, `prompts`, `error`; for a pull request `pull`, `trigger`, `post`, `posted_at`, `posted_url`, `post_error`. |
| `GET /reviews/{id}/report` | The finished review as Markdown. |
| `GET /reviews/{id}/post-preview` | The words a finished pull request review would be posted with (`{body, comments, listed_in_body}`). 400 when it is no pull request review, not finished, failed, or already posted. |
| `POST /reviews/{id}/post` | Posts it now, as drafted or with `{body?, comments?: [{finding_id, body}]}`. At most once; 502 when GitHub refuses. |
| `GET /settings`, `PUT /settings` | `{max_concurrent_reviews, vulnerability_sources, known_vulnerability_sources, running, queued, provider, model, model_source}` (the provider and model read-only: set when the server starts); `PUT` takes `{max_concurrent_reviews?, vulnerability_sources?}` (only the keys given change, written in one statement, then `settings.changed` is published with what it wrote): a whole number from 1 to 16, and a list of known source ids (`osv`, `kev`; empty turns the check off). |
| `GET /github` | `{configured, source}`: whether the server has a GitHub token and where from (`environment`, `gh`). |
| `POST /repositories` | `{url}` → 201 the repository; 409 when connected already; 400 for a bad address, no access, or GitHub not connected. |
| `GET /repositories`, `GET /repositories/{id}` | Each with `auto_review`, `auto_since`, `auto_post`, `last_polled_at`, `last_error`, `reviews`. |
| `PUT /repositories/{id}` | `{auto_review?, auto_post?}`: only the keys given change. Switching automatic review on starts it from now. |
| `DELETE /repositories/{id}` | 204; its reviews are kept. Its queued reviews fail ("The repository was removed before this review ran."), in the same transaction. |
| `GET /repositories/{id}/pulls` | Its open, non-draft pull requests from GitHub now, each with its newest review here (`stale` when it has new commits since). |
| `POST /repositories/{id}/pulls/{number}/reviews` | `{guidelines?, checks?}` → 201 a review, queued (the Review button). Posted when it finishes if the repository's `auto_post` is on. |
| `GET /calibration` | The decision model's lines in force and where from (`flag`, `env`, `profile`, `file`), the default, the newest calibration run and the calibration of the newest finished one: counts, the whole-percent curve, the recommendation, the points. |
| `POST /calibration/runs` | `{}` → 202: runs the evaluation set (`REVIEWER_EVAL_DIR`) on the server's own models, off the request; uses model calls (said in the answer); one at a time (409); 400 when the second look is not the decision model or the folder is missing. |
| `POST /calibration/runs/import` | A stored `eval.json` → 201 a run of source `import` (scored again with the evaluation set when it has no points); 400 with no decision probabilities or another decision model. |
| `PUT /calibration/lines`, `DELETE /calibration/lines` | `{confirm_at, reject_at}` (fractions): store the current decision model's profile, or remove it (back to the instruction file's lines). |
| `PUT /calibration/runs/{id}/points/{key}` | `{label}`: a person labels a point of a finished run; the answer is the calibration worked out again. |

Errors are `{"error": "sentence"}` with a 4xx or 5xx status.

**Events.** What the module's jobs do is published to the shell's event bus and reaches any front end over `GET /api/events` (a WebSocket; [docs/api.md](../../../docs/api.md#events)): `review.queued`, `review.started`, `review.stage`, `review.progress`, `review.finished`, `review.failed`, `review.posted`, `review.post_failed`, `queue.changed`, `repository.changed`, `pulls.changed`, `settings.changed`, `calibration.changed`. They are published from where the change is written (the worker and its writer task, the poller, the handlers), right after the write succeeds, so a client that refetches on an event sees the new state. Payloads are notifications (`notify.rs`): ids, counts, a stage, a headline, never findings, error text, diffs, guidelines or tokens. The poller publishes `repository.changed` only when a look changed more than its time (its first look, an error appearing or going, reviews queued).

## Offered to other modules

Through the shell only (decision 0028): `finished_since(pool, since)` and `finished_one(pool, id)` read finished reviews as `pipeline::record::ReviewRecord` (no model text; at most 10,000 at once), and `queue_now(pool)` the queue (queued, running, the limit, the oldest wait). `records.rs`; read only. On the review page, each finding of a done review shows the insights module's mark buttons when `hook("insights.feedback")` is there.

## Tables (migrations 1000-1999)

| Table | What |
|---|---|
| `reviews` (1001, 1002) | One row per review: its request (JSON), status, stage, progress, result, usage, instructions used, error; for a pull request also `repository_id` (null once the repository is removed), `pr_number`, `head_sha` (the head when queued, then the commit reviewed), `trigger` (`manual`, `auto`), `post`, `posted_at`, `posted_url`, `post_error`. |
| `settings` (1002, 1003) | One row: `max_concurrent_reviews` (3 by default, 1 to 16); `vulnerability_sources` (`{osv,kev}` by default; empty turns the check off). |
| `symbols` (1005) | Each source file's names and definitions (a list of `shared::symbols::Symbol`, JSON, stored without paths), keyed by `blob`: the file's content id and the indexing rules' version (`index_repository::cache_key`, `<blob id>:rules-1`), with the `path` it was first seen at (for reading the table by hand; never returned) and `indexed_at`. Shared by every repository and revision: the same content has the same symbols, and a change to the rules is a new key, so a row is never stale and nothing is re-indexed when a branch moves. Rows of an older rules version stay until removed by hand. A list that cannot be written as JSON is left out and logged, never stored empty. Read and written by `symbols.rs` (`PgSymbols`, the pipeline's `SymbolCache`) in batches of 500; a failed read is a miss (the file is parsed again), a failed write is logged. Nothing deletes rows yet. |
| `repositories` (1002) | Connected GitHub repositories: `full_name` (unique whatever the case), `auto_review` and `auto_since`, `auto_post` (on by default), `last_polled_at`, `last_error`. |
| `decision_profiles` (1004) | The lines per decision model (`model`, `confirm_at`, `reject_at`, `updated_at`; `0 <= reject_at < confirm_at <= 1`). No row: the instruction file's lines. |
| `calibration_runs` (1004) | Calibration runs: `status` (`queued`, `running`, `done`, `failed`), `source` (`run`, `import`), the provider, review model and decision model, `points` (each decided finding's chance and label, relabels included), `summary` (counts and the recommendation when it finished), `error`, `usage`. At most one queued or running (a unique partial index). |

## How it runs

- **The queue and its limit:** at most `settings.max_concurrent_reviews` reviews run at once (3 by default, 1 to 16, set on the Settings page or `PUT /settings`); the rest wait, oldest first. There are always 16 workers; a worker claims a review only while fewer than the limit are running, and every claim takes the same Postgres advisory lock in its transaction, so the check and the claim cannot interleave and the limit cannot be exceeded (`db::claim`). A new limit applies to the next claim; running reviews are never stopped.
- **Workers** (`worker.rs`) claim the oldest queued review, read the vulnerability sources as the Settings page has them now (if that read fails, the dependency check does not run and the review lists the dependency files as not checked, "the settings could not be read", so it reads incomplete; never the server's defaults, which could switch on a check someone switched off), and run the pipeline. A pull request review with `post` set is posted as it finishes, and marked done with the posted address or the reason it could not be posted, in one update. A failed review posts nothing; posting failing never fails the review.
- **Context beyond the diff:** `start` hands the pipeline a `PgSymbols` cache (the `symbols` table) through `Config.context.cache`, with the runtime's handle: the pipeline runs off the runtime (`spawn_blocking`), so the cache blocks only its own thread while it reads or writes. A pull request's files are indexed at its head commit through GitHub's tree; a checkout in the repos folder is indexed in memory (the pipeline's rule). `GET /reviews/{id}` carries `review.context`, the page shows it as one line under the guidelines, and a running review shows "Reading the repository for context beyond the diff…" in the stage `indexing`. `REVIEWER_CONTEXT=off` turns it off for the server.
- **Automatic review** (`poller.rs`) starts only when GitHub is connected. Every `REVIEWER_POLL_SECS` (60, at least 15) it lists the open, non-draft pull requests of each repository with `auto_review` on and queues those opened at or after `auto_since` that have no review yet (`model::to_auto_review`), with trigger `auto`. Each pull request is reviewed automatically once; new commits are left to the Review button. Each repository's look is recorded (`last_polled_at`, `last_error` as a sentence); one failing never stops the others.
- **Removing a repository** fails its queued reviews and turns `post` off on its running ones in the same transaction as the delete (`db::delete_repository`), and a review is posted by itself only while its repository is still connected and its `post` is still on, both read again right before posting (`model::may_post_automatically`); otherwise `post_error` is "The repository was removed, so the review was not posted." Once committed, the removal publishes `repository.changed`, `review.failed` for each queued review it failed, and one `queue.changed`. One window remains and is accepted: a repository removed after that last read and before GitHub answers; that review is posted. A person can still post such a review with `POST /reviews/{id}/post`: they chose it.
- **The decision model's lines** (`calibration.rs`, decision 0026): when a review starts, the worker sets its lines from the server's flags or environment (`--confirm-at`/`--reject-at`, else `REVIEWER_CONFIRM_AT`/`REVIEWER_REJECT_AT`, never mixed), else the profile of the configured decision model, else none (the instruction file's); a profile that cannot be read leaves the file's lines, said in the log, and the review records which it used (`second_look`). A calibration run is the evaluation set run through `pipeline::evaluate` in a blocking task, one at a time (held in the process while its task lives, and by a unique index in the table). It is claimed only while still queued, and its end is written only over `running` (tried three times); a run left queued or running with no task behind it (its last write failed, its task stopped, or a previous process) is marked failed at start and by the next start, so it never blocks later runs.
- **Posting** follows the repository's `auto_post` as it was when the review was queued (`model::queue_pull`). With it off, `post-preview` and `post` let a person read and edit the AI's draft first; the file and line of each comment always come from the stored review.

## The page (`ui/web/`)

| File | What |
|---|---|
| `index.js` | Registers four pages: Reviews (`/reviews`), Repositories (`/repositories`), Settings (`/settings`) and Calibration (`/calibration`), and the header's "now running" widget. |
| `calibration.js` | The Calibration page: what the second look is and which model takes it; the lines in force and where they come from; two sliders (a range and a number box each, keyboard usable, the reject line kept below the confirm line) and, as they move with no request, the table and sentence of what those lines do on the last run and a strip chart (inline SVG, a shape and colour per label, the lines as markers, a text summary for screen readers); the recommendation and "Use the recommended lines"; Save and "Back to the default"; the points with a control each to relabel them (changed in place, never redrawn while used); "Run the evaluation set now" (asks again, saying it uses model calls) and "Import a stored run". Follows `calibration.changed`; the sliders are never moved by the server once a person moved them, until saved. |
| `now.js` | The header widget: "Reviewing owner/name #12 · checking 3 of 8 · 2 waiting" linking to that review, "3 reviews running · 2 waiting" linking to the list, nothing while idle. Counts from `queue.changed`, stage and progress from the review's events; it asks the API when a review starts and on a resync. |
| `live.js` | The views' side of the events: `listen` (subscribe, and a function that unsubscribes), `debounced` (one request per burst, 300 ms), `fallback` (ask on a timer only while the live connection is down). |
| `settings.js` | Reviews running at the same time, how many run and wait now (from `queue.changed`), the sources of known vulnerabilities (a labelled checkbox per source the server knows, with a line on what it is, and its own Save, disabled until the server's list has loaded, so a list it never loaded is never sent), and which model the server uses. The field and the checkboxes follow `settings.changed` only while nobody has changed them since they were saved. |
| `reviews.js` | Ask for a review of a checkout or a diff; the recent reviews (a pull request one shows `owner/name #12`, an `auto` badge, `posted`), refetched when any review's status or stage changes. The form is never redrawn. |
| `review.js` | One review (with the second look's model and lines when the decision model checked): its place in the queue or its progress (stage and progress events patch the card in place), then the context beyond the diff it used in one line, then findings, each with its OWASP category and CWE as badges when it has them, and a count per OWASP category; for a pull request, which one, and whether it was posted (link), why not, or a Post button. An open post preview is never redrawn by an event. |
| `repositories.js` | Connect a repository; the connected ones with their two switches and Remove (confirmed in the page); one repository's configuration and open pull requests with Review and Post buttons. Both follow `repository.changed`, `pulls.changed` (a pull request the poller picked up appears without a reload) and the status of the reviews the table shows. |
| `post-preview.js` | The preview before posting: the summary and each line comment as text fields, "Leave this one out", a count, Post and Cancel. |
| `parts.js` | Small shared pieces: money, times, badges, fields, switches. |

Views update from events, never on a timer while the page's live connection is up; while it is down they ask every few seconds instead (2 s for a review, 3 s for the list and 5 s for a repository while a review is under way; 5 s for Settings and Calibration). All text from GitHub, a repository, a model or an event is set as text, never as HTML.

## Limits

- A checkout must already be in the repos folder (`REVIEWER_REPOS_DIR`): this module does not clone or fetch.
- A pasted diff is kept in a file only until its review ends; guidelines given with a request are stored with it.
- GitHub only; one token for the whole server (the environment's, or the server machine's `gh` login), read at startup.
- Automatic review polls: a new pull request is seen within `REVIEWER_POLL_SECS`. At most 1,000 open pull requests per repository are read.
- Line comments are capped at 30 per review; the rest go in the summary.
- Local use: no sign-in, one server process per database (posting by hand is guarded against a double post within the process: the guard for the review is taken before its row is read and checked, and let go after the result is written; the post runs in a task of its own, so a client that disconnects mid-post does not let the guard go early).
