---
status: proposed
date: 2026-12-22
decision-makers: the owner (B-15: a dismissal is a person's explicit act; a module `learnings` and a tool `match_learnings` asking the decision model one yes/no question per finding; a match holds back and never deletes; a secret, a known vulnerability and a critical finding are never held back); the parts marked below decided by the implementer, not yet reviewed by the owner
---

# A kind of finding the team dismissed is held back in that repository, never deleted

## Context and Problem Statement

False alarms are the reviewer's main weakness: on the evaluation set some get as high a chance from the decision model as real findings do, so a better threshold does not remove them. The missing signal is a person's judgement: "we do not flag this here". How does the reviewer keep it, tell the same kind of finding again, and avoid hiding a real problem?

## Considered Options

- Write the dismissal into the repository's guidelines, so the reviewer does not propose it.
- Compare words only (`match_findings`' similarity) and hold back what is alike.
- Ask the decision model, per finding, whether it is the same kind as something dismissed.
- Drop what matches, or keep it in the review and not post it.

## Decision Outcome

Chosen option: ask the decision model after the checks, and keep what matches in the review with a label. Text in the guidelines would leave no trace of what was suppressed, and words alone take "password in the log" for "a log line left in".

- **Only an explicit act makes a learning** (owner): "Don't flag this here" on a finding, or one added by hand, through the API. A "Wrong" mark or a GitHub thumbs-down does not. Offering "Wrong" marks as suggestions is not built.
- **A stage of its own, `learnings`** (implementer), after checking, shown only when a question is asked. It runs only for reviews of pull requests: nothing else has a repository's name to look up. An evaluation run is given no store at all.
- **What is compared** (implementer): the reviewer's own findings (`review-changes`), except those the check rejected and, in a follow-up, those an earlier review reported (neither is posted anyway). Findings of `scan_secrets` and `scan_dependencies` are never compared (owner), and dismissing one is refused, so nobody believes it worked.
- **The question** (implementer): a free filter picks at most 5 learnings per finding (scope matches the file, a shared tag or enough shared words), and one question shows them all: is this the same kind as one of these? One call per finding, whatever the number of learnings. The same kind at 85% or more; an unsure or unusable answer is not a match. The match names the closest learning by words, and says how many were shown.
- **Which model** (implementer): the check job's decision model. When the checks run on a chat model (no key, or chosen), no model is asked: only a finding with the same title and the same tags matches, and the review says so.
- **Held back, not deleted** (owner). It stays in the review under "Held back", labelled with the chance and a link; it is not posted; the summary counts them. In the preview it is offered unticked. A critical one is compared, labelled and posted.
- **A failure holds back nothing** (owner) and the review says so. It stays `complete` (implementer): everything was reviewed, and what could not be compared is posted.
- **An earlier review's held-back finding does not count as reported** (implementer): it was never posted, so a follow-up compares it again, and with the learning off it is posted as new. One a person ticked by hand is not remembered as posted, so it can come back as new in a later review; the parallel change for review rules (decision 0034) records that and is to cover both.
- **Traceable** (owner): `review.learnings` records each match (finding, learning, chance, how many were shown). How often a learning was applied is read from the stored reviews on demand (implementer), so no counter can disagree with them.
- **Insights** (implementer): a held-back finding counts in `findings` and in the second look's verdicts, but not in marks, reactions or outcomes: nobody saw it on the pull request, and counting it would make the false-alarm share move for a reason that is not the reviewer. It has its own count, `held_back`, with its own marks: `useful` there means a learning hid a real problem.
- **Scope and limits** (implementer): a folder or file prefix or a glob, at most 200 characters; at most 500 learnings per repository.

### Consequences

- Good: a team turns a kind of finding down once.
- Good: one that is stale or too broad is visible: every use is listed, and the marks on held-back findings show what was hidden wrongly.
- Bad: **anyone who can reach the API can silence findings** below critical, for every later review of a repository. There is no sign-in (B-11).
- Bad: one more decision call per finding with a candidate (up to 2 attempts), and the 85% line is a guess: it has not been measured against a real decision model.
- Bad: a pull request's author cannot make a learning, but does influence the words of the findings on their own change (text in the code the model repeats), and so could make one look like something dismissed. The text is marked as data with its closing tags neutralised, and nothing critical, no secret and no CVE can go that way; what is held back is counted in the summary.
- Bad: severity is the model's own: a serious finding it rates `major` can be held back.

## More Information

Backlog B-15. Decisions 0023 (the decision model), 0028 and 0033 (insights), 0029 (follow-ups), 0031 (how a module's data reaches a run). Revisit the threshold once there are marks on held-back findings, and the first consequence with B-11.
