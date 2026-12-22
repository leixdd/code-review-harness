# The instructions for the models

Every instruction a model is given is a Markdown file that lives with its owner:

| What | Where | Used for |
|---|---|---|
| The reviewer | `src/tools/review_changes/prompts/` (`system.md`, `task.md`; `context.md` when there is context beyond the diff) | Each batch of a diff |
| The checker | `src/tools/check_finding/prompts/` (`system.md`, `task.md` for the chat model; `question.md`, `shown.md` for the decision model; `context.md` for both when the finding has context beyond the diff; `settings.md`, its lines, never sent) | The second look at each finding |
| The comparison with what the team dismissed | `src/tools/match_learnings/prompts/` (`question.md`, `shown.md`; `settings.md`, its line, never sent) | Each finding like something dismissed in its repository |
| The summary of the change | `src/tools/summarize_changes/prompts/` (`system.md`, `task.md`) | One call per review, where it is switched on |
| The default guidelines | `src/config/guidelines/` (`general.md`, `owasp.md` and one per stack) | A review with no guidelines of its own |

They are read at the start of every review, so an edit applies to the next one without a rebuild or a restart. `<!-- comments -->` are never sent. A `{{placeholder}}` a file needs must stay; a file that is empty or broken is replaced by the built-in text for that review, and the review's record says so (`prompts.problems`). Each owner's folder has a README with the details.

To try a change without touching the committed files, make a copy with the layout `tools/review-changes/…`, `tools/check-finding/…`, `tools/match-learnings/…`, `tools/summarize-changes/…`, `guidelines/…` and pass it as `--prompts-dir` (or `REVIEWER_PROMPTS_DIR`). Preview exactly what would be sent, with no model called:

```bash
./target/release/reviewer <checkout> --base main --show-prompt
```

This folder holds only this guide. It is never sent to a model.
