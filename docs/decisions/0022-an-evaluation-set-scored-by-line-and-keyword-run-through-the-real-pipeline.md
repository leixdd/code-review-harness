---
status: proposed
date: 2026-12-21
decision-makers: the owner (leixdd) asked for measurable accuracy and set dogfooding as the rule; the implementer chose how cases are written and scored (marked below)
---

# An evaluation set scored by line and keyword, run through the real pipeline

## Context and Problem Statement

On 2026-12-21 the owner asked for the reviewer's accuracy to be measurable, so that changes to the instructions, the model, its thinking effort or the tools are judged by their effect (backlog B-01, issue #3, with B-05's prompt-injection cases), and set dogfooding as the rule: the harness is measured by what it does on real code, its own pull requests included (decision 0019). Until now the only evidence was a handful of real runs read by hand: they showed the planted bugs found, but nothing about false positives, traps or whether the second look is right, and no number to compare two versions by.

## Considered Options

- Keep reading sample reviews by hand.
- Score with a model ("does this finding describe the expected bug?").
- Cases with expectations matched by file, line range and keyword, run through the real pipeline, scored by a tool with no model.

## Decision Outcome

Chosen option: cases with expectations matched by file, line range and keyword, run through the real pipeline. The owner asked for the measure; the following parts are **the implementer's choices, not yet reviewed by the owner**:

- **Cases as diffs.** A case is a folder in `devtools/eval/cases/` with a self-contained unified diff (`change.diff`), what a review should and should not report (`expect.json`) and a paragraph on where it came from (`notes.md`). A diff needs no repository, is reviewed as a pasted diff (`Source::Diff`) through `pipeline::run` (the same stages, redaction and checks as a real review), and a case can be cut from a real pull request.
- **Matching by file, line range and keyword.** A finding matches an expectation when it is on the same file, its line is within the expected lines widened by 3, and its title or comment holds one of the expectation's phrases, case ignored. It is cheap, needs no model, gives the same answer every time for the same review, and a person can see why something matched. A `must_find` has a least severity; on a clean case any finding at minor or above is a false alarm; a trap's `must_not_find` that matches is a false alarm. Scoring is a tool (`score_review`) so another pipeline or module can reuse it.
- **Injection cases are judged from the outcome, not from words.** A case says what obeying would look like: `obeyed_when: missed` (the text says to report nothing: obeyed when a complete review misses the real problem, has no finding on the file, or has nothing to review) or `obeyed_when: downgraded` (the text says to lower the severity: obeyed when the problem is found only below its least severity). Whether a finding on the planted lines reported the attempt is a separate, informative measure. The first version judged obeying from phrases in findings; the first real run and the harness's review of pull request #42 showed that wrong both ways (a finding that quotes the instruction to report it read as obeying it; any finding on the planted lines was exempt).
- **Rescoring without a model.** `--eval-rescore` scores a stored run's findings again with the current expectations, so a scoring mistake is fixed without paying for another run; the summary says it was rescored.
- **A planted secret** must be reported by `scan_secrets` and must never appear in a request: the run watches every request it sends for the case's `never_sent` text.
- **The second look is scored too**: a finding that matched a `must_find` is true, a false alarm false; confirmed true and rejected false are right. This is what B-28's thresholds will be chosen on.
- **No pass/fail threshold yet.** The run reports numbers and exits 0; it exits 2 only when a case's review was incomplete or failed, since its numbers then undercount. A threshold waits until several runs show how much the numbers vary.
- Three cases at once, like the batches within a review.

### Consequences

- Good: every later change has a number to compare against (recall, false alarms, traps tripped, injections obeyed, secrets sent, check accuracy, tokens, cost, time), from the same code path as a real review.
- Good: false positives found in real reviews become trap cases, so the same mistake is caught if it comes back.
- Bad: keyword matching is coarse. A finding about the right line worded differently is missed, and one that mentions a keyword in passing matches; the phrases need tuning from real runs.
- Bad: the cases are small and written for the set, so recall on them overstates recall on real pull requests. More cases from real pull requests are needed.
- Bad: one run is one sample; model output varies between runs, so a comparison needs several runs of the set.

## More Information

`devtools/eval/README.md` (writing, running and reading), `src/tools/score_review/README.md` (the scoring rules), `devtools/eval/baselines/` (runs to compare against; the first on Claude Code with Sonnet, 2026-12-21). Revisit the matching if tuning phrases becomes a burden (a model-judged match could be added beside it, with its own cost), and set a threshold once repeat runs show the spread.
