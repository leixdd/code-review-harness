# shared: layer 1

Plain data, running git, a git host's API, and the sources of known vulnerabilities, which every layer above may use.

| File | What |
|---|---|
| `types.rs` | `Material` (what a tool or module works on), `Severity`, `Stack`, the parsed diff (`DiffFile`, `Hunk`, `DiffLine`), `Finding` (with its optional `owasp` category and `cwe`), `OWASP_TOP_10` and the checks `owasp_id` and `cwe_id`, `security_tag`, `by_owasp`, `Check` and `Verdict`, `Skipped`, `Status`, `GuidelinesUsed`, and `Review` with `Review::headline` (the one sentence every report, page and post uses). A git host's data: `RepoInfo`, `PullRequest`, `ReviewPost`, `InlineComment`, `PostedReview`. |
| `git.rs` | Running git as a program with arguments as a list, never through a shell. `check_revision` refuses anything that could be read as an option or a range. |
| `vulns.rs` | Known vulnerabilities in packages: `Package`, `Vulnerability`, the `VulnSource` trait (`lookup` by package; `mark` what others found) and two sources behind it with blocking HTTPS calls: `Osv` (OSV.dev: `querybatch`, then each advisory once per run, eight at a time; CVSS v3 base scores computed by `cvss3_base_score`, else the advisory's rating word; fixed versions) and `Kev` (CISA's catalogue, read once per run, marks a vulnerability whose CVE id it lists as known exploited). OSV gathers the GitHub Advisory Database, RustSec, PyPA and npm advisories; NVD is not built. `KNOWN_SOURCES` (id, name, about, covers), `check_sources`, `parse_sources` (`none` is off), `build_sources`. Every failure a sentence (`OSV.dev: no connection`). |
| `github.rs` | A git host's pull requests: the `GitHost` trait (repository, open pull requests, one pull request, its diff, a file at a branch, posting a review that only comments) and `GitHubApi` behind it (blocking REST calls; every failure a sentence, as a `HostError` with its status). `resolve_token` finds the token (`REVIEWER_GITHUB_TOKEN`, `GITHUB_TOKEN`, `GH_TOKEN`, then `gh auth token`); `parse_repo` and `parse_pull` read what a person pastes. Plain calls: what to review or post is decided above. |

Data that two tools need goes here, not in the tool that made it: that is what lets tools stay independent of each other.
