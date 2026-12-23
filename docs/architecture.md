# Architecture: the layers, the tools and the modules

One Rust library (`src/lib.rs`) with two binaries (`reviewer`, the CLI; `reviewer-server`). The folders are the layers: platform → shared → tools (with the configuration) → pipeline → modules → the server shell. A unit may use units of its own layer or a lower one, never a higher one, and there are no cycles. `devtools/arch/layers.txt` says which layer each unit is in; `devtools/arch/check-deps.sh` reads every import and fails, naming the edge, when a rule is broken. Run it before committing.

The layering is the same as the marketing harness (artisan), whose checker this project uses unchanged.

```text
src/
  lib.rs, main.rs (the CLI), bin/server.rs
  platform/        0  knows no code, no diff, no finding, no tool by name
    provider.rs       the ChatModel trait; the OpenAI-compatible API; Claude Code and OpenCode headless;
                      the Classifier trait (the decision model: Novita's decision endpoint)
    log.rs            the server's log: what a line may hold, both formats, never in the way of the work
    limits.rs         a subscription's limits, as Claude Code's output reports them (every field optional); whether one stops a call
    prompts.rs        the prompt engine: files with built-in fallback, comments, placeholders, fingerprint
    usage.rs          counting what calls used; prices and cost
  shared/          1  plain data and running git
    types.rs          Material, Severity, Stack, the parsed diff, Finding, Check, Review (and its headline),
                      a git host's RepoInfo, PullRequest, ReviewPost
    git.rs            git as a program: checked revisions, no shell
    github.rs         the GitHost trait and GitHub's REST API (a tree of files at a commit, a pull request's state, a review's comments with reaction counts too); the token (environment, else `gh auth token`)
    sources.rs        a repository's files: the SourceFiles trait, a checkout, a git host's tree, a folder; the skip rule
    symbols.rs        a repository's names and definitions: Symbol, Index, the SymbolCache trait (by content id)
    vulns.rs          known vulnerabilities: the VulnSource trait, OSV.dev and CISA KEV (HTTPS, no model)
  tools/           2  one job each, one folder each (docs/tools.md); closed
    mod.rs            the registry: TOOLS, MODEL_TOOLS
    fetch_diff/ split_diff/ detect_stack/ scan_secrets/ scan_dependencies/
    index_repository/ read_context/   (the context beyond the diff, no model)
    review_changes/ check_finding/   (each with instructions.rs and prompts/)
    check_fix/   (whether an exact fix may be offered with one click; no model)
    estimate/ report/ score_review/ calibrate_checks/
    list_pull_requests/ fetch_pull_request/ post_review/ match_findings/   (a git host's pull requests; follow-ups)
    summarize_changes/   (what a change does, in a few sentences; one chat call)
    answer_reply/   (a reply to a finding: answer, withdraw or nothing; one chat call, one yes/no question)
    match_learnings/   (what the repository's team dismissed, compared by the decision model)
  config/          2  (open) the run's configuration, built on the tools
    guidelines.rs     which guidelines a review uses; guidelines/<stack>.md, the defaults
    run_prompts.rs    the run's instructions: every model tool's files and the guidelines
  pipeline.rs      3  a review: the tools in order, usage, the result; drafting and posting it to its pull request
  pipeline/evaluate.rs 3  the evaluation set (devtools/eval) run through the review, scored by score_review
  pipeline/follow_up.rs 3 a follow-up review of a pull request: its findings matched against the earlier ones (match_findings)
  pipeline/summary.rs 3   the summary of the change beside the review: what it is given, the one call (summary_cases.rs: its cases, tests only)
  pipeline/reply.rs 3     a reply to a posted finding: what is shown, what may be withdrawn, the words posted (reply_cases.rs: its cases, tests only)
  pipeline/record.rs 3    one review's record (counts, times, labels, a follow-up's ids; no model text), for adding reviews up
  pipeline/at_limit.rs 3  no further call on a login once its subscription's limit is reached, whichever job it is for
  pipeline/jobs.rs 3      a model choice per job (provider, model, effort, base URL) in layers; keys by where they are sent
  server/http.rs   4  what the modules stand on: ApiError, ApiJson
  server/module.rs 4  what a module says about itself: Module, Bridge
  server/access.rs 4  who asks and what a route needs: Role, Route, Actor, Note
  server/counters.rs 4 what was counted since the start, for the metrics: Counters
  server/events.rs 4  the in-process event bus a module publishes to: Events, Event
  modules/         5  the features, one folder each (docs/modules.md); closed and sealed
    code_reviewer/    mod.rs api.rs model.rs db.rs worker.rs poller.rs limits.rs observed.rs webhooks.rs signed.rs replies.rs withdrawals.rs notify.rs symbols.rs records.rs migrations/ ui/web/ README.md
    insights/         mod.rs api.rs model.rs outcomes.rs metrics.rs jobs.rs db.rs migrations/ ui/web/ README.md (records added up, marks on findings, what happened to findings afterwards, reactions, /api/metrics)
    costs/            mod.rs api.rs model.rs db.rs migrations/ ui/web/ README.md (what reviews cost, the monthly budget, the auto-review gate)
    guidelines/       mod.rs api.rs model.rs db.rs migrations/ ui/web/ README.md (default files' overrides, a repository's own, the preview)
    learnings/        mod.rs api.rs model.rs db.rs migrations/ ui/web/ README.md (what a repository's team dismissed)
    notifications/    mod.rs look.rs sender.rs words.rs channels/ api.rs model.rs db.rs migrations/ ui/web/ README.md (a channel told of what happened)
    accounts/         mod.rs api.rs model.rs db.rs secrets.rs cookies.rs throttle.rs command.rs migrations/ ui/web/ README.md (accounts, sessions, tokens, the audit log)
  server/          6  the shell: mod.rs (MODULES, Enabled, router, serve), guard.rs (who may, around every route), migrate.rs, pages.rs,
                      live.rs (the bus as a WebSocket at GET /api/events)
web/                  the web shell: index.html, app.css, js/shell/ (app, registry, api, dom, live, session)
```

