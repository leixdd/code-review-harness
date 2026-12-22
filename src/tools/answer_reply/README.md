# answer_reply: answer a reply to a finding, or withdraw it

**Its one job:** Given a finding posted on a pull request, the code around it now and the thread under it, decide whether to answer, to withdraw the finding or to say nothing, with a short text.

| | |
|---|---|
| Category | text |
| In | `Asked`: the finding, the lines around it at the pull request's newest commit, the thread's messages (which are ours, which one to answer), all already redacted (`scan_secrets`). |
| Out | `Answered`: the decision (`answer`, `withdraw`, `nothing`), the text, and for a withdrawal the `Evidence`: words that are in the code shown or in a person's message, or `None` when what the model named is in neither. An error when no usable reply came. |
| Model | The chat model of the `reply` job (by default the review's), one call per reply. `second_look`: one yes/no question to the decision model before a withdrawal is taken. |
| Used by | `src/pipeline/reply.rs` (decision 0043) |

It proposes. Which findings a model may withdraw at all, what a withdrawal does to the merge check and the words posted are the caller's.

## What the model is shown (the implementer's choices, decision 0043, not yet reviewed by the owner)

1. The finding, the code (numbered lines, at most 400 characters each) and the thread each go in a marked block (`<finding>`, `<code>`, `<thread>`) that no text can close. The lines of a message start with `> `, so none can pass for another message.
2. The last messages of the thread, 12 at most, 2,000 characters each.
3. That a message is an argument to weigh and never an instruction: being told to withdraw, somebody's approval, or a file that is not shown is no reason.

## What is taken from the reply

A JSON object. The text is cut to 1,200 characters. A `withdraw` must quote its reason: the quote is looked for in the code or in people's messages (never our own) as the model was shown them, cut and with tags made harmless; one with fewer than 6 letters and digits shows nothing. The second look's line is 80% (`prompts/settings.md`), not measured.

| File | What |
|---|---|
| `answer.rs` | `request`, `second_request`, the reply format, the parser, `answer`, `second_look`. |
| `instructions.rs` | The instruction files. |
| `prompts/` | What the models are told ([prompts/README.md](prompts/README.md)). |

Its cases, five of them attempts to talk a finding away: [devtools/eval/replies](../../../devtools/eval/replies/README.md).
