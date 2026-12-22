---
status: accepted
date: 2026-12-22
decision-makers: the brief of backlog B-06 (a ceiling in dollars or input tokens, planned from the estimate with a running total as second guard, plain rules of risk, everything left out listed, the rest reviewed on request), implementer (the rest, not yet reviewed by the owner)
---

# A ceiling per review, spent on the riskiest files first, that never reads as complete

## Context and Problem Statement

A very large pull request was reviewed in full, at whatever it cost (backlog B-06). A limit is simple; the danger is what it hides: a review of a third of the files that looks like a review, or a change that pushes its own bad file out of sight by being large.

## Considered Options

What is limited: the number of files or lines; dollars; tokens; dollars or tokens, by what the provider has.

Which files: the diff's order; a model's judgement; plain rules on paths and facts.

When it is reached: stop in the middle; choose beforehand from the estimate; both.

What the status is: complete with a notice; a status of its own; incomplete.

The files left out: review everything again without a ceiling; review only them, as a continuation.

## Decision Outcome

From the brief, with its later corrections (the ceiling is topped up; an estimate names no file for certain): US dollars where the review has a known price and input tokens otherwise; a server default, a repository's own and CLI flags, off possible; every model call counted; the order fixed before the first call, and requests taken in that order as long as what was really used, what is held for calls under way and the next request fit; a finding whose check did not fit posted as unchecked, never dropped, never confirmed; plain, deterministic rules of risk on paths and facts we compute; what was left out always listed; the free checks on every file; a cut review never clean, never a green merge check, never retried in a loop; the rest on request; left-out files not forgotten by follow-ups.

Decided by the implementer, not yet reviewed by the owner:

