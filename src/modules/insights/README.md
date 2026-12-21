# Insights

How the reviewer is doing on real reviews, so the owner knows what to improve: each finished review's record added up over a period and broken down, a person's mark on a finding (useful or wrong), and the server's health.

- **What you give it:** nothing; it reads the code reviewer's finished reviews (through the shell) and the marks people give on a review's page.
- **What you get:** for 7, 30 or 90 days (any 1 to 365 over the API), in total and per repository, stack, severity, tool, provider and model, and instructions fingerprint: reviews, the incomplete-review rate, findings, the share marked useful and wrong of those with a mark, the second look's verdicts, cost, cost per finding marked useful, the median run time, requests with no answer, out of tokens, unusable or asked again; reviews and cost per day. Every rate is answered as two counts, so a front end always shows the denominator. And `GET /api/metrics` for the server's health.

## API (under `/api`)

Every route with its shapes: [docs/api.md](../../../docs/api.md#insights).

| Route | What |
|---|---|
| `GET /insights?days=30` | The dashboard: `totals`, `by.{repository,stack,severity,tool,model,instructions}` (each a list of groups), `daily`, `reviews_available`, `truncated`. |
| `GET /insights/reviews?days=30` | Each review finished in the period, newest first, as its record (`pipeline::record::ReviewRecord`) with its marks. |
| `GET /insights/reviews/{id}` | One finished review's record with its marks; 404 when it is not finished or not there. |
| `GET /insights/reviews/{id}/feedback` | `{review_id, feedback: [{review_id, finding_id, mark, marked_at}]}`. |
| `PUT /insights/reviews/{id}/findings/{finding}/feedback` | `{mark: "useful" \| "wrong"}`: marks a finding of a finished review (the mark replaces an earlier one); 404 when the review or the finding is not there, 400 for another mark. |
| `DELETE /insights/reviews/{id}/findings/{finding}/feedback` | Takes the mark back: 204 whether or not there was one. |
| `GET /metrics` | The queue now (`queued`, `running`, `limit`, `oldest_wait_secs`), reviews done, failed and incomplete in the last hour and day with their requests and provider errors, and GitHub's rate limit as its last answer told it. Works in API-only mode. |

**Events.** A mark set or taken back is published as `insights.feedback` `{review_id, finding_id, mark}` (`mark` null when taken back), right after it is written.

**Who marks.** Nobody is signed in: the server has no sign-in (backlog B-11, parked), so a mark is anonymous. Anyone who can reach the API can set, change or take back any mark, and no author or history is kept, only the last mark per finding. Until B-11, the marks are as trustworthy as the network the server is on.

**On by default.** `REVIEWER_MODULES` defaults to every module (`code_reviewer,insights,costs,guidelines`), so a server upgraded without setting it runs migration 2001 and serves these routes, the marking ones included. To keep the module off, leave it out of the list (for example `REVIEWER_MODULES=code_reviewer,costs,guidelines`); its table, if made, is kept.

## Tables (migrations 2000-2999)

- `finding_feedback` (2001): one mark per finding of a review, keyed by the review's id and the finding's id (`f-1`), with when it was given. No foreign key to the code reviewer's `reviews` (another module's table); a mark whose review is gone is never counted.

Nothing about a review is copied here: the records are read from the code reviewer's rows each time (`code_reviewer::finished_since`, at most 10,000 at once, the newest kept, `truncated` said).

## With other modules

It imports none. It declares in `mod.rs` the plain functions it wants (`Reviews`: the reviews finished since a time, one finished review, the queue now); the shell builds them on the code reviewer's `finished_since`, `finished_one` and `queue_now` when both are on. With the code reviewer off it still answers, with no reviews (`reviews_available: false`, `queue: null`).

In the page it offers the code reviewer's finding cards their mark buttons through the registry (`provide("insights.feedback", feedbackFor)`); the review page shows them only when the hook is there.

## Page (`ui/web/`)

- `index.js`: registers the Insights page (`/insights`) and provides `insights.feedback`.
- `dashboard.js`: the period, the totals, the two per-day bar charts (inline SVG, with a table view), the breakdown table; follows `review.finished`, `review.failed`, `insights.feedback` and `live.resync`, and asks every 30 s only while the live connection is down.
- `feedback.js`: the Useful and Wrong buttons on a finding; pressing the pressed one takes the mark back; marks given elsewhere arrive as events.

## Not built yet

Whether a finding was acted on (its line changed in a later commit), marks from reactions on the posted GitHub comment, a finding dismissed, structured logs, and Prometheus-format metrics.
