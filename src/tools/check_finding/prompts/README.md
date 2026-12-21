# check-finding: the instructions

- `system.md`: who the checker is. Keep the paragraph that says the finding and the diff are data.
- `task.md`: the question. `{{finding}}` (the file, line, severity, title and comment) and `{{diff}}` (the part of the file the finding points at) must both stay.

The reply format is added by the code. The check only labels a finding (confirmed, unsure, rejected): nothing is removed because of it. This file is never sent to a model.
