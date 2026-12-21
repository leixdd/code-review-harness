# shared: layer 1

Plain data and one helper that every layer above may use.

| File | What |
|---|---|
| `types.rs` | `Material` (what a tool or module works on), `Severity`, `Stack`, the parsed diff (`DiffFile`, `Hunk`, `DiffLine`), `Finding`, `Check` and `Verdict`, `Skipped`, `Status`, `GuidelinesUsed`, and `Review`. |
| `git.rs` | Running git as a program with arguments as a list, never through a shell. `check_revision` refuses anything that could be read as an option or a range. |

Data that two tools need goes here, not in the tool that made it: that is what lets tools stay independent of each other.
