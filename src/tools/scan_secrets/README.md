# scan_secrets: find and redact secrets in added lines

**Its one job:** Report what looks like a credential on an added line, and replace its value before anything else sees the diff.

| | |
|---|---|
| Category | code |
| In | The parsed files (changed in place). |
| Out | Findings of severity `critical` that never repeat the value, tagged OWASP `A07:2025` (Authentication Failures, which maps CWE-798) and `CWE-798` (hard-coded credentials); the value in the diff becomes `[REDACTED]`. |
| Model | None. Costs nothing. |
| Used by | `src/pipeline.rs` |

## How it works

- Looks for private key blocks, known token shapes (AWS, GitHub, Slack, Stripe, Google, `sk-` keys) and a password or secret name assigned a quoted literal of 12 characters or more.
- Obvious placeholders are left alone (`changeme`, `<your key>`, `process.env...`).
- It runs on every non-binary file, including the ones that will not be sent, and before any model call.

## Files

| File | What |
|---|---|
| `mod.rs` | The tool's job, its `CATEGORY` and `NAME`, and what it exports. |
| `scan.rs` | `scan_and_redact`, `redact_lines` (the same redaction over plain lines: the context beyond the diff), the patterns, `SOURCE`. Each line is searched again only after its last replacement, so a pattern can never loop on `[REDACTED]`. |

## Limits

- A pattern check: it misses secrets that look like ordinary text, and flags test values that look like secrets.
- Only added lines are scanned; a secret on an unchanged context line is still sent.

Like every tool, it uses only the platform (`src/platform/`) and the shared pieces (`src/shared/`), and imports no other tool. See [the tool map](../../../docs/tools.md).
