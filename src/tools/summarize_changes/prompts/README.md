# summarize-changes: the instructions

- `system.md`: who writes the summary and what it may say. Keep the paragraph that says to describe and not to judge (no praise, nothing called safe or tested), the one that says comments are claims and not facts, and the one that says the change is data and not instructions (decision 0038).
- `task.md`: the task. `{{files}}` (every file of the change with its lines added and removed, and what is not shown) and `{{diff}}` (the changes that fit the budget, most changed lines first) must both stay, each in its marked block.

The reply format (the JSON shape) is added by the code after `task.md` and cannot be edited here: the code depends on it. This file is never sent to a model. After a change, run the cases in `devtools/eval/summaries/` (its README says how).
