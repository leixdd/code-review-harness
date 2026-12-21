# fetch_pull_request: fetch a pull request from a git host

**Its one job:** Turn "pull request #12 of owner/name" into what a review needs, with the repository's own rules read at the base branch.

| | |
|---|---|
| Category | code |
| In | A `GitHost`, `owner/name`, the number, where a repository keeps its guidelines (the run passes `.reviewer/guidelines.md`), and for a follow-up the head an earlier review covered. |
| Out | `FetchedPull { pull, diff, head_sha, scope, guidelines, package_json, covered }`. |
| Model | None. Four requests to the git host; for a follow-up five (history rewritten), seven (the range: the comparison's status, its diff, two merge bases) or eight (the base merged in: then the whole diff too). |
| Used by | `src/pipeline.rs` (`Source::Pull`) |

## How it works

- Reads the pull request (its head commit and base branch), then its unified diff.
- Reads the guidelines file and the root `package.json` **at the base branch**, never the head: a change cannot rewrite the rules it is reviewed by, as with a checkout's review. A file that is not there is `None`.
- `scope` says what was compared: `pull request #12 of owner/name: <title>` (the title cut at 200 characters).
- `head_sha` is the commit the diff is of; the review is posted against it.
- **A follow-up** (given an earlier head, decision 0029): the earlier head and the head must be full commit ids (`git::is_commit_id`: 40 or 64 hex; never a branch, a tag or a short id), then they are compared (`GitHost::compare`). The diff is only the commits since (`Covered::Since`; empty when they are the same commit, `identical`; the scope ends with `(the commits c1aaaaa..c2bbbbb)`) when the head descends from the earlier head (`ahead`) **and** the base branch was not merged in since: the merge base of the base branch with the earlier head and with the head is the same commit (`GitHost::merge_base`). A merge from the base moves the merge base, and the range would then hold the base's changes, which are not the pull request's. Otherwise (`behind`, `diverged`: the history was rewritten; the base merged in; the comparison or a merge base failing; a value that is no full commit id) it is the pull request's own diff (`pull_diff`, from its merge base), `Covered::WholeInstead` with the reason in a sentence, and the scope ends with `(the whole pull request again)`.

## Files

| File | What |
|---|---|
| `mod.rs` | The tool's job, its `CATEGORY` and `NAME`, and what it exports. |
| `fetch.rs` | `fetch`, `FetchedPull`, `Covered`, and the tests (a fake host that records which branch each file was read at, and compares: ahead, identical, diverged, failing, an option-like revision). |

## Limits

- The diff's size is checked by the run (4 MB, as for any diff); GitHub itself will not produce very large diffs and answers 406, which is said in a sentence.
- A merge of another branch than the base into the pull request's branch is part of the pull request (it is in its own diff too), so the range keeps it.
- Only the root `package.json` is read for stack detection (a checkout's review also reads those of the folders above each touched file).

Like every tool, it uses only the platform (`src/platform/`) and the shared pieces (`src/shared/`), and imports no other tool. See [the tool map](../../../docs/tools.md).
