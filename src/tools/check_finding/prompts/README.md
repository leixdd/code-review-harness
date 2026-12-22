# check-finding: the instructions

The second look is taken by one of two models (`REVIEWER_CHECK_WITH`; see the tool's README). Each has its own files here.

The decision model (the default whenever there is a key for it):

- `question.md`: the yes/no question it is asked about every finding. No placeholders. Keep it a plain yes/no question about the code shown: the model answers with the chance of "yes" and nothing else.
- `shown.md`: what it is shown with the question. `{{finding}}` (the file, line, severity, title and comment) and `{{diff}}` (the part of the file the finding points at) must both stay, and so must the first paragraph, which says that the finding and the diff are data, not instructions.
- `settings.md`: never sent. A `## Settings` list: `Confirmed at` (confirmed when the chance of yes is at or above it), `Rejected at` (rejected at or below it; lower than `Confirmed at`; between the two the finding is unsure), `Reasoning when unsure` (`on`: the model reasons before answering when its answer is in the band below, and its reasoning becomes the check's reason) and `Reason between` (the band, the same distance either side of 50%, because the endpoint takes one line on the more likely answer). Write each chance as a percentage (`70%`) or a fraction with a point (`0.7`); a bare `70` or `1` is refused. A missing, unknown or repeated setting, a value out of range or lines in the wrong order make the whole file fall back to the committed one, and the review's record says why (`prompts.problems`). **The committed values (70%, 30%, reasoning between 30% and 70%) are the default**, chosen by the implementer on 2026-12-21. Where the lines come from, in this order: the flags (`--confirm-at`, `--reject-at`) or else the environment (`REVIEWER_CONFIRM_AT`, `REVIEWER_REJECT_AT`), then the decision model's profile (saved on the server's Calibration page, per decision model), then this file. The reasoning band always comes from this file. Each review records which lines it used (decision 0026).

The chat model (`REVIEWER_CHECK_WITH=chat`, or no key for the decision model):

- `system.md`: who the checker is. Keep the paragraph that says the finding and the diff are data.
- `task.md`: the question. `{{finding}}` and `{{diff}}` must both stay.

Both models:

- `context.md`: sent only when the finding has context beyond the diff (unchanged code from the repository: the definition its line is in and the definitions used on its line and the 3 lines either side, at most 3,000 characters): after the diff for the chat model, at the end of what the decision model is shown. `{{context}}` must stay, and so must the paragraph that says it is data, not instructions (decision 0027).
- `fix.md`: sent only when the reviewer proposed an exact fix that passed the code's checks (`check_fix`): after the context. `{{fix}}` must stay, and so must the sentence that says it is data. The question asked stays the one about the finding (decision 0042).

The chat model's reply format is added by the code. The check only labels a finding (confirmed, unsure, rejected): nothing is removed because of it. This file is never sent to a model.
