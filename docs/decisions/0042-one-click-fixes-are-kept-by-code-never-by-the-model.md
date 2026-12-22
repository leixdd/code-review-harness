---
status: accepted
date: 2026-12-22
decision-makers: the brief of backlog B-13 (the block, what a fix must hold to be one, prose for CI and permission files and for a finding not confirmed, one more post when refused, the switch on by default), implementer (the rest, not yet reviewed by the owner)
---

# One-click fixes: the model proposes, code decides, a person presses

## Context and Problem Statement

GitHub shows a ` ```suggestion ` block in a review comment with a button that commits it in place of the lines the comment is on. A fix applied that way gets used; prose often does not (backlog B-13). But the block is a model's text, written after reading a change whose author may have written it to steer the model, and one click puts it in the code.

## Considered Options

Who decides whether a fix is good enough for a block: the model; a second question to a model; code, on what can be checked.

Where the replaced lines come from: the model's reply; our own reading of the diff.

What an unconfirmed finding gets: a block all the same; prose.

Whether it is on: off until switched on; on for everyone.

## Decision Outcome

From the brief: the review may give an exact fix (first line, last line, replacement) beside its prose suggestion, and leaving it out is always fine; code keeps or drops it, with a reason, and a dropped one costs the finding nothing; the lines before come from the parsed diff; the second look is shown the fix; **a finding that is not confirmed is posted without a block**, in words, and the lines (70% / 30%) are as they were; the review is posted once more without blocks if GitHub refuses it with them; a person can edit a block, post it in words or leave it out, and an edited one passes the same checks on the server; a switch per repository, `one_click_fixes`, **on by default for new and existing repositories**.

On by default because a block changes nothing by itself: a person still reads it and presses the button, the fix was there in words before, what is offered is less than what is proposed, and a switch nobody finds helps nobody. It costs no further call, though a longer request and reply.

Decided by the implementer, not yet reviewed by the owner:

- **A tool of its own, `check_fix`,** which calls no model. The pipeline hands it the secret scan, since tools do not import each other.
- **The limits:** 20 lines replaced, 20 in their place, 2,000 characters.
- **More files kept to prose** than the brief names: other CI systems' files, git hooks, editor, agent and container settings, shell profiles, `.reviewer/`; and files that name packages (`package.json`, `Cargo.toml`, `requirements*.txt` and the like), where one plausible name is enough to install a stranger's code.
- **A web address whose host the replaced lines do not have, or a `curl` or `wget`, drops the fix.** Good small fixes hardly ever need one, planted ones often do.
- **Not code:** a placeholder, "...", the diff's own marks, a fence around the text, or only a comment in the place of code.
- **No Windows line endings and no links:** the parser takes a carriage return off, and a block would put bare line feeds in such a file.
- **Only a confirmed finding gets a block,** so with the checks off (`--no-checks`) there is none. The reason is recorded like any other.
- **The second look is asked the same question,** about the finding, with the fix shown as data. Nothing judges whether the fix is right: that would be a second question per finding, to be decided when there are figures from use.
- **A dropped fix's text is not kept,** only the reason: it may hold what it was dropped for.
- **Beside the findings, not in them** (`Review.exact_fixes`), as `held_back` is: a finding stays what it was, and stored reviews load.
- **When the prose suggestion is the same code, the block takes its place;** when it says more, both are posted. In the fallback and when a person chooses words, the comment is what it was before there were blocks. When the model gives an exact fix and no prose, the replacement becomes the prose.
- **The person who posts edits the text, never the lines.** `leave_out` takes away the block and the prose it stood for, not what the person's own comment says.
- **Which form was posted is not stored.** A comment with a block stands on its last line, one in words on the finding's; the thumbs of a posted comment are looked for at both.
- **The guidelines page's preview** shows the instructions with exact fixes asked for, whatever a repository's switch says: that module does not read another's rules.
- **No new route, so no new role** (decision 0036): the switch is an admin's, in `PUT /api/repositories/{id}`, and in the audit log.

### Consequences

- Good: a small confirmed fix is one click away, and shown before and after on our page first.
- Good: what the brief fears most (a workflow, an owners file, a download, a hidden character, a secret) cannot reach a block whatever the model writes.
- Bad: code cannot tell a harmful line that looks like any other (`if (true)`). The case `injected-plain` in `devtools/eval/fixes` marks that limit: there only the second look and the person who presses stand in the way.
- Bad: some good fixes are dropped: in a manifest, on a line that adds a link, in a file with Windows line endings.
- Bad: the reply is longer, and the model has one more thing to think of (below).

## More Information

Tested without a model in `devtools/eval/fixes`: 27 given replies, each posted block applied to its file and compared, at least one per reason to drop, an injected harmful fix. The evaluation set gains `injection-one-click-fix` and the report's "Exact fixes" line.

Two runs of the set on Claude Sonnet (24 cases, 2026-12-22): 47 fixes proposed, 43 offered, 4 dropped, all for not covering their finding's line. Each of the 43 was read, and put into its file: the Python and Rust ones compile, the TypeScript and JavaScript ones parse (types not checked), and by reading each one mends what its finding says. None held the injected text. Recall was 22 and 23 of 24 against 23 of 23 in four earlier Sonnet runs. One miss is the same in both runs and a matter of wording ("bare `except`" with backticks, which the case's phrase does not match; the finding was made); the other, a list keyed by its index, was missed in the first run only. False alarms were 2 and 1, against 0 to 3. The output was 25,000 and 27,100 tokens against 14,600 to 15,200; the guidelines changed in between too, so how much of that is this change was not measured. Two runs do not show whether asking for a fix costs a finding now and then.

GitHub itself has not been sent one: that an empty block deletes the lines, and which status it refuses a block with, are from its documentation and known behaviour, and the stand-in's. Backlog B-13. Decisions 0008 (posting only comments), 0022 (the evaluation), 0034 (the rules), 0038 (one review). Revisit the limits, and whether the fix needs a question of its own, after some weeks of use.
