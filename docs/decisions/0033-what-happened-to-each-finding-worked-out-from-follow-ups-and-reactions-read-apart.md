---
status: proposed
date: 2026-12-21
decision-makers: the owner (B-33: measure accuracy from what happened after a finding was posted: its lines changed in a later commit, found again, the pull request merged with it untouched; reactions on the posted comments as a second source of marks, kept apart from the page's; the dashboard's shares with their counts, the acted-on rate, cost per addressed finding, the split by the second look's verdict; a badge per finding; a per-finding list for calibration); the parts marked below decided by the implementer, not yet reviewed by the owner
---

# What happened to each finding, worked out from the follow-ups, with reactions read apart

## Context and Problem Statement

The insights module (decision 0028) counts marks people give in the page, but few findings get one. Follow-up reviews (decision 0029) already say, for each earlier finding, whether the new commits changed its lines and it was not found again (`lines_changed`), whether it was found again (`already_reported`), or whether its lines were left as they were (`carried`). That, the pull request's final state, and the thumbs on the posted comments say what people did with a finding without asking them (backlog B-33, second part).

## Considered Options

Where the outcomes are worked out and kept:

- Stored per finding in the insights module's tables, written when a follow-up finishes and when a pull request closes.
- Worked out on demand from the review records (which now carry each follow-up's ids) and the pull requests' stored states.

How a pull request's final state is known: the code reviewer's poller noting pull requests that leave the open list; a job in the insights module with its own reads; a GitHub call per finding.

How reactions are read: per comment; one list of a posted review's comments; every review on every poll.

## Decision Outcome

- **On demand, nothing stored for outcomes** (decided by the implementer, not yet reviewed by the owner). `insights/outcomes.rs` is a pure function of the pull request's done reviews (oldest first) and its stored state. A later follow-up changes an earlier answer the next time it is asked (still there, then addressed), and nothing stored has to be corrected or can go stale. Stored is only what comes from GitHub (migration 2002): `pull_states` (state, head, when closed, when read) and `finding_reactions` (counts), and `github_reads` (when each job last ran).
- **The rules** (implementer). A finding is followed from the review that first reported it through each later done review of its pull request: in a follow-up's `lines_changed` → `addressed` (final); in `already_reported` → found again; in `carried` → lines untouched; a fresh whole review (not a follow-up) after it → `unknown`; a whole follow-up (force-push, base merged in) that did not find it again → `unknown`; a finding the second look rejected is not followed by later reviews (decision 0029), so a later follow-up makes it `unknown`. Then: open (as last read) and seen by a later follow-up → `still_there`; open and no later review → `unknown`; merged or closed at the head the last review covered → `left_as_is` (also for a finding of that last review itself, rejected ones included: no commit came after it); merged or closed at a head no review covered → `unknown`; the state never read → `unknown`. A finding a follow-up found again carries the first one's outcome and says so (`first`), and is counted once, as first reported. "Addressed" means its lines were changed afterwards, never "fixed"; every outcome comes with a sentence saying how it is known.
- **"Left as is" includes "found again" at the merged head** (implementer): `match_findings` does not record whether a found-again finding's own line changed, so a finding found again by the last review at the head that was merged counts as left as is (the problem was still there when merged), and its sentence says it was found again.
- **Pull request states: a job in the insights module** (implementer), every `REVIEWER_PULL_STATES_MINS` (default 60, 0 off): one list of open pull requests per repository with a pull request reviewed in the last 90 days, and one read (`GitHost::pull_state`) of a reviewed pull request that left the list; a closed one is not read again while it stays out of the list. No call per finding; the code reviewer's poller is unchanged. `GitHost` gains `pull_state` and `review_comments`, each with a default that answers an error, so other hosts and fakes compile.
- **Reactions** (owner's limits; the shape by the implementer): every `REVIEWER_REACTIONS_MINS` (default 60, 0 off), for each review posted in the last `REVIEWER_REACTIONS_DAYS` (default 14) with line comments, one list of that review's comments (GitHub's review id read from the posted address), `+1` and `-1` counts only (no author, no text), matched to findings by the draft's path and line; two findings on one line are not guessed. A run stops when the rate limit GitHub last gave is under 500 before its reset. Reactions are a second source (`github`) kept beside the page's marks (`page`): both are answered and shown, neither overwrites the other, and the dashboard counts them apart. When each job last ran is stored, so a restart does not read sooner.
- **Events** (implementer): `insights.outcomes` `{repository, pull_number, state}` when a pull request's state changes, `insights.reactions` `{review_id, findings}` when counts change. A follow-up changing outcomes is announced by its own `review.finished` (with `follow_up_counts`); the page refetches on all three.
- **After the harness's review of pull request #55** (implementer): a finding a follow-up found again is never `addressed`, even if the same follow-up also lists its lines as changed; `told_by` names only a later review; every endpoint works a finding's outcome out from its pull request's whole history (one query for all the pull requests in a period, `code_reviewer::finished_of_pulls`, on a new expression index, migration 1008), so a list and a single review never disagree; whether a state or reaction count changed is decided by one conditional upsert, so two writers never both publish; a low rate limit with no reset time holds for an hour only; one failed read or write is logged and the rest are read; a comment is matched by its review, path and `original_line` (GitHub sets `line` to null once the comment is outdated); the state is an enum (`open`, `closed`, `merged`, and `unknown` for any other word read back).
- **The record grows additively** (implementer): `pipeline::record::ReviewRecord` gains `head_sha`, `follow_up` (ids only) and `posted_at`, and, not serialized, where its posted line comments are; the code reviewer's records read four more columns and offer `finished_of_pull`.
- **Calibration** (owner): nothing is added to the Calibration page; `GET /api/insights/findings?days=` lists each finding's chance, verdict, page mark, reactions and outcome, for a later change to calibrate on real pull requests.

### Consequences

- Good: accuracy is measured from what people did, not only from the few findings they mark; the decision model's labels can be judged against it (outcomes per verdict).
- Good: no state to migrate or correct; a later follow-up or a state read changes the answers at once.
- Bad: every dashboard request works the outcomes out again from the period's records (cheap at this scale, like decision 0028's sums). A finding reported before the period is not counted, even when its outcome changed inside it.
- Bad: a pull request whose state was never read (the job off, no token, GitHub unreachable) has only `addressed` or `unknown` outcomes; "still there" is as of the last read.
- Bad: GitHub's answer to the review-comments list is assumed to carry `reactions` counts (as its documentation shows); a list without them is treated as not read, never as zero. Not yet checked against GitHub itself.

## More Information

Backlog B-33 (what remains is in its row). Decisions 0028 (the insights module) and 0029 (follow-ups and `match_findings`). Revisit when real pull requests show outcomes mostly unknown (for example, many force-pushes), or when sign-in (B-11) lets a mark carry who gave it.
