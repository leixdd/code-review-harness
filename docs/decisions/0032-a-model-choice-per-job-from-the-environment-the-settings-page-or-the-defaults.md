---
status: accepted
date: 2026-12-21
decision-makers: the owner (leixdd) agreed to configuration per job (backlog B-04); how it is built was decided by the implementer, not yet reviewed by the owner
---

# A model choice per job, from the environment, the Settings page or the defaults

## Context and Problem Statement

One provider and one model covered every model call, with two exceptions fixed in code: under Claude Code the review ran on Opus at medium effort (`REVIEWER_CLI_EFFORT`), and the second look used the decision model whenever its key was set (`REVIEWER_CHECK_WITH=auto|decision|chat`). The owner agreed on 2026-12-21 (backlog B-04) that each model job should name its own provider, model and thinking effort, so that such choices are configuration, and so the evaluation set can compare combinations (Sonnet or Opus for the review, the decision model or Haiku for the check).

## Considered Options

- Keep one provider and model, with exceptions in code
- A choice per job from the environment and flags only
- A choice per job in layers: each job's own flag or variable, the old global ones, a setting stored on the server and edited on the Settings page, the defaults

## Decision Outcome

Chosen option: **a choice per job in layers** (the owner agreed to configuration per job and to the Settings page; everything below is **decided by the implementer, not yet reviewed by the owner**).

- **Jobs.** `review` (`review_changes`, a chat model) and `check` (`check_finding`). Each has a provider (`api`, an OpenAI-compatible API at a base URL; `claude-cli`; `opencode-cli`; for `check` also `decision`, and the old `auto` and `chat`), a model, an effort where the provider takes one (the API's `reasoning_effort`: `minimal`, `low`, `medium`, `high`, `default`; Claude Code's `--effort`: `low` to `max`, `default`; none for OpenCode and the decision model) and, for `api` and `decision`, a base URL. They live in `pipeline/jobs.rs` (`Job`, `JobChoice`, `JobSettings::resolve`); `pipeline::apply_jobs` puts the resolved review job into the fields the run already read and the check job into `classifier` or a chat model of its own (`Models.check_chat`). A later job (a summary; B-35's self-hosted decision endpoint) is one more `Job` and its row in `Job::ALL`.
- **Precedence.** For each value: the job's own flag (`--review-model`) or variable (`REVIEWER_REVIEW_MODEL`); the old global one (`REVIEWER_PROVIDER`, `REVIEWER_MODEL`, `REVIEWER_LLM_URL`, `REVIEWER_CLI_EFFORT`, `REVIEWER_REASONING_EFFORT`, `REVIEWER_CHECK_WITH`, `REVIEWER_CLASSIFIER_URL`, `REVIEWER_CLASSIFIER_MODEL`) only where it applied before (`REVIEWER_MODEL` only for the provider `REVIEWER_PROVIDER` names; the API's effort and URL only for `api`); the server's stored setting; the default. The defaults are what they were (pinned by tests): Novita's `deepseek/deepseek-v4.1-flash` at `low` for the review on `api`; `opus` at `medium` under `claude-cli`; the check `auto`. One exception to "environment over stored": the old chat globals were the review's, so for the check on a chat model of its own they come after its stored choice (a fallback), not before. A stored value applies only with the provider it was stored with.
- **Stored setting.** `settings.job_models` (code reviewer migration 1007), a JSON object keyed by job, edited on the Settings page ("Models per job") and `PUT /api/settings {job_models}`; read when each review starts, so a change applies to reviews started afterwards and a running review keeps what it started with. A value the environment fixes is shown disabled with the variable to change, and refused when saved.
- **Keys never in settings.** Keys come only from the environment. Each key is bound to the place (host and port) it was given for: the job's own `REVIEWER_<JOB>_API_KEY` to the job's base URL in the environment (else `REVIEWER_LLM_URL`'s); `REVIEWER_API_KEY` and `NOVITA_API_KEY` to `REVIEWER_LLM_URL`'s as before; `NOVITA_API_KEY` also to `api.novita.ai`; `REVIEWER_CLASSIFIER_KEY` to the decision endpoint the environment names (as before, `KeySources::classifier_key`, which is used unchanged there). A base URL that is not where any key was given for gets no key, and the job fails with the sentence naming the variables to set (`REVIEWER_CHECK_BASE_URL=... and REVIEWER_CHECK_API_KEY`). So a base URL saved on the page can only use a key the environment gives for that place: the page can never send a key somewhere new.
- **Base URLs** given per job or stored are checked: `https`, or `http` only to `127.0.0.1`, `localhost` or `[::1]`; no user name or password, no query. The Settings page says that a changed base URL receives the redacted diff and the findings. `REVIEWER_LLM_URL` and `REVIEWER_CLASSIFIER_URL` are taken as before, unchecked.
- **Validation with sentences**: an unknown provider, the decision model for the review, an effort the provider does not take, a base URL for a provider that has none, a command-line agent not installed (checked on the PATH when saving; a review still says "not found" when it runs, as before), a missing key. At startup the CLI refuses all of these; the server refuses a value from its environment it cannot use, and a missing key for a default value is a warning (reviews that need it fail with the sentence until a key is set or another model is saved). On the server, a stored choice that cannot be read fails the review with a sentence rather than run it on models it was not set to use.
- **Recorded.** Each review's usage gains `jobs` (per job: provider, model, effort, base URL, what was asked, and where each value came from: `env`, `saved`, `default`), serde-defaulted; a check on a chat model of its own is priced as its own provider (`tool_prices`, `other_billed_usd`), so a review on a login with a check on the API bills only that. The review page, the report and the CLI say "Models: review: … (all default); check: … (provider: environment, …)". The record for Insights carries the combination in one line, and its "model" group uses it, so two combinations (efforts and addresses included) never read as one. `reviewer --eval` takes the same flags and writes the combination to `eval.json` (`models`) and `eval.md`.

### Consequences

- Good: the owner's fixed choices (Opus at medium effort, the decision model for the check) are now defaults anyone can change per job, from the environment or the page, with every existing variable and flag behaving as before.
- Good: a key cannot follow a base URL changed on the page to another host; each refusal is a sentence that names what to set.
- Bad: a stored base URL on a new host cannot be given a key from the page; the operator sets the job's base URL and key in the server's environment, which then also fixes the URL. This is the price of keys never leaving the environment.
- Bad: one behaviour changed at the server's startup: with no key and nothing set in the environment, the server now starts and warns (so a stored Claude Code choice can be used without an API key), where before it refused to start.
- Bad: more settings in more places; the Settings page and the startup line ("Models per job: …") say what is in force and why.

## More Information

Backlog B-04. Tested with fakes (the resolution, every refusal, the keys by place, a run with a check on a chat model of its own) and end to end against stand-ins on a scratch database: two OpenAI-compatible stand-ins on two ports (each key only to its own), a stand-in decision endpoint and a stand-in `claude` on the PATH; no paid call. Not yet run with real models. Follow-ups: a summary job; a self-hosted decision endpoint as a job's provider (B-35); comparing combinations on the evaluation set with real models.
