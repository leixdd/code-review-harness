# Learnings

What a repository's team turned down ("we do not flag this here"), so later reviews of that repository hold the same kind back instead of posting it again (decision 0035).

> **A reviewer can silence a kind of finding**: a learning holds it back in every later review of its repository, and a later merge check does not count it (decision 0037). Who added it is kept (`made_by`, null when not recorded) and each change is in the audit log, never its text. A critical finding, a secret and a known vulnerability are never held back. A finding held back stays in the review with its label, and the pull request's summary says how many were. Dismissing a finding is a reviewer's; typing a learning by hand, changing, switching off and removing are an admin's (decision 0036).

- **What you give it:** on a finding of a pull request's review, "Don't flag this here", with a reason (optional, at most 500 characters) and the paths it applies to (optional: a folder, a file or a pattern; empty is the whole repository). Or one typed by hand for a connected repository.
- **What you get:** later reviews of that repository hold back findings of the same kind; the list of learnings with how often each held something back and when last; edit the reason or the paths, switch one off, remove it.

Only this explicit act makes a learning. A "Wrong" mark or a thumbs-down on GitHub does not, and nothing in a pull request can: no code path writes one but these routes. A person still decides about words a model wrote: the finding's title and comment are stored as they were, so read them before dismissing.

## How it reaches a review

The shell puts `store` in the pipeline's `Config` (`shared::learnings::Store`). A review of a pull request reads its repository's learnings that are on, after the checks, and `match_learnings` compares each new finding with them ([the tool](../../tools/match_learnings/README.md)). A pasted diff, a checkout and an evaluation case belong to no repository here and never read them. If they cannot be read, nothing is held back and the review says so.

## API (under `/api`)

Every route with its shapes: [docs/api.md](../../../docs/api.md#learnings).

| Route | What |
|---|---|
| `GET /learnings?repository=&review_id=` | The learnings, newest first, with how often each was applied, and the connected repositories. |
| `POST /learnings` | Dismiss a review's finding (`{review_id, finding_id, reason?, scope?}`), or add one by hand (`{repository, title, …}`). |
| `GET\|PUT\|DELETE /learnings/{id}` | One; change `reason`, `scope`, `enabled`; remove. |

**An outcome too.** The finding a learning was made from has the outcome `dismissed` in Insights while the learning exists, switched on or off; removing it brings the earlier outcome back (decision 0044; `dismissals`, through the shell).

**Events.** `learnings.changed` `{id, repository, change: "added" | "updated" | "removed"}` after each change is written; never the text.

## Tables (migrations 5000-5999)

- `learnings` (5001): the finding's words and tags as they were, the reason, the scope, on or off, the review and finding it came from, and who added it (`made_by`; null, "not recorded", from before there were accounts or on a server without any). No foreign key to the code reviewer's tables (another module's): a learning outlives its review and its repository's connection.

How often one was applied is not stored: it is read from the stored reviews (`review.learnings`) when asked.

## With other modules

It imports none. The shell hands it (`Reviews`) a review's finding, the connected repositories and how often each learning was applied. With the code reviewer off, stored learnings can be read, changed and removed; none can be added (409), and the counts are `null`.

## Page (`ui/web/`)

- `index.js`: registers the page (`/learnings`) and offers `learnings.dismiss` in the registry, which the review page asks for; with this module off there is no button and no link.
- `dismiss.js`: the button and its form on a finding's card. Not offered on a secret or a known vulnerability.
- `learnings.js`: the list, one learning, the form to add one by hand. Text only ever set as text.
- `fields.js`: the reason and paths fields both use.

## Not built yet

Offering "Wrong" marks as suggestions, learnings across repositories, and learnings for the CLI.
