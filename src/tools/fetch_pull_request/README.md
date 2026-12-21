# fetch_pull_request: fetch a pull request from a git host

**Its one job:** Turn "pull request #12 of owner/name" into what a review needs, with the repository's own rules read at the base branch.

| | |
|---|---|
| Category | code |
| In | A `GitHost`, `owner/name`, the number, and where a repository keeps its guidelines (the run passes `.reviewer/guidelines.md`). |
| Out | `FetchedPull { pull, diff, head_sha, scope, guidelines, package_json }`. |
| Model | None. Four requests to the git host. |
| Used by | `src/pipeline.rs` (`Source::Pull`) |

## How it works

- Reads the pull request (its head commit and base branch), then its unified diff.
- Reads the guidelines file and the root `package.json` **at the base branch**, never the head: a change cannot rewrite the rules it is reviewed by, as with a checkout's review. A file that is not there is `None`.
- `scope` says what was compared: `pull request #12 of owner/name: <title>` (the title cut at 200 characters).
- `head_sha` is the commit the diff is of; the review is posted against it.

## Files

| File | What |
|---|---|
| `mod.rs` | The tool's job, its `CATEGORY` and `NAME`, and what it exports. |
| `fetch.rs` | `fetch`, `FetchedPull`, and the tests (a fake host that records which branch each file was read at). |

## Limits

- The diff's size is checked by the run (4 MB, as for any diff); GitHub itself will not produce very large diffs and answers 406, which is said in a sentence.
- Only the root `package.json` is read for stack detection (a checkout's review also reads those of the folders above each touched file).

Like every tool, it uses only the platform (`src/platform/`) and the shared pieces (`src/shared/`), and imports no other tool. See [the tool map](../../../docs/tools.md).