## The rules

- No cycles; no import of a higher layer, in production code or in tests.
- Layer 2 is closed: a tool imports no other tool unless the pair is on the allow list in `layers.txt` (empty today). Plain data two tools need goes in `shared/types`.
- The configuration and the registry are in layer 2 but open: they may use the tools; a tool may not use them. The run hands each tool the values it needs.
- The platform knows no tool by name. A tool that talks to a model declares its instruction files next to its code (`instructions.rs`); the registry gives the prompt engine the list.
- Every AI call goes through `ChatModel` or `Classifier` in `platform/provider.rs`, and every call is counted. Nothing outside that file names a provider or a model.
- What a model is told lives in Markdown files with their owner, never as a string in the code. The only wording kept in code is what the code depends on (the reply formats).
- Layer 5 is closed and sealed: a module imports no other module, and is imported only through its `mod.rs`. The shell hands one module's function to another as a plain function.
- In the page the same: the shell imports no module; a module imports only the shell and itself (`devtools/arch/jsdeps.py`).
- Migrations live with their module, in its own range of versions. Never edit a committed one.
- A module publishes what its jobs do to the `Events` bus the shell hands it (`server/events`, below the modules), right after the change is written, and knows no listener. Events are notifications with small payloads (ids, counts, a stage), never a review's findings, a diff, guidelines or a token; publishing never changes what a job does. The bus is in-process: one server process per database, as today (several processes would need Postgres LISTEN/NOTIFY, backlog B-25).
- In the page, views hear the server's events only through the registry (`on`/`off`; the shell's `live.js` keeps the one WebSocket and `emit`s each event), refetch over the API when an event says something changed, and unsubscribe when left. A view asks the API on a timer only while the live connection is down.

## A review, stage by stage (`pipeline::run`)

