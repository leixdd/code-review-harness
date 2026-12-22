# match_findings: match findings across two reviews of a pull request

**Its one job:** Say which findings of a follow-up review an earlier review of the same pull request already reported, which earlier findings had their line changed by the new commits, and where each earlier finding is now.

| | |
|---|---|
| Category | code |
| In | The new review's findings (at the new head), the earlier findings (at the head the earlier review covered), and `Changes`: the parsed diff between the two heads (`Changes::Diff`), or `Changes::Unknown` when the history was rewritten (a force-push) and there is none. |
| Out | `Matched { same, lines_changed, moved }`: pairs `(new, earlier)` of indexes; the earlier findings whose line the diff changed or removed (or whose file it deleted) and that were not found again ("addressed?"); each earlier finding's file and line at the new head (`Moved`). |
| Model | None. No file, no network. Costs nothing. |
| Used by | `src/pipeline/follow_up.rs` (a follow-up review, decision 0029) |

## The rule (the implementer's, decision 0029, not yet reviewed by the owner)

Conservative: when unsure, a finding is **new**. A repeat costs a duplicate comment; a finding wrongly hidden costs a missed bug.

1. **Move the earlier finding to the new head.** Its file is followed through a rename in the diff; a deleted file has no place (it cannot match, and its finding's lines are said changed). Hunks above its line shift it by what they added minus what they removed; a context line maps to its new number; a removed line (changed or deleted) maps to the first new line after it in the hunk (else the nearest before) and is marked changed. With `Changes::Unknown` nothing moves.
2. **Two findings are the same** when all hold:
   - the same `source` (`review-changes`, `scan-secrets`, `scan-dependencies`): a secret never matches a model's finding;
   - the same file at the new head;
   - the moved earlier line within `NEAR_LINES` (3) of the new finding's line, or `WIDE_LINES` (15) when lines could not be moved;
   - alike titles: the same words in order, or a similarity (shared distinct words over all distinct words) of at least `SAME_TITLE` (0.5), or at least `SAME_TITLE_WITH_TAG` (0.25) when both carry the same CWE or OWASP tag.
   Words are lower case, letters and digits, three or more long, with `ies`/`ing`/`ed`/`s` endings taken off and a short list of words that name no problem (`the`, `missing`, `possible`, `issue`, …) left out. Comments and severities are not compared: models reword and re-grade.
3. **Each finding once.** Every passing pair is ranked closest first, then most alike, then in order; a finding already paired is skipped.
4. **Addressed?** An earlier finding whose own line was changed or removed (or whose file was deleted) and that no new finding matched. A statement about the lines, never a claim that the problem is fixed. With `Changes::Unknown`, none.

## Files

| File | What |
|---|---|
| `mod.rs` | The tool's job, its `CATEGORY` and `NAME`, and what it exports. |
| `matching.rs` | `match_findings` (with `shared::words::similarity`), `Changes`, `Matched`, `Moved`, the constants, and the tests (moved lines, a rename, a deleted file, near-duplicates, true differents, a shared CWE, a secret against a model finding, changed lines found again or not, a rewritten history). |

## Limits

- It compares what it is given: the caller leaves out earlier findings the author was never shown (rejected ones, and those held back from posting, decisions 0034 and 0035), so such a finding found again is new.
- Line rules only: a finding about a block that moved far (a function moved to another place in the file, or to another file without a rename) is new.
- Titles in other languages than English are compared by their words all the same, without the stop list.
- Two different problems on the same line with alike titles are taken as one.

Like every tool, it uses only the platform (`src/platform/`) and the shared pieces (`src/shared/`), and imports no other tool. See [the tool map](../../../docs/tools.md).
