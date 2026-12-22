# match_learnings: compare findings with what the team dismissed

**Its one job:** Say which findings of a review are the same kind as one a person turned down in this repository ("Don't flag this here"), so that they can be held back (by `post_review::hold_back`, with what the review rules hold back).

| | |
|---|---|
| Category | code |
| In | The review's findings, the repository's learnings that are switched on (`shared::learnings::Learning`, both already redacted by the pipeline), a decision model or none. |
| Out | `LearningsApplied`: which finding matched which learning, the chance; how many could not be compared and why. |
| Model | The decision model, one yes/no question per finding and candidate. No learnings or no candidates: no call and no cost. |
| Used by | `src/pipeline.rs`, the `learnings` stage (decision 0035) |

## The rule (the implementer's, decision 0035, not yet reviewed by the owner)

1. **Which findings.** Never a secret or a known vulnerability (`Finding::always_posted`), and one the second look rejected is not either (it is not posted anyway).
2. **Candidates, with no model.** A learning whose scope holds the finding's path and that shares a word in the title, two words in title and comment, or the CWE or OWASP tag. The closest first, at most `MAX_COMPARED` (5).
3. **The question** (`prompts/question.md`): is it the same kind of issue as the one the team turned down? One question per candidate; the match names the learning with the highest chance (`compared` says how many the model answered about: after a question with no answer the rest is not asked). The same kind only at or above `Same kind at` (85%, `prompts/settings.md`); unsure is not a match. Measured on labelled pairs: [devtools/eval/learnings](../../../devtools/eval/learnings/README.md).
4. **Without a decision model**, only a finding with the same title (case and punctuation aside) and the same tags as a learning matches, and the review says so.
5. **Critical is never held back.** It is asked about, so that its comment can say so, and posted.
6. **A question that fails** (two attempts) is no match, unless another learning matched the finding already, and the finding's remaining learnings are not asked about; the review says how many and why, and does not fail.

A learning's text comes from a model's finding and a person's reason, a finding's from a model that read the change: each goes in a marked block (`<dismissed>`, `<finding>`) that its text cannot close, is said to be data, and is cut to a length. What remains: a change can still influence the words of its own findings, and so make one look like something dismissed. It can never touch a critical finding, a secret or a known vulnerability, and what is held back stays visible in the review.

| File | What |
|---|---|
| `compare.rs` | `compare_all`, `candidates`, `request`, the constants, and the tests with a fake decision model. |
| `measure.rs` | Tests only: the labelled pairs, and the paid run of them through the real decision model (ignored). |
| `instructions.rs` | The instruction files and the line (`same_at`). |
| `prompts/` | The question, what is shown and the setting ([prompts/README.md](prompts/README.md)). |
