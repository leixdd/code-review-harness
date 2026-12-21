# Code reviewer

Ask for a review of a change, watch it run, read its findings.

- **What you give it:** a checkout in the server's repos folder with a base (and a head, or the working tree), or a pasted unified diff. Optionally your own guidelines.
- **What you get:** findings by severity, each pointing at a line, each checked a second time (confirmed, unsure or rejected; rejected ones are set apart, never removed), what was not reviewed and why, the guidelines used, and the actual cost.

## API (under `/api`)

| Route | What |
|---|---|
| `GET /repos` | `{repos: [name]}`: the git checkouts directly in the repos folder. |
| `POST /estimates` | `{repo, base, head?}` or `{diff}`, with `guidelines?`, `checks?` → `{estimate, guidelines}`. No model is called. `guidelines.notice` is set when the defaults will be used. |
| `POST /reviews` | The same body → 201 the review, queued. |
| `GET /reviews` | The newest 50, without findings. |
| `GET /reviews/{id}` | One review: `status` (queued, running, done, failed), `stage`, `progress`, `headline`, `review`, `usage`, `actual_usd`, `prompts`, `error`. |
| `GET /reviews/{id}/report` | The finished review as Markdown. |

Errors are `{"error": "sentence"}` with a 4xx or 5xx status.

## Limits

- A checkout must already be in the repos folder (`REVIEWER_REPOS_DIR`): this module does not clone or fetch.
- A pasted diff is kept in a file only until its review ends; guidelines given with a request are stored with it.
- Local use: no sign-in, one server process per database.
