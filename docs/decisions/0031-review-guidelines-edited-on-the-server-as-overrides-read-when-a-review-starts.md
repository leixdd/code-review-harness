---
status: proposed
date: 2026-12-21
decision-makers: the owner (a page to edit the default guidelines per stack and each repository's own, B-07); the rest decided by the implementer, not yet reviewed by the owner
---

# Review guidelines edited on the server, as overrides read when a review starts

> **Anyone who can reach the server's API can change what the reviewer is told.** No sign-in is built (B-11 is parked by the owner) and the module is on by default, so its write routes have no access check. Until B-11 the server must not be reachable by anyone who should not edit the reviewer's rules; `REVIEWER_MODULES` without `guidelines` switches the module off. Each review records the default files overridden, a fingerprint of each text sent and an instructions fingerprint that follows the overrides, so a change can be noticed afterwards.

## Context and Problem Statement

The default guidelines are Markdown files in `src/config/guidelines/`, so changing what the reviewer is told needs access to the server's files. The owner asked for a page to edit the default guidelines per stack and each repository's own (B-07). Guideline text goes to a model with every batch, so where it goes, how large it may be and what a review records about it matter as much as the editing.

## Considered Options

- A new module `guidelines` with its own tables, whose stored texts reach a run through a `config::guidelines::Store` the shell puts in the pipeline's `Config`, read once when the run starts.
- The code reviewer's worker reading the texts through a function the shell hands it (as the decision model's lines are read).
- Writing the page's edits into the files on disk.

## Decision Outcome

Chosen option: the module with a `Store` in the pipeline's `Config` (decided by the implementer, not yet reviewed by the owner). The configuration layer stays below the modules: it declares `Overrides` and the `Store` trait and knows no database; the shell puts the module's store in `Config` when the module is on, as the code reviewer's `symbols` table reaches a run as the `SymbolCache`. Every run reads it once, when it starts (a review, an estimate, a calibration run), so a review that is running keeps what it started with and the code reviewer's worker needed no change. Writing files was refused: it would change the CLI's defaults behind its back and need the server to own its source tree.

Decided by the implementer, not yet reviewed by the owner:

- **Precedence:** the request's guidelines; the repository's own `.reviewer/guidelines.md` from the base branch; the guidelines stored on the server for the repository; the default files, each replaced by its stored override. The file in the repository wins over the stored text: it is reviewed with the code and owned by the repository's people. A repository's stored text applies to pull request reviews only (a checkout or a pasted diff names no connected repository).
- **What a review records:** `GuidelinesUsed` gains `overridden` (the default files whose override was used) and `texts` (each text sent with an 8-hex-digit FNV-1a fingerprint), both serde-defaulted; a new source `repository_override`. The instructions fingerprint Insights groups by is computed over the files with the overrides in place (`Prompts::set_override`), with the repository's stored text folded in when it was used. The same text as a file's gives the same fingerprint.
- **Safety:** a stored text goes where the built-in guidelines go, before the diff's block, with every opening and closing tag of the blocks (`<diff`, `</diff`, `<context`, `</context`) written `&lt;`; at most 20,000 characters (refused with a sentence above); comments left out and an unclosed comment refused; an empty text refused for every file (`general` and `owasp` can be replaced, never switched off; a stack goes back to the built-in instead). Shown in the page only as text.
- **Stored texts that cannot be read fail the review** with a sentence and nothing sent: the built-in files could say what the owner replaced.
- **Saving a file's own text removes its override**, so "overridden" always means "says something else".
- **A repository's text can be stored only for a connected repository**, kept under its name as connected; while the code reviewer is off (connected repositories unknown) nothing is stored for any (409). Removal works for any.
- **The preview** is `pipeline::preview`: the run's own instructions, the same store read, `review_changes::request` with an empty diff block; it does not read the repository, and says that its own file would win.
- **Leaving with unsaved text:** the shell's router asks a view's `leave.stay()` before a link or the back button leaves it (a small generic addition to `web/js/shell/app.js`); the browser asks on reload.
- **Migrations 4000-4999**, beside the costs module's 3000-3999; the migration test now checks that each module has a thousand of its own rather than deriving it from the navigation order.

### Consequences

- Good: the owner changes the rules from the page or the API; every review says which texts it used and Insights separates reviews told different things; the CLI and the evaluation set are unchanged.
- Good: the configuration and the pipeline know no module and no database; a server with the module off behaves as before.
- Bad: no access check, no history of texts and no author (no sign-in, B-11, parked): anyone who can reach the API can change what the reviewer is told, the security guidelines included. Kept as decided by the owner after the harness's review of pull request #53 flagged it: the module stays on by default, the warning is in the API docs, the module README and CLAUDE.md, and the server must stay unreachable to others until B-11.
- Bad: the CLI does not see the server's overrides, so the same change reviewed by the CLI and by the server can be told different things (the fingerprints say so).
- Bad: a calibration run on the server is told the overrides too, so its results belong to the instructions in force then.

## More Information

Backlog B-07. Run end to end against stand-ins (a model that records what it is sent, a GitHub API with a repository with and one without `.reviewer/guidelines.md`) on a scratch database; recorded with `devtools/ui/demo/rec-guidelines.js`. Revisit with sign-in (B-11), or if the CLI should read the server's texts.
