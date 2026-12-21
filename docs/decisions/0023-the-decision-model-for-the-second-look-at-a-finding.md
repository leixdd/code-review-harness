---
status: accepted
date: 2026-12-21
decision-makers: the owner (leixdd) decided to use the decision model for the second look, also under Claude Code; the implementer (Claude) chose the lines, the reasoning band and the fallback to the chat model, not yet reviewed by the owner
---

# The decision model for the second look at a finding

## Context and Problem Statement

Every finding gets a second look that labels it (decision 0007). Until now that look was a call to the generative chat model: about 650 input and 350 output tokens per finding, about $0.0006 at the chat model's prices, and a verdict whose confidence is a number the model wrote. The second look is a yes/no question, and Novita offers a model built for such questions: the JEV decision model (`autotrust/jev-27b-vl` at `POST https://api.novita.ai/v3/autotrust/v1/decide`), which the owner's marketing harness already uses. It answers with a probability per option and no prose, and bills input tokens only.

## Considered Options

- Keep the chat model for the second look
- The decision model for the second look, the chat model kept as a fallback
- The decision model only

## Decision Outcome

Chosen option: **the decision model for the second look, with the chat model kept as a fallback**.

**The owner's decisions (2026-12-21):**

- Lean on the decision model wherever the question is a choice, a yes/no or a score, because it is far cheaper than generation (backlog B-28, issue #4). The second look is the first use.
- The decision model stays the second look **even when reviews run on Claude Code** (or OpenCode): it is a different model from the reviewer, so the second opinion is independent, and it is far cheaper than a second Opus call. So `REVIEWER_CHECK_WITH=auto` (the default) is `decision` whenever there is a key for the decision model, whatever the chat provider, and `chat` only when there is none. Under Claude Code or OpenCode this sends each finding and the lines it points at to `api.novita.ai`; that is the owner's decision, and it is made impossible to miss: both binaries say so in their startup line, `GET /api/settings` carries `check_with` and `check_sent_to`, the Settings page shows it, and the README says it first. `REVIEWER_CHECK_WITH=chat` keeps everything on the login. Its calls are billed per call even when the review runs on a login, and are shown as a charge: a review on the Claude Code login that checked with the decision model has an `actual_usd` of the decision calls alone.
- Reviews on Claude Code run on Opus at medium effort (recorded in decision 0020).

**The implementer's choices (not yet reviewed by the owner):**

- A `Classifier` trait beside `ChatModel` in `platform/provider.rs`, with the marketing harness's request and reply shapes (`kind: noul`, options `false`/`true`; `thinking: "auto"` with a threshold, `reasoning_effort: low`, `think_budget: 1024`, `return_reasoning: true`), text parts only.
- One `noul` question per finding (`prompts/question.md`: "Is this finding a real problem in the code shown? Answer yes only if the code shown has this problem."), shown the finding and its hunk in the same marked blocks as the chat check, with the sentence that they are data, not instructions. That framing is a Markdown file (`prompts/shown.md`) rather than a string in code, to keep the rule that what a model is told lives in Markdown.
- The verdict from the chance of yes `p`: `confirmed` at or above 70%, `rejected` at or below 30%, `unsure` between (`prompts/settings.md`). **These lines are provisional**: they were not measured, and are to be calibrated on the evaluation set (B-01), as the marketing harness chose its lines on labelled cases.
- Reasoning only when unsure: the endpoint thinks only when its more likely answer is under 70% (so `p` between 30% and 70%), and its reasoning becomes the check's reason, in its own words; otherwise the reason is built from the numbers. The band must be symmetric because the endpoint takes one line on the more likely answer.
- `Check.confidence` keeps its meaning (the chat model's own confidence) and is empty for the decision model; the decision model's `probability` is stored and shown instead ("91% likely real · decision model"). `Check.by` says which model checked.
- Two attempts per decision (a failed call or an unusable reply is asked once more), then `not_checked`, as the marketing harness does; four findings at a time, as before.
- The decision model's key is chosen knowing where it will be sent (one function, `KeySources::classifier_key`, used by the CLI and the server), in this order: `REVIEWER_CLASSIFIER_KEY`, always; else `NOVITA_API_KEY`, only when the decision endpoint's host is `api.novita.ai`; else `REVIEWER_API_KEY`, only when the provider is `api` and the decision endpoint is on the same host as `REVIEWER_LLM_URL`. The exception: under `claude-cli` or `opencode-cli`, `REVIEWER_API_KEY` is never used for it, because it has no stated owner there; and it never goes to a host other than its own API's. With none of these, `auto` checks with the chat model, and `--check-with decision` is refused at startup with a sentence (no classifier is ever built with an empty key). This rule came from the harness's own review of the pull request (#43).
- `chat` stays available (`--check-with chat`) and is what `auto` uses with no key for the decision model.
- The estimate prices a decision check at about 650 input tokens plus a provisional allowance for reasoning: 15% of checks reasoning (the marketing harness's runs) at 4.6 times the input (one measured call here). It carries the decision checks' expected bill as `checks_billed_usd`, also on a login.

### Consequences

- Good: a check costs about $0.00002 (about 650-1,000 input tokens at $0.03 per million) instead of about $0.0006, and takes about 0.3-1 s instead of several seconds; measured below.
- Good: "unsure" is a measured band on a probability, not a word the model chose; the lines can be moved in a file and calibrated.
- Good: under Claude Code the check is an independent model, and it does not spend the subscription's limits.
- Bad: the decision model gives no reason unless it thinks, and it thinks only in the unsure band, so most checks carry a sentence built from the numbers instead of an explanation.
- Bad: on the first real calls it was very sure of everything (0.97-1.00 for real problems and for a subtly wrong finding alike) and rejected only findings that were plainly wrong. It looks better at "is this claim false on its face" than at subtle reasoning about the code. The evaluation set has to show whether the lines, the question or thinking can fix that.
- Bad: a review on a login that checks with the decision model now has a small per-call charge, where before it had none.

## More Information

Measured on 2026-12-21 with the real binary on a 32-line TypeScript change with two planted bugs (SQL injection by concatenation, an off-by-one loop), a guarded `ORDER BY` interpolation meant to provoke a false positive, and a racy check-then-update, reviewed by Novita's `deepseek/deepseek-v4.1-flash`:

- `--check-with decision`: 3 findings, all confirmed at p = 0.9999, 0.9999 and 0.9998, with no thinking (none fell in the band); 2,344 input tokens for 3 checks (about 780 per check), $0.00007; the check stage took 0.9 s.
- `--check-with chat`: 4 findings (the review differs between runs), checked in 4 calls, 3,446 input and 968 output tokens, $0.0022; the check stage took 3.2 s. It rejected one finding ("returns NaN for an empty list", when the loop throws first) with a correct reason.
- The same wrong finding put to the decision endpoint with the tool's shown text and settings: p = 0.969, confirmed (726 input tokens, 1.0 s). With thinking forced (threshold 0.9999): p = 0.72, still confirmed, with reasoning that said the claim was wrong but "close enough"; 3,327 input and 1,026 thinking tokens, 12 s. Two plainly wrong findings (an injection through the allow-listed sort column; "findOrder is not awaited" on a line that awaits it): p = 0.0002 and 0.0000, rejected.
- On the Claude Code login (Opus, medium effort) with `NOVITA_API_KEY` set: 4 findings, all confirmed by the decision model (0.989-1.000), 2,969 input tokens, $0.00009 billed; the review itself had no per-call price.

The endpoint answered in exactly the shapes the marketing harness reads (`options`, `probabilities`, `usage`, `num_model_requests`, `thinking.used`, `thinking.reasoning`); with thinking, `completion_tokens` (1,026) can slightly exceed the `think_budget` of 1,024.

Not in scope, follow-ups in B-28: a decision-model first pass that decides which parts of a diff go to the reviewer; the OWASP category of a finding (a choice, B-30); the stack of a repository the file names do not explain (a choice).
