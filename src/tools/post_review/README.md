# post_review: post a review to its pull request as comments

**Its one job:** Turn a finished review into one pull request review that only comments, and send it.

| | |
|---|---|
| Category | code |
| In | `draft`: a `Review`. `send`: a `GitHost`, `owner/name`, the number, the reviewed commit, and a `Draft` (as drafted or as a person edited it). |
| Out | `Draft { body, comments, listed_in_body, held_back, change_summary }`; `Posted { html_url, inline, one_click, one_click_refused }`, whose `note` says in a sentence what the host would not take. `hold_back`: the findings a repository's rules and learnings keep out, with why. |
| Model | None. One request to the git host (and a look for the review when its answer was lost); one more when it refuses the one-click blocks, and one more when it refuses the line comments. |
| Used by | `src/pipeline.rs` (`draft`, `post`), and through it the CLI (`--post`) and the code reviewer module |

## How it works

- **The summary** (`body`): the review's headline (`Review::headline`, the same sentence the report and the page use, so an incomplete review never reads as clean), what was compared, the guidelines used and the notice when they were the defaults, the counts by severity, the findings over the limit, the likely false positives (findings the check rejected, one line each, not on lines), what was not reviewed and why, and a footer saying the in-house reviewer posted it.
- **The summary of the change** (`section.rs`, decision 0038), when the review has one: `Draft.change_summary { title, text }`, made inert like the rest, at most 4,000 characters, whole lines cut at the end. `send` puts it into the body as one `<details>` section right after the headline, also when the line comments are refused, and never cut open. One that failed is a line in the body saying so.
- **The line comments:** one per finding the check did not reject, most serious first, at most 30 (`MAX_INLINE`): `**SEVERITY**: title`, the comment, `Suggested fix:` with the suggestion in a fenced block, and the check's verdict, confidence and reason. Secrets findings are posted too; their text never holds the secret.
- **One-click fixes** (decision 0042): a confirmed finding's exact fix is kept apart in the draft (`DraftComment.fix`) and put after the comment as it is sent, as a `suggestion` block on exactly the lines it replaces (`start_line` only for more than one). The fence is longer than any run of backticks in the text, and a fence left open in the words is closed first, so nothing in either can leave its place. When the finding's own words are the same code, they give way to the block (`prose` keeps them); words that say more stay. Refused by the host, the review is sent once more with every fix in words, on the finding's line.
- **Neutralised:** in everything the model or the repository wrote, `&` and `<` are escaped (no HTML), `@name` and `#12` get a zero-width space after the `@` or `#` (nobody is notified, no other issue is cross-referenced), links are made inert (a zero-width space after a scheme's `:` and after a bare `www`; outside code, every `[` written `\[` and a `](` written `]\(`, so no inline, reference, shortcut or image link and no link definition can resolve, while `arr[0]` still reads as arr[0]; code spans and fenced blocks are left as written, but only those Markdown is sure to read as code wherever the text is put: a fence opening at the start of a line with no indent and closed within the text, a code span closed on its own line with no `|` in it; any other fence line or backtick run is escaped so it opens nothing), a line that would be a heading gets a `\` before its `#`, paths go in code spans, and a suggestion's fence is longer than any run of backticks inside it (the suggestion itself is posted as written). A title is one line with its backticks made `'`; a comment or check reason that opens a code fence and never closes it gets the closing fence, so nothing after it is shown as code (a fence line has at most three spaces before it: four or more make an indented code line).
- **Sending:** one review with event `COMMENT` (never `APPROVE` or `REQUEST_CHANGES`), each comment on the new side (`RIGHT`) against the reviewed commit. When GitHub answers 422 for the line comments (a line it does not show), it is sent once more with no line comments and each comment's text in the summary under its `path:line`; `Posted.inline` is then false.
- **An answer that says nothing sure** (a 5xx, a timeout, a connection lost after the request was sent): GitHub can have stored the review all the same (it did once, with 29 comments, behind a 502). `send` then looks for it, read only, after 2 and again after 6 seconds: a review by the login we post as (`GitHost::login`), on that commit, with that body (line ends and the space around it aside), submitted since. Found, it is posted, with its address; not found, it failed as before and the error says it was looked for; when looking fails too, the error says to look at the pull request first. It is never posted a second time from here. A refusal (4xx) and a connection that was never made are sure, and nothing is looked for.
- **A follow-up** (`Review.follow_up`, decision 0029): findings an earlier review already reported are left out of the line comments, the counts and the likely false positives; the summary adds the follow-up's line ("Follow-up of the commits since c1aaaaa (now c2bbbbb): 1 new finding, 2 already reported (not repeated), 1 earlier finding whose lines were changed.", or "reviewed whole: <why>" after a rewritten history) and lists "Earlier findings whose lines were changed" (whether the problem is gone was not checked). With nothing new it is the short summary alone: the headline, what was compared, that line, what could not be reviewed (so an incomplete review never reads as clean) and the footer, with no line comments.
- **Held back** (`hold_back`): findings the same kind as one the repository's team dismissed (`review.learnings`, decision 0035; never a critical one, which is posted with a label) and those below the minimum severity in its rules (decision 0034), each once, the dismissal first, are left out of the line comments and the counts per severity; the summary says how many and why (`held_back_line`, never "Findings: none" in their place), and its counts per OWASP category include them and say so (`owasp_counts`, as the report), and `Draft.held_back` has each comment as it would be posted, for a person to add. Never held back: a secret or a known vulnerability (`Finding::always_posted`). The reason is a value per finding (`HeldBack`), so another reason is another variant.
- **The merge check** (decision 0037): with it on in the rules, one paragraph of the summary, also of a follow-up's short one, says whether it passes and why, that findings held back for their severity count too, how many dismissed ones do not, and which earlier ones no longer do (`shared::merge_check::summary`).
- `draft` is pure, so a person can preview and edit it before `send` (the code reviewer's preview step).

## Files

| File | What |
|---|---|
| `mod.rs` | The tool's job, its `CATEGORY` and `NAME`, and what it exports. |
| `draft.rs` | `draft`, `hold_back`, `held_back_line`, `with_held_back` (an edited summary's count made true), `neutralise`, `Draft`, `DraftComment`, `DraftFix`, `HeldComment`, `MAX_INLINE`, and the tests (wording, the limit, neutralising). |
| `send.rs` | `send`, `Posted`, and the tests (a fake host that records what was posted and can refuse the lines). |

## Limits

- The summary is cut at 60,000 characters in the draft and 65,000 when sent (GitHub takes 65,536).
- Text a person wrote in the preview is sent as written: it is their own words.

Like every tool, it uses only the platform (`src/platform/`) and the shared pieces (`src/shared/`), and imports no other tool. See [the tool map](../../../docs/tools.md).