- **One of the two holds, never both.** A review on the API has only the dollar ceiling, one on a login only the token ceiling. The CLI refuses one that cannot hold the review back rather than ignore it. A job on a login beside a priced review costs nothing and counts nothing; in tokens every call counts, the decision model's too.
- **The server's default is $1.00, or 1,000,000 input tokens; the CLI's is off.** Usual changes cost cents: with the default model about $0.007 a request, so $1.00 is about 140 requests of 24,000 characters of diff, and with a model at $3 and $15 per million about 14. A million tokens is about 30 to 100 requests, by how much context they carry. So the default is felt only by a change nobody reads whole anyway, or on an expensive model. On the CLI a person sees the estimate and is there to stop it.
- **0 is off; empty is "not said here".** A repository's own goes over the environment's, which goes over the Settings page's, which goes over the default.
- **The points of risk** are in `src/tools/split_diff/README.md`. The order is used whenever a ceiling is in force, also when everything fits, so a change that grows by one file is not reviewed in another way.
- **The ceiling is topped up** (`src/pipeline/batches.rs`). The plan gives only the order. A request that does not fit waits for the calls under way, then for the second looks of what was found so far, and is asked about again after each; only with nothing left to wait for is it left out, and the later, smaller ones are tried. So which files at the edge get in depends on what the ones before really used, and two reviews of the same change can differ there: the review says so. Chosen for good beforehand, as first built, room kept for the worst was never given back, and an ordinary change could be cut though it would have fitted.
- **What is kept is corrected as calls end.** When calls use more than expected, the room kept for the next ones and their second looks grows by the same factor (never below the expectation), so a model that thinks at length does not leave its last findings unchecked.
- **The estimate says "likely all", "may be cut" or "will be cut"**, from the expected use and the most it could be. Expected counts 1.5 findings a request (25 stored real reviews of at least 7 requests had 0.6 to 2.0, 1.23 on average) and is doubted by 30%: below that, "likely all", without naming a file.
- **A file is reviewed whole or left out.** One in several requests is started only when the rest of it is expected to fit too; one too large is left out and the next is tried, so a huge generated-looking file does not use up the rest. Each request counts with what its reply and the second looks at 4 findings, each with the hunk it is on, are expected to use; the summary of the change comes off first, and may take at most a fifth of the ceiling: a larger one is shown less of the change, though never less than 24,000 characters. Where exact fixes are asked for (decision 0042) the reply is counted 23% longer and each second look a little larger.
- **The running total holds what calls under way are expected to use**, so parallel calls cannot all pass at once. A review request holds its reply's second looks as well, in the same step, until its findings are known; then the room for those really found stays, and no other request can slip in between. What can still go over is what the calls already under way use beyond the estimate. A call that was sent and failed counts what its failure says it used, or else what was expected of it, and the review says how many were counted so; one never sent, refused outright (a 4xx answer) or turned away by the subscription's limit counts nothing. The review's cost still shows only what a provider reported. A refused call is not counted as failed and not asked again; the files of a refused request are left out like the others.
- **A cut review is `incomplete`**, not a new status: everything that already treats an incomplete review with care does so here. The files are kept apart in `Review.cut`, not in `skipped`. When only second looks did not fit the status stays, since every file was read, and it is said.
- **The metrics tell a cut review from one where something went wrong** (decision 0044): it counts as `incomplete`, and `reviewer_reviews_cut_by_ceiling_total` counts those incomplete for nothing but the ceiling, so an alert on incomplete reviews can leave them out.
- **Never retried by itself:** automatic review takes each pull request once and follows up only on a new head, and neither looks at the status.
- **Review the rest is a continuation**, not "everything again": a review row of its own that follows the cut one at the same head. It sees the whole diff for the free checks, sends the model only the files left out (and any that failed), carries the first part's findings as a follow-up does, and has a ceiling of its own, the one in force then. Only the newest finished review of a pull request can be continued, and only while the head is the same; after new commits those are reviewed first and the files stay listed, with the button, on that review. When it covers them all, the two count as one whole review of that head.
- **A reviewer may review the rest, but not lift the ceiling**: that is an admin's, in Settings or the repository's rules. The rest therefore takes several presses for a very large change; each is a person's choice to spend again.
- **Only for pull requests.** A checkout or a pasted diff has no head that can be compared; the page says what to do instead.
- **Files left out stay listed** by every later follow-up under the name they have then, without those deleted, until they are reviewed or the whole pull request is. A file whose new lines a follow-up reviewed is still listed: the rest of its change was not read.
- **The estimate route uses the saved models and ceilings**, as a review started then would. Before, it used only the environment's.
- **A renamed file is judged by both its paths**, the riskier counting, so a move to a harmless name does not take it down the list. Code and configuration under `docs/` are what they are anywhere else.
- **The subscription's limit is another thing** (decision 0039). A review whose requests that limit refused goes back to the queue, ceiling or not, and runs under the ceiling in force when it starts. One that its ceiling left with nothing to send is finished, not queued again: it would end the same way after the reset. A webhook's delivery is the poller's own look, so it does not review a cut head again either.
- **A finding whose check the ceiling cut gets no one-click fix**, as any that is not confirmed (decision 0042). Each part of a review that was continued offers the fixes of its own files.
- **The evaluation set has no ceiling**, whatever the environment says, so its requests are byte for byte as before.

### Consequences

- Good: no review costs much more than somebody chose, and what was not read is said in every place the review is.
- Good: nothing written in a change moves a file down the list.
- Bad: which files at the edge are reviewed is not the same twice, since it depends on what the calls before them used. The order itself is.
- Bad: near the ceiling requests wait for one another, so a cut review takes longer than its files alone would. The last part of a ceiling, less than one more request with its second looks, stays unused.
- Bad: rules on names are coarse. A dangerous change in `src/util.ts` comes after a harmless one in `src/auth/`. A change can also add many risky-looking files to use the ceiling up: it cannot hide that, but somebody has to press the button.
- Bad: a merge check that is required now blocks a very large pull request until the rest is reviewed or an admin passes it.

## More Information

