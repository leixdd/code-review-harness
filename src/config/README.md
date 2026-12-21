# config: the run's configuration (layer 2, open)

Built on the tools: it may use them, and they may not use it. The pipeline hands each tool the values it needs from here.

| File | What |
|---|---|
| `guidelines.rs` | Decides which review guidelines a run uses. The first that exists wins: the request's, the repository's `.reviewer/guidelines.md` (read from the base revision), then the defaults for the stacks detected. Returns the text and a `GuidelinesUsed` record with a notice when the defaults apply. |
| `guidelines/` | The default guidelines: `general.md`, `owasp.md` (the OWASP Top 10) and one file per stack. See [its README](guidelines/README.md). |
| `run_prompts.rs` | Loads the run's instructions: every model tool's files plus the default guidelines, from one folder. |
