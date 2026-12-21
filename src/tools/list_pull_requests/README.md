# list_pull_requests: list a repository's pull requests open for review

**Its one job:** Say which of a repository's pull requests a reviewer should see: the open ones that are not drafts, newest first.

| | |
|---|---|
| Category | code |
| In | A `GitHost` and `owner/name`. |
| Out | `Vec<PullRequest>` (number, title, author, head commit, branches, address, times). |
| Model | None. One request to the git host per 100 open pull requests (at most 10 pages). |
| Used by | `src/modules/code_reviewer/` (the pull requests page and automatic review) |

## How it works

- `list` asks the host for the open pull requests and passes them through `open_for_review`.
- `open_for_review` is the rule, kept pure so it is tested without a host: drafts are left out, the newest first (by when it was opened; the higher number first on a tie).

## Files

| File | What |
|---|---|
| `mod.rs` | The tool's job, its `CATEGORY` and `NAME`, and what it exports. |
| `list.rs` | `list`, `open_for_review`, and the tests. |

## Limits

- At most 1,000 open pull requests are read.
- GitHub only (`shared::github::GitHubApi`); another host is a new `GitHost`.

Like every tool, it uses only the platform (`src/platform/`) and the shared pieces (`src/shared/`), and imports no other tool. See [the tool map](../../../docs/tools.md).
