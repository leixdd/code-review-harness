---
status: proposed
date: 2026-12-21
decision-makers: the owner (what to see and the module, B-33); the parts marked below by the implementer, not yet reviewed by the owner
---

# An insights module adds up each review's record and people's marks on findings

## Context and Problem Statement

The owner wants to see how the reviewer is doing on real reviews, to know what to improve (backlog B-33): cost and time, requests that got no answer, what the second look said, which instructions, model and provider were used, and whether findings were right. Each review already stores its result, usage and instructions in the code reviewer's `reviews` row, but nothing adds reviews up, and nothing records whether a finding was right. A module may not import another, so the new feature cannot read the code reviewer's tables or types directly.

## Considered Options

For the review data:

- A copy: the code reviewer writes a record into a table of the insights module when a review ends (a hook in its worker).
- On demand: the insights module asks for the records of a period each time, through functions the shell hands over, and adds them up in Rust.
- SQL over the code reviewer's JSON columns from the insights module.

For the record's shape: a type in the code reviewer (the shell maps it field by field to the insights module's own), or one plain type below both.

For a mark on a finding: per person with history, or one mark per finding, the last given.

## Decision Outcome

- **A new module `insights`** (the owner's direction) with its own table, routes, page and migrations (2000-2999).
- **On demand, no copy** (decided by the implementer, not yet reviewed by the owner). The code reviewer offers `finished_since`, `finished_one` and `queue_now` (`records.rs`, read only); the shell builds `insights::Reviews` from them when both are on; the insights module adds them up in Rust (`model.rs`, pure and tested). Nothing is stored twice, the worker is untouched, and a review stored before this change has a record too. Reading 90 days of JSON each time is fine at an in-house tool's scale; at most 10,000 records are read at once and the answer says when more were left out.
- **The record is a plain type in the pipeline layer** (`pipeline::record::ReviewRecord`, decided by the implementer): it is derived from what a run stores, both modules may use it, and it carries no model text (no title, comment or reason), only ids, labels, counts and times.
- **What was not counted is now counted, additively** (implementer): `ChatUsage` gains `retries`, `out_of_tokens` and `unusable_replies`, `ClassifierUsage` gains `retries`, serde-defaulted and left out at 0, so stored usage loads and reads 0. Time per stage was already in `usage.stages`.
- **One mark per finding, the last one given; undo deletes it** (implementer). There is no sign-in, so there is no "who"; a table keyed by review id and finding id, with no foreign key to the other module's table (a mark whose review is gone is never counted). A mark is published as `insights.feedback` (ids and the mark).
- **Marks are anonymous until sign-in exists** (B-11, parked by the owner): the whole API has no sign-in, so anyone who can reach it can set, change or take back any mark, and no author is kept. Recording who marked waits for B-11.
- **On by default** (implementer): `REVIEWER_MODULES` now defaults to `code_reviewer,insights`, so an upgraded server runs migration 2001 and serves the new routes, the marking ones included, without a configuration change; `REVIEWER_MODULES=code_reviewer` keeps it off.
- **The mark buttons are the insights module's**, offered to the code reviewer's finding cards through the page registry's `provide`/`hook` (implementer); with the module off the review page has none.
- **Every rate is two counts in the API**, never a fraction alone, so a front end always shows its denominator (the owner's rule for the page, applied to the API by the implementer).
- **Groups** (implementer): a review of two stacks counts under each; severity and tool are per finding, so the review-level figures (cost, time, requests) are not shared out and are `null` there; the model group is provider, chat model and, when it checked, the decision model; periods are calendar days in UTC by the day a review finished.
- **`GET /api/metrics` is the insights module's** (implementer): JSON, not the Prometheus format; with the insights module off there is none. GitHub's rate limit is what the last answer's `x-ratelimit-*` headers said, kept in `shared::github` for the process.

### Consequences

- Good: a prompt, model or provider change can be judged on real reviews, per instructions fingerprint and per model; requests with no answer are visible at a glance instead of by reading one review by hand.
- Good: the code reviewer's worker, poller, model and queries are unchanged; its new file only reads.
- Bad: the dashboard reads and parses each review's JSON on every request; past tens of thousands of reviews in a period it would need a stored record or SQL aggregation.
- Bad: one mark per finding with no "who": two people disagreeing overwrite each other, and anyone who can reach the API can change the marks (no sign-in until B-11).
- Bad: marks are the only measure of accuracy until acting on a finding (a later commit) and reactions on the posted comment are read.

## More Information

Backlog B-33; what remains is in its row. The evaluation set (decision 0022) measures the reviewer on known cases before a change; this measures it on real pull requests after.