1. **Fetching.** `fetch_diff` (a checkout), the pasted text, or `fetch_pull_request` (a pull request on GitHub: its diff and head commit, and the repository's guidelines and root `package.json` read at its base branch; for a follow-up, only the commits since an earlier head when the head descends from it, else the whole pull request with the reason, decision 0029).
2. **Splitting.** `split_diff::parse`; `scan_secrets` redacts before anything else sees the diff; `scan_dependencies::extract` reads the packages the change adds from the dependency files (lock files stay out of the model's batches); `detect_stack` and `config::guidelines::resolve_with` choose the guidelines (the request's, else the repository's `.reviewer/guidelines.md` read from the base revision, else the guidelines stored on the server for the repository, else the defaults for the stacks detected, each file replaced by its stored override, with a notice; the stored texts are read once when the run starts, from `config.guidelines`, decision 0031); `split_diff::plan` batches, leaving out the paths the repository's rules ignore (`config.rules`, read by the server when the review starts, decision 0034; the two scans have read them by then).
   Then, when the change adds a package and a source is on, the stage `dependencies` is reported and `scan_dependencies::scan` looks them up in the sources of known vulnerabilities (OSV.dev, CISA KEV; no model, `usage.stages["dependencies"]`); a source not reached lists the dependency file as not checked (decision 0025).
   Then, when the context is on (`--context`, `REVIEWER_CONTEXT`, on by default) and the review has a repository to read (a checkout at the head reviewed or its working tree, a pull request's head commit on GitHub, an evaluation case's `repo/`), the stage `indexing` is reported: `index_repository` indexes the repository's names and definitions (each file's symbols cached by content id: the server's `symbols` table, or memory), `read_context` chooses each batch's unchanged code within a budget, and `scan_secrets::redact_lines` redacts it like the diff (`usage.stages["indexing"]`; decision 0027). A failure to index never fails the review: it goes on without context and `review.context` says why.
3. **Reviewing.** `review_changes` per batch, three at a time, with its context when there is some (a marked block after the diff). A batch with no usable answer after three attempts is listed as not reviewed.
   **The summary of the change** (when `config.summary` or the repository's rules ask for one; decision 0038): from the end of the splitting on (after `split_diff::plan`), beside the dependency lookup, the indexing and everything after them, `summarize_changes` makes one call with the most changed files that fit one request. The review waits for it only before reporting, at most 20 s (stage `summary`), then gives the call up; a review that failed, or none of whose requests was answered, does not wait. It goes in `review.change_summary`, or why there is none does; it changes nothing else.
   **Exact fixes** (unless the repository's rules switch them off; decision 0042): the request also asks for the replacement of a finding's lines where one is possible. `check_fix` decides which may be offered with one click, before the second look (`pipeline/exact_fixes.rs` hands it the secret scan), and a finding that is not confirmed keeps its fix in words only. `review.exact_fixes` has what became of each.
4. **Checking.** `check_finding` per finding, four at a time, on the decision model when there is a key for it (`pipeline::checker`; decision 0023), else on the chat model (the check job's own when it has one, decision 0032), each with its own smaller context when there is an index. Labels only. The decision model's lines are `config.check_lines` when given (a flag, or the decision model's profile the server reads; decision 0026), else the instruction file's; the run records them in `usage.decision_lines`.
   **Learnings** (stage `learnings`, a pull request's review whose repository dismissed something; decision 0035): `match_learnings` asks the decision model, per finding and learning like it, whether it is the same kind. `review.learnings` records the matches. A failure matches nothing and the review says so.
5. **Reporting.** The `Review` is put together: `complete`, `incomplete` (anything that should have been looked at and was not) or `nothing_to_review`. Only `complete` with no findings means clean. A follow-up's findings are matched against the earlier ones (`match_findings`, `pipeline/follow_up.rs`): `review.follow_up` says which were already reported and which earlier lines the new commits changed; the posted draft leaves the reported ones out. `post_review::hold_back` says which findings are held back from posting, and why: the same kind as one dismissed before, or below the rules' minimum severity (`review.held_back`); they stay in the review.

`pipeline::estimate` and `pipeline::show_prompt` run stages 1-2 (the context included) and stop: no model is called.

After the run, and never inside it: `pipeline::draft` turns a finished review of a pull request into the words of one GitHub review (`post_review::draft`), and `pipeline::post` sends it (`post_review::send`): it only comments. An exact fix goes with its comment as GitHub's suggestion block; a review refused with them is sent once more without. The CLI posts with `--post`; the code reviewer posts as each repository's setting says, or when a person presses Post after previewing and editing the draft.

## The API and its front ends

The server is a REST API (`/api`, [api.md](api.md)); every behaviour is there. The page is one front end: plain files that show answers and send requests, with no logic of their own. `REVIEWER_WEB_DIR=none` serves the API alone, for a front end deployed elsewhere or a desktop app. What the background jobs do reaches every front end the same way, as events over a WebSocket (`GET /api/events`, decision 0021). A module keeps each front end in `ui/<platform>/`.

## What is trusted

Every `/api` route is behind one guard in the shell (`server/guard.rs`, decision 0036): it finds who asks (a session cookie or an API token, through the accounts module), compares their role with the one the route declares, refuses a route nobody declared, refuses writes from other sites' pages, and enters successful writes in the audit log. Handlers get only an `Actor` (a name and an id). With no account the server answers its own machine only. What the page hides from a role is a courtesy; the server decides. One route is let through without sign-in to be opened by a signature instead, GitHub's webhook (`Need::Signed`, decision 0040): its payload is believed only as to which pull request to look at, and everything else is asked of GitHub.

GitHub is reached with one token held by the server (from the environment, else the machine's `gh` login); it is sent only in a request's header and never logged or answered. A pull request's title and the repository's files are untrusted like the diff. Text posted to a pull request is neutralised: mentions are broken and `<` escaped, so nothing the model or repository wrote notifies anyone or becomes HTML; a review only ever comments. With a repository's merge check on (decision 0037) the token also sets a commit status on the reviewed head; its words are the harness's own.

The diff and everything in it is data from the repository under review, and so is the unchanged code read as context (redacted like the diff, never from a file the diff would leave out, and never read outside the repository's root): it is sent inside a marked block with an instruction that it is not instructions, findings must point at a line the diff shows, and nothing in a reply is ever executed. The repository's own guidelines are read from the base revision, so a change cannot rewrite the rules it is reviewed by. The API names a checkout only by a plain folder name inside the repos folder, and a revision is checked so it can never be read as a git option. In the page, model and repository text is only ever set as text.
