# Decisions

One record per decision, in [MADR](https://adr.github.io/madr/) format. A decision that changes gets a new record; the old one is marked superseded, not deleted. New records start from [template.md](template.md).

"Decided by" says who made the call. Records marked Implementer were choices made while building; the owner confirmed 0007-0013 on 2026-12-21. 0014-0018 record the owner's decisions of 2026-12-21 and the implementer's choices around them; the implementer's parts are not yet reviewed by the owner.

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
| [0014](0014-github-access-with-a-token-from-the-environment-or-gh.md) | GitHub access with a token, taken from the environment or the machine's `gh` login | Owner (reuse the `gh` login); written up by the implementer, not yet reviewed |
| [0015](0015-auto-review-by-polling-new-pull-requests-once.md) | Auto review by polling, for pull requests opened after it is switched on, once each | Implementer, not yet reviewed by the owner |
| [0016](0016-post-one-review-that-only-comments.md) | Post one GitHub review that only comments, with inline comments on findings and mentions neutralised; posting is a per-repository toggle with a preview-and-edit step | Owner (the toggle and the preview); the form by the implementer, not yet reviewed |
| [0017](0017-the-backend-is-a-rest-api-independent-of-its-front-ends.md) | The backend is a REST API independent of its front ends | Owner |
| [0018](0018-a-queue-with-a-configurable-limit-on-reviews-running-at-once.md) | A queue with a configurable limit on reviews running at once | Owner (3 by default, set in the page); enforcement by the implementer, not yet reviewed |
| [0019](0019-changes-are-reviewed-by-the-harness-itself.md) | Changes to the harness are reviewed by the harness itself | Owner |
| [0020](0020-command-line-coding-agents-in-headless-mode-as-model-providers.md) | Command-line coding agents (Claude Code, OpenCode) in headless mode as model providers | Owner (the providers); how they are run (stdin, empty folder, no tools, honest cost) by the implementer, not yet reviewed |
| [0021](0021-real-time-updates-over-a-websocket-as-notifications-on-an-in-process-bus.md) | Real-time updates over a WebSocket, as notifications on an in-process bus | Owner (real time over a WebSocket, top priority); notification payloads with a REST refetch, the in-process bus and polling as the fallback by the implementer, not yet reviewed |
| [0022](0022-an-evaluation-set-scored-by-line-and-keyword-run-through-the-real-pipeline.md) | An evaluation set scored by line and keyword, run through the real pipeline | Owner (measurable accuracy, dogfooding); cases as diffs, matching by file, line range and keyword, and no pass/fail threshold yet by the implementer, not yet reviewed |
| [0023](0023-the-decision-model-for-the-second-look-at-a-finding.md) | The decision model (JEV) for the second look at a finding, also under Claude Code; the chat model as a fallback | Owner (the decision model, also under Claude Code); the provisional 70/30 lines, reasoning only when unsure and the chat fallback by the implementer, not yet reviewed |
| [0024](0024-owasp-top-10-as-a-default-guideline-with-findings-tagged-by-category.md) | OWASP Top 10 as a default guideline, with findings tagged by category | Owner (the default file, the tagging); tagging by the reviewer itself for now and how tags are checked by the implementer, not yet reviewed |
| [0025](0025-known-vulnerabilities-in-changed-dependencies-from-configurable-sources.md) | Known vulnerabilities in changed dependencies from configurable sources (OSV and CISA KEV by default) | Owner (the check, the sources with a default list); diff-only package extraction and an unreachable source making the review incomplete by the implementer, not yet reviewed |
| [0026](0026-the-decision-models-lines-are-a-profile-per-model-calibrated-on-the-evaluation-set.md) | The decision model's lines are a profile per model, calibrated on the evaluation set, with a page of sliders | Owner (our own lines per decision model whatever the provider; a new page with sliders); the recommendation rule, the whole-percent curve and labelling points in the page by the implementer, not yet reviewed |
| [0027](0027-a-simple-index-of-names-and-definitions-gives-the-reviewer-context-beyond-the-diff.md) | A simple index of names and definitions gives the reviewer context beyond the diff | Owner (simple indexing first, no embeddings or knowledge graph, measured with and without on the evaluation set); line rules per language, exactly-one-definition matching, the budget and the cache by content id by the implementer, not yet reviewed |
| [0028](0028-an-insights-module-adds-up-review-records-and-marks-on-findings.md) | An insights module adds up each review's record and people's marks on findings | Owner (what to see, the module); records read on demand through the shell, the record type in the pipeline layer, one mark per finding with undo, the groupings and `GET /api/metrics` in the module by the implementer, not yet reviewed |
| [0029](0029-follow-up-reviews-of-new-commits-matched-against-earlier-findings.md) | Follow-up reviews of new commits, matched against the earlier findings | Owner (review only the commits since, do not repeat findings, a per-repository switch, Review again, one review at a time, a whole review after a force-push); the matching rule, what counts as reported, "addressed?", retries and the page by the implementer, not yet reviewed |
| [0030](0030-a-costs-module-with-a-monthly-budget-that-warns-and-can-pause-automatic-review.md) | A costs module with a monthly budget that warns and can pause automatic review | Owner (what it costs split by model, logins and unknown costs apart, one budget with a threshold, the header notice and the event, warn or pause automatic review); the record's charges, which reviews count in a month, when the budget is checked, the gate failing open and the page by the implementer, not yet reviewed |
| [0031](0031-review-guidelines-edited-on-the-server-as-overrides-read-when-a-review-starts.md) | Review guidelines edited on the server, as overrides read when a review starts | Owner (a page to edit the default guidelines per stack and each repository's own); the module and its store in the run's settings, the precedence (the repository's file wins over the stored text), what a review records, the safety rules, failing on unreadable texts and the preview by the implementer, not yet reviewed |
| [0032](0032-a-model-choice-per-job-from-the-environment-the-settings-page-or-the-defaults.md) | A model choice per job (provider, model, effort, base URL) from the environment, the Settings page or the defaults; keys only from the environment, sent only where they were given for | Owner (configuration per job, on the Settings page); the layers, the stored setting, keys bound to host and port, the checks and what is recorded by the implementer, not yet reviewed |

## Not decided yet

Raised while building, with no decision recorded:

- Using a decision model to choose a repository's default review standards (the decision model is now in the harness: decision 0023).
- Bringing the page's styles in line with the marketing harness's design tokens and Tailwind build, and adding Japanese.
