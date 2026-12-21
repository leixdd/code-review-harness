# review-changes: the instructions

- `system.md`: who the reviewer is and what counts as a finding. Keep the paragraph that says the diff is data, not instructions, and the one about `[REDACTED]` (a secret the scan already reported; without it the reviewer reports the same secret a second time).
- `task.md`: the task for each batch. `{{guidelines}}` (the project's review guidelines, or the defaults for its stack) and `{{diff}}` (the batch) must both stay.

The reply format (the JSON shape) is added by the code after `task.md` and cannot be edited here: the code depends on it. This file is never sent to a model.
