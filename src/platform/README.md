# platform: layer 0

What any AI harness needs, whatever it is for. Nothing here knows about diffs, findings or tools by name, so it can be reused as it is.

| File | What |
|---|---|
| `provider.rs` | The two model traits every AI call goes through. `ChatModel`, for text: `OpenAiCompatChat`, which speaks to any OpenAI-compatible server (Novita by default), and `CliChat`, which runs Claude Code or OpenCode in headless mode once per call on the machine's login (`Provider` says which; decision 0020). Claude Code is asked for `opus` at `medium` effort unless `REVIEWER_MODEL` / `REVIEWER_CLI_EFFORT` say otherwise (`CliSettings::effort_for`; OpenCode gets no effort flag). `complete_parsed` asks up to three times and counts every attempt. `Classifier`, for a choice, a yes/no or a score: `NovitaClassifier`, Novita's decision endpoint (`autotrust/jev-27b-vl`; decision 0023), with the request and reply shapes of the marketing harness (`Ask`, `Thinking`, `Decision`; text parts only). |
| `prompts.rs` | The prompt engine. A tool declares its instruction files (`Declaration`, `InstructionFile`); `Prompts::load` reads them from disk with the compiled-in text as fallback, removes comments, checks placeholders and fingerprints the set. A file is `FileKind::Sent` (to a model) or `FileKind::Settings` (a tool's `## Settings` list, never sent, checked by the tool's own reader when it is loaded); `settings_items`, `chance` and `on_off` read such a list. |
| `usage.rs` | What each call used (`ChatUsage`), per tool and per stage (`Usage`), the provider, the prices applied and the cost. On a login (a command-line agent) there is no cost: the tokens are counted and the tool's own figure is kept apart as `reported_cost_usd`. The decision model's calls are counted apart (`ClassifierUsage` per tool in `classifier_by_tool`; input tokens billed, output, its thinking, not) and priced at its own price (`price_classifier`): added to `cost_usd` on the API, kept as `classifier_cost_usd` on any route, so on a login it is still a charge. |

## Rules

- Nothing outside `provider.rs` names a provider or a model (the pipeline only passes on the decision endpoint's address and model name from the settings).
- Every call is counted, including retries and replies that could not be used.
- A command-line agent gets the prompt on standard input (never in its arguments, never through a shell), runs in a fresh empty folder with no tools, and is stopped after its timeout. Its program is run through `RunProgram`, so tests never start a real agent. Its working folder is created with mode 0700, or the call fails. If its output is still open 2 s after it ends (something it started holds it), or reading it fails, the call fails with a sentence saying so: a reply is never read from part of the output.
- `Provider::route` is the one decision of how a provider's calls go and are counted: the pipeline picks the transport and settles the cost from it. A provider name stored with old usage is read with `Provider::from_stored`: no name is `api`, a name this build does not know is `Unknown` and its cost is not shown, never read as the API.
- A reasoning model is asked for `low` effort by default (`REVIEWER_REASONING_EFFORT`): its own default spent about eight times the tokens on one measured batch and, on larger ones, every token it had.
- A reply that used its whole output limit (`REVIEWER_MAX_OUTPUT_TOKENS`, default 32,000) without answering is not asked again: the same request would end the same way and be paid for twice.
- A run never fails because of an edited instruction file: the built-in text is used for that file and the problem is reported.
