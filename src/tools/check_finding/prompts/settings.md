<!--
Tool: check-finding, when it checks with the decision model. Read by the
reviewer, never sent to a model.

The decision model gives the chance p that a finding is a real problem:
- "Confirmed at": confirmed when p is at or above this line.
- "Rejected at": rejected when p is at or below this line (lower than
  "Confirmed at"). Between the two lines the finding is unsure.
- "Reasoning when unsure": on lets the model reason before it answers when
  its answer falls in the band below; its reasoning becomes the check's
  reason. Off: never (faster; the reason is built from the numbers).
- "Reason between": the band where it reasons. The endpoint takes one line
  on the more likely answer, so the band must be the same distance either
  side of 50% (30% and 70%, 20% and 80%).

These values are the DEFAULT (2026-12-21, chosen by the implementer, not
measured). A flag (--confirm-at, --reject-at) or the decision model's
profile saved on the server's Calibration page wins over the two lines
here, in that order (decision 0026); the reasoning band is always this
file's. A file that cannot be read falls back to the committed values, and
the run says so.
-->

## Settings

- Confirmed at: 70%
- Rejected at: 30%
- Reasoning when unsure: on
- Reason between: 30% and 70%
