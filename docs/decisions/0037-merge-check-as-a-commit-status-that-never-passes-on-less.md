---
status: accepted
date: 2026-12-22
decision-makers: the brief of backlog B-17 (the setting, the states, what must count), implementer (the rest, not yet reviewed by the owner)
---

# A merge check as a commit status that never passes because less was looked at

## Context and Problem Statement

The harness only comments, so a team cannot hold a merge on what it finds (backlog B-17). A check that branch protection requires is trusted without being read: a wrong green is worse than none. Follow-ups (decision 0029) look only at the new commits, and rules hold findings back (decision 0034), so the newest review alone does not say whether the pull request is clean.

## Considered Options

How GitHub is told: a commit status; a check run (needs a GitHub App); a review that requests changes (the harness never does).

Where it lives: a tool `set_status`; a pure rule in `shared` with the sending in the code reviewer.

Findings held back below the posting minimum: count; do not count.

A way past a false alarm: a finding marked wrong; a button on the review; both.

## Decision Outcome

From the brief: off by default, set per repository at `critical`, `major` or `minor`; `pending`, `success`, `failure`, `error`, and never `success` for an incomplete review; no model or repository text in it; secrets and known vulnerabilities always count, findings the second look rejected do not; a pass by hand is for one commit with a required reason; failing to set it never fails a review.

Decided by the implementer, not yet reviewed by the owner:

- **A commit status**, context `reviewer`: it works with the token there is. A status belongs to a commit, not to a pull request, so when several open here share one, the worst of their checks is sent, with its number, and the others' pages say whose is shown.
- **No new tool.** The rule is pure (`shared/merge_check.rs`) and sending is one method of `GitHost`; when, on which commit and how often is the module's.
- **Held-back findings count.** The repository chose the check's line apart from what it posts, and nobody said such a finding is wrong. As the author cannot see it on the pull request, the settings warn when the check is the stricter one, and the description and the posted summary say it. `HeldBack::counts_for_check` makes every new reason choose; `Dismissed` (decision 0035) answers no.
- **A dismissal can turn the check green, and it is said** (asked for by the coordinator when B-15 was merged): the description, the posted summary and the page give the number not counted. Never for a critical finding, a secret or a known vulnerability: no learning holds those back, and the rule counts them even if one were stored so. One a person posts by hand all the same counts, and the summary sent says so. One already posted and dismissed later still counts until the check is passed or the whole pull request is reviewed again: a follow-up does not compare again what was reported before.
- **A follow-up keeps what still stands.** Already in decision 0029: findings reported and carried with their lines untouched. Added: held-back ones, which were left out because the author was never told; whether an earlier review was incomplete, which makes the check an `error` until the pull request is reviewed whole again; and an earlier finding found again on unchanged lines but now doubted or graded lower, which still counts, at the graver of the two severities (a model asked twice may answer differently, and that is no fix). The last also changes what the next follow-up compares with: such a finding stays "already reported" at that severity, where a doubted one used to be dropped and could be posted again. A whole review replaces all of it with its own judgement.
- **Changed lines end it.** An earlier finding whose lines changed and that was not found again no longer counts, and the description and summary say so: nobody checked that the problem is gone.
- **Nothing to review passes** when nothing earlier counts and nothing was missed, and says it was that: a change to lock files alone would otherwise never merge.
- **The button only.** "Pass this check" writes the time and the reason (kept here, not sent to GitHub, since it may name what is wrong). Marks belong to the insights module, and a mark is about quality measured later, not leave to merge. Who passed it is added with sign-in (B-11), for which the column `passed_by` waits; until then the server's log has the time, the review and the pull request.
- **Written, then sent.** What a commit's check should say is a row before any request, so a restart sends what was not and settles what was left `pending`. One task at a time sends a commit's status, always as the rows are then. No answer, a 5xx or a rate limit (a 429, or GitHub's 403 for one): three tries, each after the seconds GitHub names (`Retry-After`, or until its limit starts again) up to 120, else after 5 and 30 seconds; asked to wait longer, it stops and says so. Any other refusal once. A start sends what is left eight commits at a time. A person can send it again, also for a review from before the check was on.
- **The line in force when the review starts** is the one it is judged at, as for the other rules. A head the review did not cover, because newer commits came first, is settled as not reviewed.

### Consequences

- Good: a required check fails closed: no review, half a review or a forgotten finding never reads as a pass.
- Bad: a commit nobody reviews has no status, and GitHub waits: skipped drafts, bots and branches, automatic review off or paused, the server down. The page and the README say so.
- Bad: a false alarm stays until its lines change, a whole review clears it, or a person passes it, commit by commit.
- Bad: a pull request with a failing check that was closed still counts for another one on the same commit; pass it or review it again.
- Bad: until there is sign-in, anyone who reaches the server can pass a check, unnamed, which includes authors who reach it. The README says to keep them off. The same person can dismiss a kind of finding below critical, which passes it for every later review.

## More Information

Backlog B-17. Decisions 0029, 0033, 0034. Not run against GitHub itself. Revisit with a GitHub App (check runs can say more and annotate), and with B-11 for who may pass.
