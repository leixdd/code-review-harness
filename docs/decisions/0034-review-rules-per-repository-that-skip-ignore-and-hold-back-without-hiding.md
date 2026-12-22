---
status: accepted
date: 2026-12-22
decision-makers: owner (which rules there are and what they may never hide), implementer (the rest, not yet reviewed by the owner)
---

# Review rules per repository that skip, ignore and hold back without hiding

## Context and Problem Statement

One switch per repository ("review automatically") is too coarse once several are connected: bots' pull requests, work branches, generated folders and small remarks cost money or attention (backlog B-09). Rules leave things out, and this harness never reports more than it did, so whatever a rule leaves out has to be said.

## Considered Options

Where the rules live: a file in the repository; columns on `repositories`; one JSON column.

How patterns match: a glob crate; regular expressions; a small matcher of our own.

A finding below the minimum severity: dropped from the review; kept and marked; kept with a general "held back" reason other rules can use.

What a held-back finding is to the next follow-up: already reported; not reported.

## Decision Outcome

Owner: the four rules (base branches; drafts and bot authors, a bot being GitHub's user type `Bot`; paths to ignore; a minimum severity to post), all optional; the first two only for automatic reviews, a manual one always runs; ignored files listed as skipped by rule, with secrets and vulnerable packages in them still reported; findings below the minimum kept in the review, counted in the posted summary, and postable by hand; secrets and known vulnerabilities always posted; the rules in force recorded in the review.

Decided by the implementer, not yet reviewed by the owner:

- **Columns on `repositories`** (migration 1009), typed and checked by the database. The API's `rules` object takes only the keys given, checks all of them before anything is written, and writes them in one transaction with the other settings given.
- **The defaults are what happened before:** every branch, drafts skipped (they never were reviewed automatically), bots reviewed, no path ignored, everything posted. A test runs a review with no rules and with the default ones and compares the requests to the model, the review, the draft and the report. One thing changed for everyone: the pull requests list now has drafts too, marked, since it has to say why one is skipped. A client of `GET /api/repositories/{id}/pulls` that took every pull request listed to be ready must now look at `draft`.
- **Our own matcher** (`shared/globs.rs`): `*`, `?` and `**` as a whole path part, nothing else (`[` and `{` are themselves, as in `app/[id]/page.tsx`). It walks the name once with the set of places in the pattern it may be at, so its time is name times pattern and no pattern can blow up. A branch pattern is the whole name. A path pattern with no `/` is the file's name in any folder, as `.gitignore` reads it; a leading `/` holds it to the root. At most 100 patterns of 200 characters; what cannot match as meant (`dist/`, `!x`, `a\b`, `src/**.ts`) is refused with a sentence saying what to write.
- **Skipping leaves no mark.** The poller filters what it is about to queue; nothing is stored about a skipped pull request, so a draft that becomes ready, or a rule that is relaxed, is picked up by the next look. The list works out why from the same function, and says it only for a pull request the next look would take but for the rule.
- **Read when the review starts, by the worker**, from the review's repository, and handed to the run as a value (`Config.rules`). If they cannot be read the review fails with a sentence: going on without them could post what a rule holds back. A pasted diff, a checkout and the CLI have none.
- **Paths are ignored where batches are planned** (`split_diff::plan`), after the scans for secrets and dependencies have read the whole diff. Context may still read ignored files.
- **Held back is a reason per finding** (`Review.held_back`: the finding's id and a `HeldBack`, `below_severity` or, from decision 0035, `dismissed`), worked out once at the end of the run by `post_review::hold_back`. The draft, the report, the page and the insights ask only whether and why, so another reason is one more variant. Never held back: a finding the check rejected or an earlier review already reported (neither is posted on lines anyway; the likely false positives stay listed in the summary as before).
- **A held-back finding is not "already reported"** to the author, who was never told. It is left out of what the next follow-up compares against (`model::earlier_findings`), so found again it is new: held back again under the rule, or posted when the minimum was lowered meanwhile. The page therefore labels it "new" each time it is found, and a follow-up does not follow its lines. One a person ticks when posting by hand is marked `posted_by_hand` with the post and counts as reported from then on.
- **Its outcome is `unknown`** in the insights (decision 0033): what became of its lines is no answer to a comment nobody was shown. For a finding found again, the first report's mark decides. It would otherwise count as left as is. In the dashboard they count in `findings` and in the second look's verdicts, not in marks, reactions or outcomes, and have a count of their own, `held_back` (decision 0035); one posted by hand counts like any other.
- **The summary's sentence stays true.** When a person ticks some, or edits the summary, the server makes the sentence "Held back, not posted here: 2 findings …" count what is really held back, also when its number was changed by hand. Without that sentence the summary gives no count; any other text is sent as written. The record keeps the two apart (`held_back`, `posted_by_hand` on a finding).

### Consequences

- Good: a rule can be tried without fear of losing something silently: every ignored file, skipped pull request and held-back finding is named somewhere.
- Bad: relaxing a rule queues at once every open pull request it had held off since automatic review was switched on, and each costs a review. The page says which, before saving, from the list it already has ("up to" when a changed base branch pattern has `*` or `?`, which only the server matches).
- Bad: a review that was posted by itself is posted once, so its held-back findings can no longer be posted from the page.
- Bad: a review queued automatically before a rule changed still runs; only the paths and the minimum severity are read when it starts.
- Bad: a repository cannot carry its own rules in a file, and there are no rules for the whole server.

## More Information

Backlog B-09. Decisions 0029 (follow-ups), 0033 (outcomes). Learning from dismissals (0035) adds its own `HeldBack` reason and uses the same patterns for a learning's paths. Revisit if owners ask for rules in the repository itself, or if held-back findings coming back as "new" on the page confuses people.
