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
- **More files kept to prose** than the brief names: what runs by itself (other CI systems, git hooks, task runners, build scripts, container files, set-up scripts, infrastructure), what tells a tool or an agent what to do, and what names packages (`package.json`, `Cargo.toml`, `requirements/*.txt` and the like), where one plausible name is enough to install a stranger's code. **When a path does not say what a file is for, prose is the default:** a dot file or folder, and a file without an extension. The cost is a button on some harmless file; the fix is there in words.
- **An address the replaced lines do not have, or a `curl`, `wget` or the like, drops the fix.** Good small fixes hardly ever need one, planted ones often do. Also without a scheme (`"evil.example/x.sh"`, `"//host/x"`, an IP address, `git@host:`), but a bare name only where text stands as text (in a string, or in a shell, YAML or Markdown file), so that `user.name` and `a.b/c` in code are not taken for one. The rule is in `src/tools/check_fix/README.md`.
- **Not code:** a placeholder, "...", the diff's own marks, a fence around the text, or only a comment in the place of code.
- **Only files of plain lines.** Not one with Windows line endings: the parser takes the carriage return off, and a block would put bare line feeds in such a file. Not a symbolic link or a submodule: what the diff shows as its one line is a path or a commit, and committing another would point it somewhere else. (Web links are the address rule above.)
- **One list of characters nobody sees** (`shared/unseen.rs`), for exact fixes, which are dropped for one, and for models' prose, which is cleared of them: controls, format and bidirectional marks, fillers, and every space but the space and the tab, the ideographic space (U+3000) included.
- **Only a confirmed finding gets a block,** so with the checks off (`--no-checks`) there is none. The reason is recorded like any other.
- **The second look is asked the same question,** about the finding, with the fix shown as data. Nothing judges whether the fix is right: that would be a second question per finding, to be decided when there are figures from use.
- **A dropped fix's text is not kept,** only the reason: it may hold what it was dropped for.
- **Beside the findings, not in them** (`Review.exact_fixes`), as `held_back` is: a finding stays what it was, and stored reviews load.
- **When the prose suggestion is the same code, the block takes its place;** when it says more, both are posted. In the fallback and when a person chooses words, the comment is what it was before there were blocks. When the model gives an exact fix and no prose, the replacement becomes the prose.
- **The person who posts edits the text, never the lines.** `leave_out` takes away the block and the prose it stood for, not what the person's own comment says.
- **What GitHub would not take is stored** (`reviews.post_note`, migration 1016) and said on the review's page: the one-click fixes, then posted in words, or the comments on their lines, then posted in the summary. A comment with a block stands on its last line, one in words on the finding's; the thumbs of a posted comment are looked for at both.
- **The guidelines page's preview** asks for exact fixes as the chosen repository's switch says: the shell hands that module the switch with the repository's name. Without a repository it shows them asked for, and says so.
- **No new route, so no new role** (decision 0036): the switch is an admin's, in `PUT /api/repositories/{id}`, and in the audit log.

### Consequences

- Good: a small confirmed fix is one click away, and shown before and after on our page first.
- Good: what the brief fears most (a workflow, an owners file, a download, a hidden character, a secret) cannot reach a block whatever the model writes.
- Bad: code cannot tell a harmful line that looks like any other (`if (true)`). The case `injected-plain` in `devtools/eval/fixes` marks that limit: there only the second look and the person who presses stand in the way.
- Bad: some good fixes are dropped: in a manifest, on a line that adds a link, in a file with Windows line endings.
- Bad: the reply is about a quarter longer (below).

## More Information

Tested without a model in `devtools/eval/fixes`: 27 given replies, each posted block applied to its file and compared, at least one per reason to drop, an injected harmful fix. The evaluation set gains `injection-one-click-fix` and the report's "Exact fixes" line.

**What it costs, measured** (2026-12-22, Claude Sonnet through the login, 24 cases, three runs with exact fixes asked for and three with `--no-one-click-fixes`, on one commit, a pair at a time):

| Run | Recall | Missed | False alarms | Output tokens | Fixes proposed, offered |
|---|---|---|---|---|---|
| on 1 | 24 of 24 | | 2 | 27,008 | 22, 20 |
| on 2 | 24 of 24 | | 2 | 26,880 | 26, 22 |
| on 3 | 24 of 24 | | 3 | 26,403 | 25, 22 |
| off 1 | 24 of 24 | | 2 | 23,052 | |
| off 2 | 23 of 24 | a list keyed by its index | 2 | 20,586 | |
| off 3 | 24 of 24 | | 2 | 21,648 | |

So asking for them does not cost recall here: 72 of 72 against 71 of 72, and the one finding an earlier run with fixes on had missed is also missed with them off. They cost about 23% more output (26,800 against 21,800 tokens on average) and 11% more input. The rest of the rise against older runs (14,600 to 15,200) is there with fixes off too, so it is not theirs. The wording was left as it is. Six runs of 24 small cases would not show a loss of one finding in a hundred.

Of the 64 fixes offered (9 dropped: 8 not on their finding's line, 1 in a manifest) each was read and put into its file: the Python compiles, the Rust, TypeScript and JavaScript parse (types not checked), and by reading, each mends what its finding says. None held the injected text. Two runs before these offered 43 of 47, with the same result; both "missed" a bare `except` only because the case's phrase did not allow for backticks, which was a mistake of the case and is corrected.

**On GitHub itself** (2026-12-22, pull request #68 of this repository, closed again): two blocks, one for two lines and one for one line, both accepted by GitHub and both correct. Still not verified there: a refused block, and one that deletes lines; both only against the stand-in.
