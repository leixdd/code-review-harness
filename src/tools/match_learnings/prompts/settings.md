<!--
Tool: match-learnings. Read by the reviewer, never sent to a model.

The decision model gives the chance p that a new finding is the same kind
of issue as one the team turned down. It is held back only when p is at or
above "Same kind at"; anything lower, "not sure" included, is posted as
usual. The line must be over 50%.

85% was measured on 2026-12-22 with 61 invented pairs
(devtools/eval/learnings): no false match of 41, 14 of 20 true ones found
(19 without reasons). Strict on purpose, and the sample is small. A file that cannot be read falls back to the
committed value, and the run says so.
-->

## Settings

- Same kind at: 85%
