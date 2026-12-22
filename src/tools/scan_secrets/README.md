# scan_secrets: redact secrets, and report the added ones

**Its one job:** Replace what looks like a credential on any line before anything else sees the diff, and report the ones on added lines.

| | |
|---|---|
| Category | code |
| In | The parsed files (changed in place). |
| Out | Findings of severity `critical` that never repeat the value, tagged OWASP `A07:2025` (Authentication Failures, which maps CWE-798) and `CWE-798` (hard-coded credentials); the value in the diff becomes `[REDACTED]`. |
| Model | None. Costs nothing. |
| Used by | `src/pipeline.rs` |

## How it works

- Looks for private key blocks, known token shapes (AWS, GitHub, Slack, Stripe, Google, `sk-` keys) and a password or secret name assigned a quoted literal of 12 characters or more. A plain page selector (`#sign-in-name`: `#` or `.`, then only letters and hyphens) is not taken for one.
- Obvious placeholders are left alone (`changeme`, `<your key>`, `process.env...`).
- Every line is redacted, removed and unchanged ones and hunk headers too, since a model is sent those as well; only added lines are reported. A private key is redacted from its BEGIN to its END line, from either end when the hunk shows only one, and reported once.
- It runs on every non-binary file, including the ones that will not be sent, and before any model call.

## Files

| File | What |
|---|---|
| `mod.rs` | The tool's job, its `CATEGORY` and `NAME`, and what it exports. |
| `scan.rs` | `scan_and_redact`, `redact_lines` (the same redaction over plain lines: the context beyond the diff), the patterns, `SOURCE`. Each line is searched again only after its last replacement, so a pattern can never loop on `[REDACTED]`. |

## Limits

- A pattern check: it misses secrets that look like ordinary text, and flags test values that look like secrets.
- A hunk from the middle of a private key, with neither its BEGIN nor its END line, is not recognised.

Like every tool, it uses only the platform (`src/platform/`) and the shared pieces (`src/shared/`), and imports no other tool. See [the tool map](../../../docs/tools.md).
