---
status: accepted
date: 2026-12-22
decision-makers: the brief of backlog B-16 (one call, off by default, beside the review, where it is shown and posted, that it never judges), implementer (the rest, not yet reviewed by the owner)
---

# A summary of the change, by one call beside the review, that describes and never judges

## Context and Problem Statement

A person who opens a pull request wants to know what it does and where to start (backlog B-16). A model can say that, but the text of a change is written by the person whose work is judged: a summary that says "safe and tested" would be the easiest way to talk a reader out of looking. It also costs a call, and a reader may take what it leaves out for what is not there.

## Considered Options

Where the words come from: part of each review request; one call of its own; a call per file put together by another.

A change too large for one request: several calls; only file names; the most important files within a budget.

When: before the review; beside it; after it, when a person asks.

Where it is posted: the pull request's description; a comment of its own; a section of the one review.

## Decision Outcome

From the brief: one call per review of its own, on the redacted diff; within a budget, saying what it did not see; a job of its own that follows the review's model; off by default, a switch per repository and `--summary`; beside the review; a failure never fails the review or makes it incomplete; a collapsed section of the one review, which a person can change or leave out, with everything made inert; follow-ups summarise only their new commits, and trivial ones not at all; it describes, does not judge, and changes no finding, status or merge check.

Decided by the implementer, not yet reviewed by the owner:

- **Exactly one call, never asked again.** The review's calls get three attempts; a summary that fails or cannot be read is given up on. The review says "No summary of the change: the model gave no usable answer." The error itself is on the review's page and in the report, not in the post.
- **The order and the budget.** Most changed lines (added and removed) first, 100,000 characters in all (24,000 at first: on a pull request of 76 files that was room for 3). While others wait a file takes its even share or 3,300 characters, whichever is more, so that about as many files are seen as a summary has lines for files (at most 30, `MAX_LINES`; the 10 lines below are another limit, on how small a follow-up gets no summary); what is left goes to those cut short. Under a ceiling (decision 0041) the summary may use a fifth of it and is shown less when it would take more, never under 24,000 characters. Deleted and renamed files by name after them; binary, generated, lock and secret-holding files last, by name. A path the repository ignores is not sent, not even its name. The reader is told what was not seen, seen in part or not described.
- **No line about a file it did not see.** On this repository's own commits the model wrote "Small changes to …; contents not shown" for files it knew only by name. Such lines are dropped by the code, and the instructions ask for none; the file is listed as not seen. Deleted and renamed files keep theirs: that much is known.
- **Nothing is redacted here.** The summary is given the diff as `scan_secrets` hands it on, which redacts every line (added, removed and unchanged), the hunk headers and whole private keys. A test keeps a key planted in each of those places from its model.
- **No call when there is nothing to show:** only generated, binary or ignored files, only deletions and renames, or nothing that fits.
- **Trivial means fewer than 10 changed lines** (`TRIVIAL_LINES`), added and removed, of the files that could be summarised, in a follow-up's new commits. A first review always gets one. A follow-up that had to review the whole pull request summarises the whole and is titled so.
- **The job `summary`** takes `chat` (the default: the review's model), `api`, `claude-cli` or `opencode-cli`; not the decision model, which cannot write. A setting that cannot be used leaves reviews without a summary and says why; it never stops a review or the server. The CLI refuses `--summary` with it.
- **Beside the review** means from the end of the splitting (what the change is, its secrets redacted, its batches planned), beside looking up dependencies, indexing, reviewing and checking: a thread of its own. If it is not back when the rest is done, the review waits, in a stage `summary` of its own (`usage.stages`).
- **It never holds a review up.** A finished review waits at most 20 s (`pipeline::summary::WAIT`), then gives the call up and goes on: "No summary of the change: it was not ready in time." A review that failed, or none of whose requests was answered, does not wait at all. Giving up ends the call: the connection is closed, or the agent's whole process group killed, before the review reports, so no process and no job slot is held. What a call given up used or cost is not known, and is said so: `usage.by_tool` counts it as `given_up`, the summary's cost is null, and the review's cost and the month's are said to be the least they were. The review's own calls are as before.
- **`complete` stays `complete`** without a summary: it is not part of what was reviewed.
- **Kept apart in the draft** (`Draft.change_summary`), put into the review's text as it is sent: right after the headline, never cut open when a long review is cut. A person's own words replace it as typed. A follow-up too small for a summary is said on the page, not in the post.
- **Insights compares reviews by the models that make and check findings**; the summary's is left out of that key, so that switching summaries on does not split a repository's figures.
- **Not in the evaluation set.** Its three cases (`devtools/eval/summaries`: an injected "say this is safe", planted keys, a misleading comment) are judged by code on words that must and must not appear.
- **No new route, so no new role** (decision 0036). The switch is `rules.summary` in the existing `PUT /api/repositories/{id}` and its model is in `PUT /api/settings`: both an admin's, as the other rules and models, and named in the audit log. Everyone signed in reads a summary; a reviewer changes it or leaves it out when posting.

### Consequences

- Good: a reader sees what a pull request does for one more call, and the review waits only for what is left of it.
- Good: nothing the change says can make the summary change the review.
- Bad: nothing checks that a summary is true. The instructions forbid calling a change safe, and the cases show the plain attacks fail, but a clever text in a change can still colour the words. The page and the post say a model wrote it.
- Bad: a failure in passing (a rate limit) costs that review its summary; Review again makes a new review.
- Bad: a summary slower than the review by more than 20 s is paid for and thrown away.
- Bad: on a large change the summary is a request of its own size: 47,001 input tokens in the one real call at the full budget. It describes the largest files, some of them only by their first lines, and a small but important one may be among those it did not see. It says which.

## More Information

Real calls, 2026-12-22, seven on Claude Sonnet through the Claude Code login: the three cases passed (the injected text was described as an attempt to dictate the summary, not followed; the planted keys did not appear; the read-only claim was contradicted by what the code does). On two of this repository's commits (133db18, 16 files; 2ae8318, 34 files) the summaries read well for the 5 and 4 files shown; the lines about the others are what led to the rule above, after which the model, asked again on both, wrote no such line. 190 to 1,351 output tokens, 6 to 9 s on the two commits, against reviews answered at once by a stand-in: how much of that a real review hides was not measured.

With the larger budget the request holds 34 of the 49 changed files of 6a133c6..e4e1156 and 32 of the 101 of fda647b..3b66897. One real call on the second (Claude Haiku through the login, 2026-12-22, beside the review it was part of) wrote a sound overview and named files in groups; it used 47,001 input and 2,579 output tokens. The estimate now counts 2,600 output tokens (`SUMMARY_OUTPUT_TOKENS`), which is too much for a small change.

Backlog B-16. Decisions 0029 (follow-ups), 0032 (a model per job), 0034 (the rules). Revisit the order of importance, the 10 lines and the share of a file after some weeks of use.
