# config: the run's configuration (layer 2, open)

Built on the tools: it may use them, and they may not use it. The pipeline hands each tool the values it needs from here.

| File | What |
|---|---|
| `guidelines.rs` | Decides which review guidelines a run uses. The first that exists wins: the request's, the repository's `.reviewer/guidelines.md` (read from the base revision), the guidelines stored on the server for the repository, then the defaults for the stacks detected, each replaced by the owner's override when one is stored. Returns the text and a `GuidelinesUsed` record (the source, the default files overridden, a fingerprint of each text, a notice when the defaults apply). Also the checks on an owner's text (`check_text`: 20,000 characters, not empty, `general` and `owasp` never switched off), the `Overrides` a run reads and the `Store` it reads them from (decision 0031). |
| `guidelines/` | The default guidelines: `general.md`, `owasp.md` (the OWASP Top 10) and one file per stack. See [its README](guidelines/README.md). |
| `run_prompts.rs` | Loads the run's instructions: every model tool's files plus the default guidelines, from one folder; `load_with` puts the stored overrides in place of their files, so the instructions fingerprint follows them. |

The server's stored guidelines (the guidelines module, its page and API) reach a run through `guidelines::Store`, which the shell puts in the pipeline's `Config`: the run reads it once when it starts. This layer knows no database and no module. The CLI has no database: it always uses the files here (or a `--prompts-dir` copy).
