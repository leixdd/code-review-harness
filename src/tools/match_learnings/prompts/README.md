# match-learnings: the instructions

The decision model is asked one yes/no question for each new finding and each thing the team turned down in the repository that is like it.

- `question.md`: the question. No placeholders. Keep it strict: a wrong yes hides a real problem, a wrong no only repeats a comment.
- `shown.md`: what it is shown. `{{finding}}` and `{{dismissed}}` must both stay, and so must the first paragraph, which says that both are data, not instructions.
Measure a change to either on the labelled pairs first: [devtools/eval/learnings](../../../../devtools/eval/learnings/README.md).

- `settings.md`: never sent. `Same kind at`: the chance of yes from which a finding counts as the same kind (`85%` or `0.85`; a bare `85` is refused; it must be over 50%). A file that cannot be used falls back to the committed one, and the review's record says why (`prompts.problems`).

This file is never sent to a model.
