# Insights

How the reviewer is doing on real reviews, so the owner knows what to improve: each finished review's record added up over a period and broken down, a person's mark on a finding (useful or wrong), what happened to each finding of a pull request afterwards, the reactions on the posted comments, and the server's health.

- **What you give it:** nothing; it reads the code reviewer's finished reviews (through the shell) and the marks people give on a review's page.
- **What you get:** for 7, 30 or 90 days (any 1 to 365 over the API), in total and per repository, stack, severity, tool, provider and model, and instructions fingerprint: reviews, the incomplete-review rate, findings, the share marked useful and wrong of those with a mark, the second look's verdicts, cost, cost per finding marked useful, the median run time, requests with no answer, out of tokens, unusable or asked again; reviews and cost per day. Every rate is answered as two counts, so a front end always shows the denominator. Of the findings of pull request reviews with a known outcome: the share addressed, still there and left as is, the acted-on rate (addressed of known), cost per addressed finding, and the same split by the second look's verdict. The `+1`/`-1` reactions on posted comments, counted apart from the page's marks. And `GET /api/metrics` for the server's health.

## API (under `/api`)

Every route with its shapes: [docs/api.md](../../../docs/api.md#insights).

| Route | What |
|---|---|
| `GET /insights?days=30` | The dashboard: `totals`, `by.{repository,stack,severity,tool,model,instructions}` (each a list of groups, each with `outcomes`, `outcomes_by_verdict`, `reactions`, `cost_per_addressed_usd`), `daily`, `reviews_available`, `truncated`, `github_reads`. |
| `GET /insights/reviews?days=30` | Each review finished in the period, newest first, as its record (`pipeline::record::ReviewRecord`, a follow-up's ids included) with its marks, reactions and outcomes. |
| `GET /insights/reviews/{id}` | One finished review's record with its marks, reactions and outcomes; 404 when it is not finished or not there. |
| `GET /insights/reviews/{id}/feedback` | `{review_id, feedback: [{review_id, finding_id, mark, marked_at}], reactions: [{finding_id, up, down, read_at, source: "github"}]}`. |
| `GET /insights/reviews/{id}/outcomes` | `{review_id, pull: {repository, number, state} \| null, outcomes: [{finding_id, outcome, why, told_by, first?}], reactions, github_reads}`: the review page's badges. |
| `GET /insights/findings?days=30` | Each finding of the period by ids: `{review_id, finding_id, finished_at, repository, pull_number, severity, tool, verdict, chance, mark, reactions, outcome, first}`, for calibrating on real pull requests later. No model text. |
| `PUT /insights/reviews/{id}/findings/{finding}/feedback` | `{mark: "useful" \| "wrong"}`: marks a finding of a finished review (the mark replaces an earlier one); 404 when the review or the finding is not there, 400 for another mark. |
| `DELETE /insights/reviews/{id}/findings/{finding}/feedback` | Takes the mark back: 204 whether or not there was one. |
| `GET /metrics/prometheus` | The same figures as `GET /metrics`, in Prometheus's text format. |
| `GET /metrics` | The queue now (`queued`, `running`, `limit`, `oldest_wait_secs`), reviews done, failed and incomplete in the last hour and day with their requests and provider errors, and GitHub's rate limit as its last answer told it. Works in API-only mode. |

**Events.** A mark set or taken back is published as `insights.feedback` `{review_id, finding_id, mark}` (`mark` null when taken back), right after it is written. Reactions whose counts changed: `insights.reactions` `{review_id, findings}`. A reviewed pull request's state changed: `insights.outcomes` `{repository, pull_number, state}`. A follow-up that changes outcomes is announced by its own `review.finished`.

## Findings withdrawn (decision 0043)

`withdrawn` counts the findings the model withdrew after a reply, each once as first reported. It is the model's word about itself, so it is in no mark, outcome or false-alarm figure: the finding keeps the outcome it has, and is counted there once. `withdrawn_dismissed` says how many of them a person dismissed as well.

## Findings held back (decisions 0034 and 0035)

A finding held back (below the repository's minimum severity, or the same kind as one its team dismissed) was not posted. It counts in `findings` and `verdicts`, but not in `feedback`, `reactions` or `outcomes`, so it moves no false-alarm figure; `held_back` `{findings, dismissed, below_severity}` counts them apart, each under one reason with the marks on them (`{findings, useful, wrong}`). A `useful` one there means a real problem was hidden. One a person posted by hand counts like any other. Dismissing a finding that was itself held back changes none of this: it keeps `unknown`.

## What happened afterwards (decision 0033)

`outcomes.rs`, pure: each finding of a pull request review is followed from the review that first reported it through the later done reviews of its pull request (by the ids each follow-up records: `lines_changed`, `already_reported`, `carried`), then the pull request's state as last read.

- `addressed`: a later follow-up found its lines changed and did not find it again. Always worded "its lines were changed afterwards", never "fixed".
- `still_there`: later follow-ups found it again or its lines unchanged, and the pull request was open when last read.
- `left_as_is`: merged or closed at the head the last review covered, the finding still there.
- `dismissed`: a person turned it down ("Don't flag this here"; from the learnings module, through the shell), whatever became of its lines. It is then no other outcome; who, when and the learning's id come with it, and one found again is dismissed in both reviews. Removing the learning brings the earlier outcome back; one only switched off still counts, as the finding was turned down all the same (decision 0044).
- `unknown`: no later review, a whole review after a force-push that did not find it, a fresh whole review after it, a rejected finding a later follow-up did not follow, a finding held back from posting (its author was not shown it; in a list of findings only, the counts leave it out), closed after commits no review covered, or the state not read.

Worked out each time it is asked (decided by the implementer): a later follow-up changes an earlier answer with nothing stored to correct. Every endpoint works it out from the pull request's whole history (one read for all the pull requests in view), so a finding reads the same in a list as on its own. A finding a follow-up found again has the first one's outcome (`first`) and is counted once.

**How each rate treats a dismissed finding.** It is in `known`, the denominator of every outcome's share, and never in `addressed`: dismissing can lower the acted-on rate, never raise it, and it raises the cost per addressed finding only by taking one out of `addressed`. It is not a mark: the shares useful and wrong do not move. A finding both dismissed and marked wrong is one in `outcomes.dismissed` and one in `feedback.wrong`; `outcomes.dismissed_marked_wrong` says how many, so "turned down either way" is `dismissed + wrong - dismissed_marked_wrong`. `held_back` counts later findings of the same kind that were not posted, not this one.

**Reading GitHub** (`jobs.rs`), with the shell's git host (the code reviewer's GitHub and token), at most once a minute checking whether each job is due (its last run is in `github_reads`):

- pull request states every `REVIEWER_PULL_STATES_MINS` (60; 0 off): one list of open pull requests per repository with one reviewed in the last 90 days; one read of a pull request that left it (then not again while closed);
- reactions every `REVIEWER_REACTIONS_MINS` (60; 0 off), for reviews posted in the last `REVIEWER_REACTIONS_DAYS` (14): one list of each posted review's comments; `+1` and `-1` counts only, matched to findings by the draft's path and line (two on one line are not guessed);
- a comment is matched by the review it belongs to, its path and the line it was posted on (`original_line`: GitHub sets `line` to null once new commits make it outdated);
- a run stops while GitHub's rate limit as last seen is under 500 before its reset (with no reset time, for an hour after it was seen); one failed read or write is logged and the rest are still read;
- whether a state or a count changed is decided by one conditional upsert, so two runs at once never both publish it.

Reactions are marks of their own (source `github`), never merged into the page's marks (source `page`): both are answered and shown.

**Who marks.** A reviewer or an admin (decision 0036). The mark keeps their name (`marked_by`, migration 2003; null, "not recorded", for older marks and on a server without accounts). There is one mark per finding, the last given: another person's replaces it, and the audit log keeps both acts.

**On by default.** `REVIEWER_MODULES` defaults to every module (`code_reviewer,insights,costs,guidelines,learnings,accounts`), so a server upgraded without setting it runs migration 2001 and serves these routes, the marking ones included. To keep the module off, leave it out of the list (for example `REVIEWER_MODULES=code_reviewer,costs,guidelines,learnings`); its table, if made, is kept.

## Tables (migrations 2000-2999)

- `finding_feedback` (2001): one mark per finding of a review, keyed by the review's id and the finding's id (`f-1`), with when it was given. No foreign key to the code reviewer's `reviews` (another module's table); a mark whose review is gone is never counted.
- `pull_states` (2002): a reviewed pull request's state (`open`, `closed`, `merged`), head and closing time as last read, by repository (lower case) and number.
- `finding_reactions` (2002): the `+1` and `-1` counts on a finding's posted comment as last read; no author, no text.
- `github_reads` (2002): when each reading job last ran.

Outcomes are not stored. Nothing about a review is copied here: the records are read from the code reviewer's rows each time (`code_reviewer::finished_since`, at most 10,000 at once, the newest kept, `truncated` said).

## Metrics (`metrics.rs`, decision 0044)

`GET /metrics` and `GET /metrics/prometheus` are two writings of one `Figures`. Counted since the start (`server/counters`, in memory, `_total`): reviews by outcome and duration, model requests, tokens and cost, findings, webhook deliveries, polls, replies by what came of them. Read (gauges): the queue (at most every 5 s), the last day's reviews (every minute), the subscription's windows and what holds automatic reviews, GitHub's rate limit as last seen. However many scrape at once, one reads and the others wait for it; a failed reading is kept 5 s too, leaves out its own gauges and is said (`reviewer_metrics_read_failed`, `database_reads_failed`); the rest is answered all the same. The tests read the text back with a strict parser; `promtool check metrics` had no complaint on a real scrape.

## With other modules

It imports none. It declares in `mod.rs` the plain functions it wants (`Reviews`: the reviews finished since a time, one finished review, the finished reviews of given pull requests, the queue now); the shell builds them on the code reviewer's `finished_since`, `finished_one`, `finished_of_pulls` and `queue_now` when both are on, and hands it the git host to read (`GitHubReads`) and `Handed`: the findings people dismissed, the counters, the subscription's limits, each absent when its module is off (a dismissed finding then has the outcome it had). With the code reviewer off it still answers, with no reviews (`reviews_available: false`, `queue: null`).

In the page it offers the code reviewer's finding cards their mark buttons, outcome badges and reactions through the registry (`provide("insights.feedback", feedbackFor)`); the review page shows them only when the hook is there.

## Page (`ui/web/`)

- `index.js`: registers the Insights page (`/insights`) and provides `insights.feedback`.
- `dashboard.js`: the period, the totals, what happened afterwards (in total and per second-look verdict), the two per-day bar charts (inline SVG, with a table view), the breakdown table (outcomes, reactions and cost per addressed finding in every group); follows `review.finished`, `review.failed`, `insights.feedback`, `insights.reactions`, `insights.outcomes` and `live.resync`, (and `learnings.changed`), and asks every 30 s only while the live connection is down.
- `feedback.js`: the Useful and Wrong buttons on a finding; pressing the pressed one takes the mark back; marks given elsewhere arrive as events. Beside them, apart: the outcome badge (its tooltip, on hover or focus, says how it is known) and the reactions read from GitHub.

## Not built yet

Calibrating the decision model on real pull requests (the data is at `GET /insights/findings`).
