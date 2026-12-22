# answer-reply: the instructions

One chat request per reply (`system.md`, `task.md`), and, before a withdrawal is taken, one yes/no question to the decision model (`question.md`, `shown.md`).

- `system.md`: what the three decisions mean, and what is not a reason to withdraw. No placeholders.
- `task.md`: `{{finding}}`, `{{code}}` and `{{thread}}` must stay, each inside its block. The reply format follows it, from the code: the parser depends on it.
- `question.md`: the second look's question. No placeholders. Keep it strict.
- `shown.md`: what it is shown. `{{finding}}`, `{{code}}`, `{{thread}}` and `{{reason}}` must stay, and so must the first paragraph.
- `settings.md`: never sent. `Withdraw at`: the chance of yes from which a withdrawal is taken (`80%` or `0.80`; over 50%).

A file that cannot be used falls back to the committed one. Measure a change on the cases first: [devtools/eval/replies](../../../../devtools/eval/replies/README.md).

This file is never sent to a model.
