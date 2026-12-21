---
status: proposed
date: 2026-12-21
decision-makers: the owner (leixdd) asked for B-03 (review only what changed since the last review, do not repeat findings already posted, a per-repository switch on by default, Review again by hand, one review at a time per pull request, the newest head once, a fallback to a whole review after a force-push, a new tool to match findings); the rest was decided by the implementer, not yet reviewed by the owner (marked below)
---

# Follow-up reviews of new commits, matched against the earlier findings

## Context and Problem Statement

Automatic review covered a pull request once (decision 0015); new commits were left to the Review button, which reviewed the whole pull request again and posted every finding again. Real pull requests get several pushes, so either the later commits went unreviewed or the same findings were posted again and again. Backlog B-03.

## Considered Options

- Review the whole pull request again on each new head, and post everything.
- Review the whole pull request again, and post only findings not posted before.
- Review only the commits since the head an earlier review covered, and post only findings not reported before (with a whole review when the history was rewritten).

## Decision Outcome

Chosen option: **review only the commits since the last reviewed head, match the findings against the earlier ones, post only the new ones.** The owner asked for this. How:

- **Detecting.** Each review stores the head it covered (`reviews.head_sha`, as before) and, for a follow-up, the review it follows and that review's head (`follows`, `since_sha`, migration 1006). The poller, for each repository with automatic review and `review_new_commits` on, queues a follow-up for each open pull request whose head differs from the head of its newest finished review. "Review again" on the page (`POST …/pulls/{n}/reviews`) does the same by hand; `{"full": true}` reviews the whole pull request instead.
- **One at a time.** A review of a pull request is queued only when none of it is queued or running, checked and inserted in one transaction under an advisory lock for that repository and pull request (`db::insert_pull`); the review a follow-up follows is chosen in the same transaction, so a review finishing meanwhile cannot leave a follow-up of an older one. The API answers 409 otherwise.
- **Trust.** The earlier head and findings are never read from a request's JSON (`Source::Pull.since` is `serde(skip)`); the queue stores only the followed review's id and its head, and the worker uses that review only after checking it is a finished review of the same repository and pull request at that head. Heads are full commit ids (40 or 64 hex), never a branch, a tag or a short id. A follow-up reads the pull request's head when it runs, and the next look compares from the head it covered, so commits that arrive while a review runs are reviewed once, at the newest head, after it.
- **The range.** `GitHost::compare` (GitHub's comparison, with a default that says the host cannot compare, as `tree` does); `fetch_pull_request` uses the range when the head descends from the earlier head (`ahead`) and the base branch was not merged into the pull request since; otherwise (`behind`, `diverged`, the base merged in, or a comparison failing) it reviews the whole pull request and says why (`review.follow_up.whole`, the scope, the posted summary).
- **A merge from the base branch** (decided by the implementer after the harness's review of pull request #50): when the author merges the base into the pull request's branch, the range from the earlier head would hold the base's changes, which are not the pull request's. It is detected by the merge base of the base branch with the pull request (`GitHost::merge_base`, GitHub's `merge_base_commit`): the same at the earlier head and the new head means no merge from the base. When it moved, the follow-up reviews the pull request's own diff (from its merge base, as a first review does) and matches its findings against the earlier ones with lines not moved, as after a force-push, saying "the base branch (main) was merged into it since c1aaaaa, so the whole pull request (its own changes only) was reviewed". This was chosen over cutting the range down to the hunks also in the pull request's diff: simpler, and never wrong about which lines are the pull request's; it costs a whole review after each merge from the base. The context beyond the diff is read at the new head, as for any pull request review.
- **Matching** is a new tool, `match_findings`, with no model.
- **Posting** uses the same draft as before (`post_review::draft`), which leaves out findings already reported, adds the follow-up's counts, and lists the earlier findings whose lines changed; with nothing new (no new finding, not even one the check thinks is wrong, which is listed as in any review) it is the short summary alone, still saying what was not reviewed, findings dropped and unchecked findings. The auto-post switch, the preview-and-edit path and the guard against a double post are unchanged.

The following are **decided by the implementer, not yet reviewed by the owner**:

- **The matching rule (conservative: unsure means new).** A new finding is the same as an earlier one when all hold: the same `source` (a secret never matches a model finding); the same file after following a rename in the diff between the two heads; the earlier line moved through that diff (lines inserted or removed above it shift it; a changed line maps to the line that replaced it) lands within 3 lines of the new one (15 when the history was rewritten and lines cannot be moved); and the titles are alike: the same words in order, or at least half their distinct words shared (lower case, three letters or more, plain endings taken off, a short list of words that name no problem left out), or at least a quarter when both carry the same CWE or OWASP tag. Each finding matches at most one other, closest first. A repeat costs a duplicate comment; a finding wrongly hidden costs a missed bug, so the bar is high. Comments and severities are not compared (models reword and re-grade).
- **What counts as reported.** The earlier findings are the newest finished review's findings the check did not reject (one found again keeps the review and id that first reported it) and the earlier findings it carried: those not found again whose lines the new commits left as they were, moved to the new head. A finding whose line was changed is not carried (if the problem returns it is new), and nothing is carried past a whole review (it saw every line). Findings of a review that was never posted (auto post off and nobody pressed Post) still count as reported: a person chose not to post them.
- **"Addressed?"** lists earlier findings whose own line the new commits changed or removed (or whose file they deleted) and that were not found again; never a claim that the problem is fixed. After a whole review nothing is said about earlier lines.
- **Retrying.** A head whose newest review failed is not queued again on every look; the next commit is (Review again works at any time).
- **The switch** applies only while automatic review is on, is on by default for every repository (the migration's default), and does not affect Review again. Follow-ups are not limited by `auto_since`: any pull request reviewed here gets them, also one opened before automatic review was switched on and reviewed by hand, so switching automatic review on can review (and post) new commits of older pull requests at once. The page's switch says so.
- **The page.** A pull request lists its reviews in order with each follow-up's range and counts; its button reads Review, Review again (new commits since) or Review whole again; a follow-up's page says which review it follows, labels each finding new or already reported, and lists "Addressed? Earlier findings whose lines were changed".

### Consequences

- Good: later commits are reviewed by themselves, quickly (a smaller diff, fewer model calls), and the pull request is not flooded with the same comments.
- Good: one review per pull request at a time, so pushes in quick succession cost one review, not one per push.
- Bad: a reworded duplicate on a moved line can be posted again (the rule prefers that to hiding a finding); a problem that spans the old and new lines may be judged on the new commits alone.
- Bad: each merge of the base branch into the pull request costs a whole review (its own diff). Commits pushed between two looks of the poller are reviewed together.
- Bad: the stored `carried` list grows with findings never found again whose lines never change, until a whole review.

## More Information

- Tests: `match_findings` (moved lines, a rename, a deleted file, near-duplicates, true differents, a shared CWE, a rewrite), `fetch_pull_request` (range, identical, diverged, a failed comparison, a revision that could be an option), the pipeline end to end with a fake host and model, the draft and the report, the module's choices (`to_follow_up`, `follow_from`, `earlier_findings`).
- End to end against a stand-in GitHub (a commit graph with compare and merge bases) and a stand-in model, 2026-12-21 (and again after the review of pull request #50, with a merge from the base): a first review; a new commit reviewed as the range with only the new finding posted; a commit with nothing new posted as the summary alone with one earlier line changed; a force-push reviewed whole with the notice; two commits pushed while a review ran reviewed once at the newest head; the switch off queuing nothing; Review again, its two 409s and a full review; the preview and an edited post of a follow-up.
- Revisit when real pull requests show the rule repeating or hiding findings; the evaluation set has no follow-up cases yet.
