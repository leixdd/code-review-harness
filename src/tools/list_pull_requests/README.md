# list_pull_requests: list a repository's open pull requests

**Its one job:** List a repository's open pull requests, newest first, drafts included and marked.

| | |
|---|---|
| Category | code |
| In | A `GitHost` and `owner/name`. |
| Out | `Vec<PullRequest>` (number, title, author and whether the host says it is a bot, draft or not, head commit, branches, address, times). |
| Model | None. One request to the git host per 100 open pull requests (at most 10 pages). |
| Used by | `src/modules/code_reviewer/` (the pull requests page and automatic review) |

## How it works

- `list` asks the host for the open pull requests and puts the newest first (by when it was opened; the higher number first on a tie).
- It leaves none out: whether a draft or a bot's pull request is reviewed automatically is the repository's rule (`code_reviewer`'s `model::auto_skips`, decision 0034).

## Files

| File | What |
|---|---|
| `mod.rs` | The tool's job, its `CATEGORY` and `NAME`, and what it exports. |
| `list.rs` | `list` and its test. |

## Limits

- At most 1,000 open pull requests are read.
- GitHub only (`shared::github::GitHubApi`); another host is a new `GitHost`.

Like every tool, it uses only the platform (`src/platform/`) and the shared pieces (`src/shared/`), and imports no other tool. See [the tool map](../../../docs/tools.md).
