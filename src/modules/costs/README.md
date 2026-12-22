# Costs

What the reviews cost, and one monthly budget that warns, so automatic review cannot spend money unseen.

- **What you give it:** a monthly budget in US dollars (none by default), a warning threshold (80% by default) and what happens over the budget (`warn`, the default, or `pause_auto`), on the Costs page or over the API.
- **What you get:** per review, per repository and per calendar month (UTC): the billed cost, split into the chat model (and what of it summaries of changes cost) and the decision model; this month against the budget with a straight-line projection; a notice in the page header on every page from the threshold on; a `costs.budget` event once per crossing; and, with `pause_auto`, automatic reviews held back while over.

## What is counted

- **Answers to replies** (decision 0043): each reply a model was asked about, by when, in the billed sums, with their own count and part (`replies`, `replies_usd`; `replies_unknown` with no known bill, `replies_at_least` with only the least it was, `replies_reported_usd` of `replies_reported` on a login); in none of the reviews' counts. The budget counts them.
- **At least:** a summary of the change given up before it answered may have been billed, for an amount nobody told us: the review stays in the sums and `at_least` counts it.
- **Billed** is what was charged per call: the chat model's calls on the API, and the decision model's calls (on a login too, where they are the only charge). The figures are `pipeline::record::Charges` on each review's record, worked out from the review's stored usage.
- **On a login** (Claude Code, OpenCode): the chat calls are not charged. These reviews are counted apart, and the tool's own dollar figure is shown apart as "reported by the tool, not a charge". It is never added into a billed sum.
- **Unknown cost** (a provider this build does not know, a price missing, a review that ran with nothing stored): the review is counted and said ("N reviews with an unknown cost, not in this sum"), never added as $0. A review that never started (removed from the queue) cost nothing.
- A month is a calendar month in UTC, by when the review finished. Failed reviews count: their calls were made.
- The spend is never stored here; it is added up from the code reviewer's reviews each time, a month read whole page by page (`finished_between`, 10,000 a page, at most 50 pages). A month not read whole is said (per month in the 12-month history, `complete: false` and a sentence on the budget), and its sums are a lower bound: the budget's level may then be too low, never too high.
- If this month's spend cannot be read at all, the budget's state is `unknown` with the reason, never $0 or "under budget"; the Costs page and the header say "Budget not checked", and automatic review is not held back for it (logged).

## The budget

- **Levels:** `none` (no budget), `ok`, `warning` (at or above the threshold), `over` (at or above the budget).
- **Warnings:** on the Costs page; in the page header on every page (a status widget through the page's registry: "Budget 85% used", "Over budget"); and published once per crossing on the event bus as `costs.budget` `{month, state, percent_used, warn_at_percent, auto_paused}`. The level reached is kept in the table (`alert_month`, `alert_level`), so a restart does not publish again. A level that goes down (the budget raised) is stored too, so crossing again later is published again. A new month starts from nothing published.
- **When checked:** at start, after each `review.finished` or `review.failed` on the bus, every 5 minutes (a new month), and when the settings are saved.
- **Projection:** the spend so far divided by the share of the month gone. It is a straight-line estimate and is said to be; none in the first 3 days.
- **Over the budget:** `warn` (reviews go on) or `pause_auto`: automatic reviews and follow-ups are not queued while over; manual reviews still run, with the warning shown. The code reviewer's poller asks the shell's gate before each look; the shell builds it on this module's `auto_paused`. A pull request not queued for it is not marked: it is queued at the first look once the budget allows (raised, or a new month). The repository pages say why automatic review is paused. If the budget cannot be read, the gate answers "may queue": a broken budget never stops reviews.

**Who can change it.** An admin; each change is in the audit log (decision 0036).

## API (under `/api`)

Every route with its shapes: [docs/api.md](../../../docs/api.md#costs). All work in API-only mode.

| Route | What |
|---|---|
| `GET /costs?month=YYYY-MM` | One month (the current one by default): `totals`, `by_repository`, `top` (the 10 most billed reviews), `truncated`, `reviews_available`. |
| `GET /costs/months` | The last 12 months, oldest first, each with its sums. |
| `GET /costs/budget` | The budget, this month's spend against it, `state`, `projection_usd`, `auto_paused` and its reason. |
| `PUT /costs/budget` | `{budget_usd?, warn_at_percent?, on_exceed?}`; the keys given change, in one statement; `budget_usd: null` removes the budget. Publishes `costs.changed`, then checks the month; answers the saved settings even when the check cannot be made. |

## Tables (migrations 3000-3999)

- `cost_budget` (3001): one row: `monthly_usd` (null: none), `warn_at_percent` (1-99, default 80), `on_exceed` (`warn` or `pause_auto`), the level last published and its month.

## With other modules

It imports none. It declares in `mod.rs` the plain function it wants (`FinishedBetween`: the reviews finished between two times, as records, a page at a time); the shell builds it on the code reviewer's `finished_between` (the query the insights module's `finished_since` uses, with an upper bound). It offers `auto_paused`, which the shell hands the code reviewer as its `AutoGate`. With the code reviewer off it still answers, with no reviews (`reviews_available: false`); the budget can still be set. With this module off, automatic review is never paused.

## Page (`ui/web/`)

- `index.js`: registers the Costs page (`/costs`) and the header notice.
- `costs.js`: this month (spent, budget, a bar with the threshold marked, the projection, unknown costs and the pause said), the budget's form, the last 12 months as an inline-SVG bar chart with the budget as a dashed line (a bar chooses the month; a table view), the chosen month's totals, a table per repository and the most expensive reviews with links. Follows `review.finished`, `review.failed`, `costs.budget`, `costs.changed` and `live.resync`; asks every 30 s only while the live connection is down.
- `notice.js`: the header notice.

## Not built yet

A budget per repository; holding back a manual review that would go over; the estimate of reviews still queued counted against the budget (the marketing harness counts it).
