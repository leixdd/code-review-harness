# platform: layer 0

What any AI harness needs, whatever it is for. Nothing here knows about diffs, findings or tools by name, so it can be reused as it is.

| File | What |
|---|---|
| `provider.rs` | `ChatModel`, the one trait every AI call goes through, and `OpenAiCompatChat`, which speaks to any OpenAI-compatible server (Novita by default). `complete_parsed` asks up to three times and counts every attempt. |
| `prompts.rs` | The prompt engine. A tool declares its instruction files (`Declaration`, `InstructionFile`); `Prompts::load` reads them from disk with the compiled-in text as fallback, removes comments, checks placeholders and fingerprints the set. |
| `usage.rs` | What each call used (`ChatUsage`), per tool and per stage (`Usage`), the prices applied and the cost. |

## Rules

- Nothing outside `provider.rs` names a provider or a model.
- Every call is counted, including retries and replies that could not be used.
- A reasoning model is asked for `low` effort by default (`REVIEWER_REASONING_EFFORT`): its own default spent about eight times the tokens on one measured batch and, on larger ones, every token it had.
- A reply that used its whole output limit (`REVIEWER_MAX_OUTPUT_TOKENS`, default 32,000) without answering is not asked again: the same request would end the same way and be paid for twice.
- A run never fails because of an edited instruction file: the built-in text is used for that file and the problem is reported.
