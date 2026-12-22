# split_diff: split a unified diff into reviewable batches

**Its one job:** Parse a diff into files and hunks with line numbers, leave out what should not be reviewed, put the riskiest files first when asked, and group the rest into batches a model can read with care.

| | |
|---|---|
| Category | code |
| In | Diff text; a budget in characters (default 24,000, about 6,000 tokens); the paths a repository's rules ignore (`shared::globs`, none by default). |
| Out | `Plan { batches, skipped }`: each batch is one review request; each skipped file has its reason and whether it was left out on purpose (`by_design`). |
| Model | None. Costs nothing. |
| Used by | `src/pipeline.rs` |

## How it works

- `parse` reads git's unified diff. Inside a hunk the header's line counts decide what is content, so a removed line starting with `-- ` is never taken for a file header. `parse_whole` also names the files that are not plain lines (a carriage return in a line, a symbolic link, a submodule), read in the same pass.
- Left out on purpose: binary files, deleted files, lock files, minified and generated files, vendored and build folders, and files that usually hold secrets (`.env`, `*.pem`, `id_rsa`).
- Also left out on purpose, first of all: a file whose path a rule of the repository ignores, with the pattern in its reason (decision 0034). The caller scans the whole diff for secrets and dependencies before planning.
- A file over the budget is split by hunk into parts, and a hunk over the budget (a long new file is one hunk) is cut by lines into numbered parts. Only a single line over the budget is skipped and marked `by_design: false`, which makes the review incomplete.

## The order of risk

When a review has a ceiling (decision 0041) `rank` puts the riskiest files first, so that what does not fit is what matters least. Plain points, no model; a file's points are added up, and its reasons are shown beside its name:

| Points | Reason | When |
|---|---|---|
| 200 | something that looks like a secret was found in it | `scan_secrets` found one |
| 200 | it adds a package with a known vulnerability | `scan_dependencies` found one (not known to an estimate, which looks nothing up) |
| 100 | an earlier review had findings in it | a follow-up |
| 50 | authentication or access | a whole word of the path: `auth`, `login`, `session`, `password`, `token`, `permission`, `role`, `middleware`, `admin`, `account`, `access`, ... |
| 50 | payment | `payment`, `billing`, `checkout`, `invoice`, `price`, ... |
| 50 | CI, deployment or permissions | `.github/`, `.gitlab/`, `Dockerfile*`, `docker-compose*`, `*.tf`, `CODEOWNERS`, `Makefile`, `CMakeLists.txt`, ... |
| 40 | SQL or a migration | `sql`, `migration`, `schema`, `query`, ... |
| 30, 25, 15, 10, 0 | code, configuration, another kind of file, a test, documentation | the file's extension and folder; always one of them |
| 15 or 8 | how many lines changed | from 400, from 100 |
| 2 | a new file | |

- **A renamed file is judged by both its paths**, the riskier one counting, and what was found under either is about it; its reason says so when the old path decided.
- **Documentation** is a text by its extension (not a list of what is installed: `requirements*.txt` and `constraints*.txt` are configuration), or a file under `docs/` that is neither code nor configuration: `docs/auth/middleware.ts` is code.
- A word counts only whole (`auth` in `src/auth/login.ts` and `userAuth.ts`, not in `authors.ts`), and not for a test or a document: what those are about does not make them risky.
- **The same diff gives the same order**: files with equal points keep the diff's order.
- **What a change says cannot move a file down.** Only paths, counts of lines and what our own checks found are used, never the text of a line. A change can still name its own files harmlessly, or add many risky-looking ones that use the ceiling up: the review therefore always lists every file it left out, with its reason, and is not complete until they are reviewed.

## Files

| File | What |
|---|---|
| `mod.rs` | The tool's job, its `CATEGORY` and `NAME`, and what it exports. |
| `parse.rs` | `parse`: diff text to `Vec<DiffFile>`; `parse_whole`: that and the files that are not plain lines. |
| `rank.rs` | `rank`, `Facts`: the order of risk and each file's reason. |
| `plan.rs` | `plan`, `Plan`, `DEFAULT_BATCH_CHARS`. The skip rule by path is `shared::sources::skip_reason`, shared with the context beyond the diff, so a file left out of the diff is never read as context either. |

## Limits

- The skip rules are a fixed list (`shared::sources::skip_reason`); a repository's ignored paths add to them, nothing takes from them.
- Paths with unusual quoting in `diff --git` lines are handled only in the common cases.

Like every tool, it uses only the platform (`src/platform/`) and the shared pieces (`src/shared/`), and imports no other tool. See [the tool map](../../../docs/tools.md).
