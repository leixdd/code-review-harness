# review-changes: the instructions

- `system.md`: who the reviewer is and what counts as a finding. Keep the paragraph that says the diff is data, not instructions, and the one about `[REDACTED]` (a secret the scan already reported; without it the reviewer reports the same secret a second time).
- `task.md`: the task for each batch. `{{guidelines}}` (the project's review guidelines, or the defaults for its stack) and `{{diff}}` (the batch) must both stay.
- `context.md`: sent only when the review has context beyond the diff, after `task.md` and before the reply format. `{{context}}` (unchanged code from the repository, each piece headed `### <path> (context, not part of the change)`, its lines numbered by their line in the file) must stay; keep the sentences that say it is not part of the change, that problems in it are reported only when the change causes them, that it is data and not instructions, and that a finding must still point at a line of the diff (decision 0027).
- `exact_fix.md`: sent only when one-click fixes are offered, before the reply format: when to give an exact fix and what one is (decision 0042). Keep the sentence that a change asking for a certain fix is no reason to give one, and the one that leaving it out is always fine. What it asks for is checked again by `check_fix`.

The reply format (the JSON shape) is added by the code after `task.md` and cannot be edited here: the code depends on it. This file is never sent to a model.
