---
status: accepted
date: 2026-12-21
decision-makers: the owner (leixdd) decided on 2026-12-21 that posting is a per-repository toggle, on by default, with a Post button and a preview-and-edit step when it is off; the implementer (Claude) chose the form of the posted review, not yet reviewed by the owner
---

# Post one GitHub review that only comments, with inline comments on findings and mentions neutralised

## Context and Problem Statement

A review of a pull request should reach the people working on it, on GitHub, next to the lines it is about. What is posted is written by a model from untrusted repository text, so it must not be able to notify people, inject markup, or block or approve a merge. The owner also wanted control over when a review is posted, and a chance to read and change the AI's text before it is.

## Considered Options

- How it is posted: one issue comment with the whole report; one pull request review with a summary and a comment on each finding's line; a review that approves or requests changes by severity
- When it is posted: always, as soon as it finishes; never by itself (a button only); a per-repository setting
- Before a manual post: post the AI's text as written; preview and edit it; an AI "rewrite" button

## Decision Outcome

Chosen option: one pull request review, event `COMMENT` only, never `APPROVE` or `REQUEST_CHANGES`.

- **The summary:** the review's headline (the same sentence as the report and the page, so an `incomplete` or `nothing_to_review` review says it is not a clean result), what was compared, the guidelines used and the notice when they were the defaults, counts by severity, the likely false positives (findings the check rejected) one line each, what was not reviewed and why, and a footer saying the in-house reviewer posted it.
- **Line comments:** one per finding the check did not reject (secrets findings too; their text never holds the secret), at most 30, the rest in the summary. Each on the reviewed commit, new side.
- **Neutralised:** in everything the model or the repository wrote, `@name` and `#12` are broken with a zero-width space, `&` and `<` are escaped, paths go in code spans, and a suggestion's fence is longer than any backticks in it.
- **A line GitHub refuses** (422): posted once more with every comment in the summary under its `path:line`.
- **When (the owner, 2026-12-21):** a per-repository switch, "Post reviews to the pull request automatically", on by default. It applies to every review of that repository's pull requests, asked for or automatic, and is read when the review is queued. When it is off, a finished review waits, and a **Post to pull request** button posts it. A review is posted at most once. The CLI posts only with `--post`.
- **Before posting by hand (the owner, 2026-12-21):** preview and edit, over posting the AI's text as written and over an AI rewrite button. The Post button opens the summary and each line comment as text fields; a comment can be left out. What the person writes is posted as written (it is their own words; the draft they started from was already neutralised). The file and line of each comment always come from the stored review, never from the request.

### Consequences

- Good: Findings appear where developers look, on the lines, and the summary carries what does not fit on a line.
- Good: A model cannot ping people, cross-reference other issues, inject HTML, or block or approve a merge.
- Good: A team that wants a human in the loop turns automatic posting off and reviews the words first.
- Bad: Posted as whoever's token the server uses (ADR 0014), not a bot.
- Bad: Breaking `@` and `#` also changes harmless text such as an email address; the zero-width space can surprise someone copying the text.
- Bad: A merge cannot be blocked on a critical finding (backlog B-17 would add a status check, off by default).

## More Information

`src/tools/post_review/` (draft and send), `pipeline::draft` and `pipeline::post`, `POST /api/reviews/{id}/post` and `GET /api/reviews/{id}/post-preview` (docs/api.md).
