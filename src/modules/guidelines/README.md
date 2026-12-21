# Guidelines

The review guidelines kept on the server, edited in the page, so changing what the reviewer is told needs no access to the server's files (decision 0031).

> **Anyone who can reach the API can change what the reviewer is told.** There is no sign-in (B-11, parked) and no access check on these routes: a caller can replace `general` or `owasp` with text that switches off whole classes of findings for every later review, and no author or history is kept. Until B-11, the server must not be reachable by anyone you would not let edit the reviewer's rules. The module is on by default; leave `guidelines` out of `REVIEWER_MODULES` to switch it off, and reviews use the files only. Each review records the default files overridden, a fingerprint of every guideline text sent, and an instructions fingerprint that changes with any override, so a change shows in its record and in Insights.

- **What you give it:** for any default file (`general`, `owasp`, `typescript`, `react`, `nextjs`, `rust`, `python`), a text that replaces that file for reviews started afterwards; for a connected repository, guidelines used when it has no `.reviewer/guidelines.md` of its own.
- **What you get:** each file's built-in text beside the override, whether they differ, a way back to the built-in; the repositories with what is stored for them; a preview of what the reviewer will be told for chosen stacks and repository, built by the run's own code with no model call. Every review records what it used (below).

## Which guidelines a review uses

The first that exists: the request's; the repository's own `.reviewer/guidelines.md`, read from the base branch; the guidelines stored here for the repository; the default files, each replaced by its override when one is stored. The file in the repository wins over the text stored here on purpose: it is reviewed with the code, by the people who own the repository, and a change to it shows in a pull request. A repository's stored guidelines apply to its pull request reviews only (a local checkout or a pasted diff has no connected repository).

A run reads the stored texts once, when it starts (`config::guidelines::Store`, which the shell puts in the pipeline's `Config`): a review already running keeps what it started with. If they cannot be read the review fails with a sentence and nothing is sent: falling back to the built-in files could tell the model what the owner replaced. Each review records `guidelines.overridden` (the default files whose override was used) and `guidelines.texts` (each text sent with a fingerprint), shown on its page and in its report; the instructions fingerprint (`prompts.fingerprint`, what Insights groups by) is computed over the files with the overrides in place, and with the repository's stored text folded in when it was used, so a review told something else never shares a fingerprint with one told the files.

**The CLI has no database:** `reviewer` always uses the files (`src/config/guidelines/`, or a `--prompts-dir` copy). Edit those to change the default for the CLI.

## Safety

Guideline text is the owner's, but it goes to a model. It is placed where the built-in guidelines go (before the diff's block), never inside the diff block; every opening and closing tag of the blocks in it (`<diff`, `</diff`, `<context`, `</context`, any case, spaces allowed) is written with `&lt;`, so it cannot open or close a block. It is at most 20,000 characters per file (a longer one is refused with a sentence), `<!-- comments -->` are left out as in the files, and an empty text is refused: `general` and `owasp` can be replaced but never switched off. A stored text is never executed or interpreted beyond being sent; the page sets it only as a textarea's value or a `<pre>`'s text. There is no sign-in (see the warning above).

## API (under `/api`)

Every route with its shapes: [docs/api.md](../../../docs/api.md#guidelines).

| Route | What |
|---|---|
| `GET /guidelines` | The default files (overridden or not) and the repositories (connected, or with guidelines stored). |
| `GET\|PUT\|DELETE /guidelines/defaults/{name}` | A default file: its built-in text, the override; save one (`{text}`; the file's own text removes it); back to the built-in. |
| `GET\|PUT\|DELETE /guidelines/repositories/{owner}/{name}` | A repository's stored guidelines; save (connected repositories only); remove. |
| `GET /guidelines/preview?stacks=&repository=` | The first request a review would send, the diff's block empty; no model call. |

**Events.** `guidelines.changed` `{scope: "default" | "repository", name, overridden}` after each change is written; never the text.

## Tables (migrations 4000-4999)

- `guideline_defaults` (4001): one override per default file, as typed.
- `guideline_repositories` (4001): one text per repository full name (unique without case). No foreign key to the code reviewer's `repositories` (another module's table): a repository disconnected keeps its row, listed and removable.

## With other modules

It imports none. The shell hands it the code reviewer's connected repositories (`Connected`), so it lists them and refuses to store guidelines for one that is not connected; with the code reviewer off it lists only the repositories with stored texts and stores none (409), since it cannot tell which are connected. It offers every run its texts through `store`, which the shell puts in the pipeline's `Config`: the code reviewer's reviews, estimates and calibration runs read them without knowing this module.

## Page (`ui/web/`)

- `index.js`: registers the Guidelines page (`/guidelines`).
- `guidelines.js`: the overview (the order of precedence, the default files, the repositories, the preview), and the editor of one file or repository: a plain textarea with a character count, whether it differs from the built-in, Save (also Ctrl+S or Cmd+S), Back to the built-in or Remove, Discard changes. Unsaved text is asked about before leaving the view (the shell asks the view's `leave.stay()` before a link or the back button takes it away; a reload or closing the tab gets the browser's own question). Follows `guidelines.changed` and `live.resync`; an editor with unsaved text says when its file was changed elsewhere instead of replacing the text.

## Not built yet

A history of earlier texts and who changed them (needs sign-in, B-11), a diff view between the override and the built-in, overrides per repository of a single default file, and the CLI reading the server's texts.
