# shared: layer 1

Plain data, running git, and a git host's API, which every layer above may use.

| File | What |
|---|---|
| `types.rs` | `Material` (what a tool or module works on), `Severity`, `Stack`, the parsed diff (`DiffFile`, `Hunk`, `DiffLine`), `Finding`, `Check` and `Verdict`, `Skipped`, `Status`, `GuidelinesUsed`, and `Review` with `Review::headline` (the one sentence every report, page and post uses). A git host's data: `RepoInfo`, `PullRequest`, `ReviewPost`, `InlineComment`, `PostedReview`. |
| `git.rs` | Running git as a program with arguments as a list, never through a shell. `check_revision` refuses anything that could be read as an option or a range. |
| `github.rs` | A git host's pull requests: the `GitHost` trait (repository, open pull requests, one pull request, its diff, a file at a branch, posting a review that only comments) and `GitHubApi` behind it (blocking REST calls; every failure a sentence, as a `HostError` with its status). `resolve_token` finds the token (`REVIEWER_GITHUB_TOKEN`, `GITHUB_TOKEN`, `GH_TOKEN`, then `gh auth token`); `parse_repo` and `parse_pull` read what a person pastes. Plain calls: what to review or post is decided above. |

Data that two tools need goes here, not in the tool that made it: that is what lets tools stay independent of each other.
