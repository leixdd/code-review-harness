---
status: proposed
date: 2026-12-21
decision-makers: owner (the module, what to show, the budget, its threshold, warn or pause automatic review); the implementer for what is marked below, not yet reviewed by the owner
---

# A costs module with a monthly budget that warns and can pause automatic review

## Context and Problem Statement

Automatic review spends money with nobody pressing a button (backlog B-08). The owner asked for what each review, repository and month cost, split into the chat model and the decision model, with reviews on a login counted apart and unknown costs never shown as $0; one monthly budget that warns at a threshold and when over, in the page and on the event bus; and a setting for what happens over the budget: warn, or pause automatic review while manual reviews still run.

## Considered Options

- Where the figures come from: (a) the code reviewer's rows, read as `ReviewRecord`s through the shell (the insights module's way), with the split worked out once in the record; (b) a sum query in the code reviewer handed over as a new function; (c) a table of costs kept by the costs module from events.
- How the pause reaches the poller: (a) a plain function the shell hands the code reviewer ("may automatic reviews be queued now?", default yes); (b) the poller reading the costs table.
- How "once per crossing" is kept: (a) the level last published per month stored in the module's table; (b) in memory.

## Decision Outcome

Chosen: 1(a), 2(a), 3(a).

- **Decided by the owner:** the module and its page; the split by model; logins apart with the tool's figure labelled "reported by the tool, not a charge"; unknown costs counted and said; one budget, none by default; the threshold (default 80%); a header notice on every page through the registry; `costs.budget` once per crossing; `warn` (default) or `pause_auto`; a pull request skipped for the budget is picked up later; the repository page says why; a straight-line projection, none in the first 3 days; the poller never imports `costs`.
- **Decided by the implementer, not yet reviewed by the owner:**
  - `pipeline::record::Charges` on each record (`billing`: `api`, `login`, `none`, `unknown`; `chat_usd`, `decision_usd`, `reported_usd`), worked out from the stored usage. On a login the chat model counts as $0 billed and the decision model's calls are billed. A review that never started is $0 (`none`); one that ran with no usage stored, or with a provider this build does not know, is unknown. A review with any part unknown (the decision model called with no price) is wholly unknown: not in the sums, counted. The code reviewer's records query takes an optional upper bound (`finished_between`; `finished_since` is it without one), so insights and costs share one query.
  - A month is the calendar month (UTC) in which the review finished; failed reviews count.
  - The spend is read on demand, not stored: a month is read whole, page by page, through the code reviewer's `finished_between` (the shared query with an upper bound; 10,000 a page, at most 50 pages, then the month is said not to be read whole). A month not read whole is said per month and on the budget (`complete: false`), and its spend is a lower bound: a level it shows is real, it may be too low. If this month's spend cannot be read at all, the state is `unknown` with the reason, never $0.
  - Who may change the budget: anyone who can reach the API, as for everything else on this server until sign-in (B-11, parked by the owner). A low budget with `pause_auto` stops automatic review on every repository; no author or history is kept.
  - The budget is checked at start, after each `review.finished` or `review.failed` heard on the bus, every 5 minutes and when saved. Upward crossings into `warning` or `over` are published; a fall (budget raised) is stored without an event, so the next crossing is published again. A jump from `ok` straight to `over` publishes `over` only. `costs.changed` is published when the settings are saved (so the header notice follows a change made elsewhere).
  - The gate answer is reused for 10 s; when the budget or the month's spend cannot be read the gate answers "may queue" (a broken budget never stops reviews), logs it, and the Costs page and the header notice say "Budget not checked". A save of the budget and its check hold the same lock as the background check, so a check that read the old settings never stores its answer after the save; the partial update is one statement. While paused the poller does not ask GitHub at all and does not update `last_polled_at`; a change of the answer publishes `repository.changed` for each repository with automatic review on. Repositories answer `auto_paused` (the sentence, or null) only while their automatic review is on.
  - Budget limits: above $0 up to $1,000,000, rounded to cents; threshold 1-99%. Over means spent at or above the budget.
  - The 12-month chart draws every month in one colour with the current budget as a dashed line (past months are not judged against today's budget).

### Consequences

- Good: no module imports another; the costs module works with the code reviewer off; a crossing is published once across restarts; a paused pull request needs no bookkeeping to be reviewed later.
- Bad: every check reads this month's records (fine at today's volumes, not at tens of thousands a month); the pause is seen by the poller only at its next look (up to `REVIEWER_POLL_SECS`); reviews already queued or running when the budget is crossed still run; unknown costs are not in the spend the budget is checked against.

## More Information

Built on branch `feature/costs`; run against stand-in GitHub and model servers and a scratch database (README of the module, CLAUDE.md Status). The marketing harness's costs module was read as a reference (months in UTC, the budget's levels); its budget only warns and counts the estimate of queued jobs, which this one does not yet.