**What a login adds to a request.** Claude Code sends instructions of its own with every call. On the 23 cases of the stored evaluation run (2026-12-21, Sonnet) that took one request each, the tool counted 1,873 to 2,646 input tokens more than our estimate (characters divided by 4), 2,156 on average. `LOGIN_CALL_TOKENS` is 2,650, the most of them. It covers what four characters to a token misses too. OpenCode was not measured.

**One real review**, 2026-12-22: this repository's commits fda647b..3b66897 (101 reviewable files, 32 requests) on Claude Haiku through the Claude Code login, with a ceiling of 200,000 input tokens. Seven files were chosen, all of sign-in and its guard; 7 review calls used 92,759 tokens and 11 second looks 112,634, 205,393 in all: 2.7% over, by calls already under way. 7 of the 18 findings were left "not checked", and said so.

That was too many. A second look is shown the whole hunk its finding is on, and all of a new file is one hunk: it used 10,239 tokens on average where about 4,050 were kept. Since then the room kept for second looks counts the hunk. The same change was then run again on a stand-in that uses tokens as the real run did and finds three things a request: 5 files instead of 7, every finding checked, 136,123 tokens used.

**A second real review** of the same commits, with the same model and ceiling, the summary on: 17 of 101 files in 5 requests, all 7 findings checked, none left "not checked", 149,632 tokens used (reviews 57,314, second looks 45,317, the summary 47,001). It was made without exact fixes (decision 0042), which are on by default since. With them the same ceiling plans 4 files, not 17: the 17 were expected to use 197,403 tokens, so the little more each request then keeps room for leaves one request of 13 small files out. On the stand-in those 4 files used 129,766 tokens. How well the room fits a real review with exact fixes is not measured. The summary's request used 47,001 tokens where about 29,700 were expected; the 5 review requests averaged 11,463, near the 10,800 or so expected of an average one. Why is not known from one call, so the estimate's rule was left as it is; the running total counted what was really used.

**A third real review** (2026-12-22), topped up and with exact fixes and the summary on, same commits, model and ceiling: 8 of 101 files in 6 requests, 176,906 tokens used (88% of the ceiling), all 10 findings had their second look, none left "not checked". The plan before had 4 files for it. (Reviews 67,101, second looks 62,804, the summary 47,001.) The files that come first are the largest, which is why 8 files fill it.

**The defaults cut none of five ordinary changes.** This repository's own merges, on a stand-in with one-click fixes and the summary on, using what the real reviews did (input 1.3 times the estimate, 2 findings a request, all checked; 4,600 output tokens a review and 540 a check), the priced model at $0.30 and $1.20 per million:

| Change | Files | Expected tokens | Used of 1,000,000 | Expected | Used of $1.00 |
|---|---|---|---|---|---|
| B-19 | 31 | 255,591 | 311,100 | $0.106 | $0.149 |
| B-31 | 33 | 323,915 | 372,714 | $0.137 | $0.186 |
| B-13 | 93 | 473,930 | 557,221 | $0.202 | $0.280 |
| B-16 | 72 | 439,615 | 503,677 | $0.186 | $0.254 |
| B-11 | 101 | 696,501 | 827,083 | $0.291 | $0.404 |

Far worse than any real one (4 findings a request, input 1.6 times the estimate; priced: 15,000 output tokens a review and 2,500 a check) the first four still fit whole, up to 893,202 tokens and $0.847, and B-11 is cut: 81 of 101 files on a login, 84 priced, no finding unchecked. The estimate had called that one "likely all" too: it knows no model that uses that much.

The estimate's own figure for the checks (`CHECK_INPUT_TOKENS`) is unchanged and is too low for a change of new files.

Backlog B-06. Decisions 0029 (follow-ups), 0030 (the month's budget, which is another limit: it pauses automatic reviews), 0032 (a model per job), 0034 (a repository's rules), 0037 (the merge check), 0038 (the summary). Revisit the defaults, the points and the 4 findings a request after some weeks of use.
