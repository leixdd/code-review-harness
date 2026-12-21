# Decisions

One record per decision, in [MADR](https://adr.github.io/madr/) format. A decision that changes gets a new record; the old one is marked superseded, not deleted. New records start from [template.md](template.md).

"Decided by" says who made the call. Records marked Implementer were choices made while building; the owner confirmed all of them on 2026-12-21.

| No. | Decision | Decided by |
|---|---|---|
| [0001](0001-record-decisions-with-madr.md) | Record architecture decisions with MADR | Owner |
| [0002](0002-a-new-harness-with-the-same-layering.md) | Build a new harness with the marketing harness's layering | Owner |
| [0003](0003-rust-and-the-same-stack.md) | Use Rust and the same stack as the marketing harness | Owner |
| [0004](0004-layers-tools-and-modules-enforced-by-a-check.md) | Folder-based layers, reusable tools and sealed modules, enforced by a check | Owner |
| [0005](0005-novita-through-an-openai-compatible-api.md) | Call the model through an OpenAI-compatible API, Novita by default | Owner |
| [0006](0006-guidelines-request-then-repository-then-defaults.md) | Review guidelines: the request's, then the repository's, then defaults per stack | Owner |
| [0007](0007-a-second-look-that-only-labels.md) | Check each finding a second time, and only label it | Implementer, confirmed by the owner |
| [0008](0008-the-diff-is-untrusted-and-secrets-are-redacted.md) | Treat the diff as untrusted data and redact secrets before any model call | Implementer, confirmed by the owner |
| [0009](0009-a-review-never-reads-as-clean-unless-complete.md) | A review never reads as clean unless it was complete | Implementer, confirmed by the owner |
| [0010](0010-instructions-as-markdown-files-with-their-owner.md) | Keep what the models are told in Markdown files next to their owner | Implementer, confirmed by the owner |
| [0011](0011-agent-roles-for-development.md) | Agent roles: an orchestrator, a developer and a tester | Owner |
| [0012](0012-commits-as-the-owner.md) | Make commits as the owner's GitHub account | Owner |
| [0013](0013-reviews-queued-in-postgres.md) | Queue reviews in Postgres and run them on workers | Implementer, confirmed by the owner |

## Not decided yet

Raised while building, with no decision recorded:

- Connecting a repository by URL, listing its pull requests, reviewing one with a button and posting the review back as comments.
- A page for editing each stack's review guidelines.
- Using a decision model to choose a repository's default review standards.
- Bringing the page's styles in line with the marketing harness's design tokens and Tailwind build, and adding Japanese.
