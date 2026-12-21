# Backlog

What could be added to the harness, planned ahead. Nothing here is built or decided: it was proposed by the orchestrator on 2026-12-21 for the owner to reorder, change or drop. When an item is picked up, it gets a decision record in `docs/decisions/` if it changes the architecture or behaviour, and it leaves this file when it ships.

**Built, so not in this list:** connecting a GitHub repository, listing its pull requests, manual and automatic review, posting the review with a toggle and a preview-and-edit step, the `gh` login, the API-only server mode, the queue's limit on reviews running at once, and real-time updates over a WebSocket (B-32, issue #34: the server publishes what its jobs do and the page updates without a refresh; decision 0021).

**Tracked as issues:** every item is an issue in this repository, numbered #3 to #34, labelled `backlog` with a priority (`P1` to `P5`, `parked`), a size and a kind. Status lives there; this file is the written plan.

Each item says where it would live, so the layering stays as it is: a new job is a new tool in `src/tools/`, a new feature a new module in `src/modules/`.

Size: **S** about a day, **M** a few days, **L** a week or more.

## 0. Asked for by the owner: first after the pull request work

Raised by the owner on 2026-12-21. These three go together: the decision model makes the checks cheap, and the security checks are what it is first used for.

| ID | Item | Why | Where | Size |
|---|---|---|---|---|
| B-28 | **Use the decision model wherever the question is a choice, a yes/no or a score.** Add a `Classifier` beside `ChatModel` (Novita's decision endpoint, model `autotrust/jev-27b-vl`, as the marketing harness uses it: it returns a probability per option and no text). First uses: the second look at a finding (yes/no: "is this a real problem in the code shown?", with its reasoning only when it is unsure), the OWASP category of a finding (a choice), a cheap first pass over each part of the diff against a checklist of problem kinds (yes/no per kind), so that only the parts it flags go to the generative reviewer, and the stack of a repository the file names do not explain (a choice). The generative model stays only where text must be written: finding the problems and wording the comments. | The owner's direction: lean on the decision model, not on pure generation, because it is much cheaper. On the marketing harness's measured price ($0.03 per million input tokens, input only) a check of about 650 tokens costs about $0.00002, against about $0.0006 for the same check with the chat model today: roughly thirty times less. It also gives a probability, so "unsure" becomes a measured band, not a word the model chose. | `platform/provider` (`Classifier`, the decision record), `check_finding` (asks the classifier), new tools as below | M |
| B-29 | **Known vulnerabilities (CVE) in dependencies.** When a change touches a manifest or lock file, look each added or changed dependency up in vulnerability sources and report the ones with known CVEs: the identifier, the severity, the fixed version. The sources are a configuration with a default list: OSV.dev (which gathers the GitHub Advisory Database, RustSec, PyPA and npm advisories), the GitHub Advisory Database, NVD, and CISA's list of vulnerabilities known to be exploited (which raises the severity). A team can switch sources on or off and add its own. | Lock files are skipped by the reviewer today, so a pull request that adds a vulnerable package passes without a word. The lookup is exact and needs no model. | new tool `scan_dependencies` (reads the lock files the reviewer skips; one adapter per source behind a trait in `shared/`); a `vulnerability_sources` setting with the default list, in a configuration page | M |
| B-30 | **OWASP checks.** Add the OWASP Top 10 as a default guidelines file every review gets, and tag each security finding with its OWASP category and its CWE number, so the report and the posted review group security findings by category. | The default guidelines mention security in general terms only. Naming the categories makes the reviewer look for each of them and makes the result readable as a security review. | `src/config/guidelines/owasp.md`; new tool `classify_finding` (the decision model picks the category: a choice among ten); `report` and `post_review` group by it | S |

Before B-28 changes how findings are labelled, its thresholds need the evaluation set (B-01): where "confirmed" ends and "rejected" begins is chosen on labelled cases, as the marketing harness did for its checks.

The decision model does not replace the reviewer. It only chooses among options it is given, so it can answer "is there an injection risk here?" and cannot find a problem nobody asked about, such as a logic error. Using it as a first pass risks missing what is not on the checklist; the evaluation set measures that before the first pass becomes the default.

## 1. Next: make the reviews better and cheaper to trust

These raise the quality of what is posted. They come first because a reviewer that is wrong or noisy gets ignored, whatever else it can do.

| ID | Item | Why | Where | Size |
|---|---|---|---|---|
| B-01 | **Evaluation set**: a folder of small changes with known bugs and known-good changes, and a script that runs the reviewer over them and scores what it caught, missed and invented. | Today one sample run is all the evidence there is. Every prompt, model or guideline change needs a number to compare against. | `devtools/eval/` plus a `reviewer --eval` path through the pipeline | M |
| B-02 | **A simple index of the repository, for context beyond the diff.** When a repository is connected, index its symbols: for each function, type and exported name, the file and lines where it is defined and where it is used. Keep it current by re-indexing only the files a merge changed. For each batch of a review, look up the symbols the changed lines define or call and give the reviewer their definitions and their callers, within a size budget. No embeddings and no knowledge graph to start with: names and references only, found with a parser per language (tree-sitter) or, as a first version, with plain text search. Semantic search over the code (as editors such as Cursor do) is a later step, added only if the evaluation set shows the simple index is not enough. | Asked for by the owner on 2026-12-21: reviewing only the diff loses context, so the reviewer guesses about code it cannot see. This is the main source of false positives and "unsure" checks. It can also make reviews faster and cheaper: with the definition in front of it, the reviewer does not need to hedge, and the decision model's first pass (B-28) can rule files out with more confidence. To be tested, not assumed: the same changes reviewed with and without the index, on the evaluation set (B-01). | new tool `index_repository` (builds and updates the index; a table owned by `code_reviewer`), new tool `read_context` (looks symbols up for a batch); `review_changes` and `check_finding` take the context as a value | M |
| B-03 | **Review new commits on a pull request**: when a reviewed pull request gets new commits, review only what changed since, and do not repeat findings already posted. | Auto review covers a pull request once. Real pull requests change after the first review. | `code_reviewer` poller and model; new tool `match_findings` (same finding across two reviews) | M |
| B-04 | **A model per tool**: let each model tool name its own model and provider (B-28 already moves the check to the decision model). | The reviewer and any other generative step could then use different models: a stronger one for finding problems, a cheaper one for summaries. | `platform/provider` (a model per tool in the config), `pipeline` | S |
| B-31 | **Claude Code in headless mode as another model option.** A second `ChatModel` implementation that runs the Claude Code CLI as a program on the backend's machine (`claude -p` with JSON output), using the login already there, the same idea as the `gh` login. Chosen per run or per tool beside Novita. | Asked for by the owner on 2026-12-21, for their own use: reviews could then run on an existing Claude subscription with no separate API key. Things to settle when it is built: subscription usage limits can throttle automatic reviews when many pull requests arrive; the CLI reports cost differently, so the usage record needs a mapping; it is meant for the owner's own machine and login, not for a server shared with others. **The page must show the usage** when this option is on (asked for by the owner): what each review used through the subscription, and how much of the subscription's current limits is used and when they reset, so the owner sees it before automatic reviews run into a limit. Per-call tokens come back in the CLI's JSON output; how to read the subscription's limit figures is to be found out when this is built (the owner has seen them shown in Omarchy's interface, so a way exists). | `platform/provider` (a new `ChatModel`; nothing else changes, as every call already goes through that trait); builds on B-04 | S |
| B-05 | **Prompt-injection tests**: changes whose comments and strings try to steer the reviewer, run as part of the evaluation set. | The defence (a marked block and an instruction) has never been attacked on purpose. | `devtools/eval/` cases | S |
| B-06 | **Large pull requests**: a cost ceiling per review, the riskiest files first, and a clear "reviewed 40 of 120 files" when the ceiling is reached. | A very large pull request would be reviewed in full, at whatever it costs. | `split_diff` (ordering), `pipeline` (ceiling), `estimate` | M |

## 2. Then: configuration and control

| ID | Item | Why | Where | Size |
|---|---|---|---|---|
| B-07 | **Guidelines page**: edit the default guidelines per stack, and each repository's own override, in the page. | Guidelines are files today; changing them needs access to the server. Raised by the owner. | new module `guidelines` (table of overrides, API, page); `config/guidelines` reads overrides handed over by the shell | M |
| B-08 | **Costs and budget**: what each review, repository and month cost; a monthly budget that warns. | Auto review spends money without anyone pressing a button. The marketing harness has this module already. | new module `costs` (reads review sums through a function the shell hands over) | M |
| B-09 | **Review rules per repository**: which branches to review, paths to ignore, skip drafts and bot authors, a minimum severity to post. | One switch per repository is too coarse once several repositories are connected. | `code_reviewer` (repository settings), `split_diff` (ignore paths as a value) | S |
| B-10 | **More stacks**: Go, Java/Kotlin, PHP/Laravel, Vue, Flutter, SQL migrations; a model-assisted detector for repositories the file names do not explain. | Five stacks today, found from manifests and file names only. | `detect_stack`, `src/config/guidelines/`; optional model tool `classify_stack` | S each |
| B-11 | **Sign-in and roles**: who may connect repositories, post reviews and change settings; an audit log of what was posted and by whom. | The server has no sign-in and is for local use. Needed before it is deployed where others can reach it. | new module `accounts`; a guard in `server/http` | L |
| B-12 | **Secrets store**: keep the model key and the GitHub token in a secrets manager instead of environment variables. | Raised by the owner as a later step. | `platform` (a `Secrets` trait), server startup | M |

## 3. Later: more that a reviewer can do

| ID | Item | Why | Where | Size |
|---|---|---|---|---|
| B-13 | **One-click fixes**: post a fix as a GitHub suggestion when it is an exact replacement of the lines it comments on. | A suggestion the author can apply with one click gets used; prose often does not. | `review_changes` (ask for exact replacements), `post_review` | M |
| B-14 | **Answer replies**: when a developer replies to a review comment, answer, or withdraw the finding. | A review is a conversation. Today the harness posts and never reads the thread. | new tool `reply_comment`; `code_reviewer` poller | M |
| B-15 | **Learn from dismissals**: remember what a team rejected ("we do not flag this here") and stop raising it. | Repeating a finding a team already turned down is the fastest way to be muted. | new module `learnings`, feeding the guidelines of that repository | M |
| B-16 | **Change summary**: a short walkthrough of what a pull request does, file by file, for its description. | Helps the human reviewers too, and is cheap next to the review. | new tool `summarise_change` | S |
| B-17 | **Merge check**: set a GitHub status on the commit, failing above a severity the repository chooses. | Lets a team block a merge on critical findings. Off by default: the harness only comments today. | new tool `set_status`; repository settings | S |
| B-18 | **Linters and tests as evidence**: feed the output of the project's own checks to the reviewer. | Confirms findings with something other than a model. Needs a sandbox: running a repository's code is a risk the harness does not take today. | new tool `run_checks`, sandboxed | L |
| B-19 | **Webhooks**: review as soon as a pull request opens, where the server has a public address. | Polling waits up to a minute and uses API calls. Polling stays for local servers. | `code_reviewer` (a webhook route with signature check) | S |
| B-20 | **Notifications**: tell a channel (Slack, LINE, email) when a review finds something critical or fails. | People are not watching the page. | new module `notifications` | M |
| B-21 | **Insights**: findings by severity and repository over time, how many were confirmed, fixed or dismissed. | Shows whether the reviewer is useful and where code quality is moving. | new module `insights` | M |

## 4. Platform and reach

| ID | Item | Why | Where | Size |
|---|---|---|---|---|
| B-22 | **Other git hosts**: GitLab and Bitbucket. | The host is already behind one trait. | `shared/github` generalised to a host per repository | M each |
| B-23 | **A desktop front end**: the same API, another UI. | The backend is independent of its front ends by decision. | `src/modules/<module>/ui/desktop/` | L |
| B-24 | **Japanese for the page**, and the marketing harness's design tokens and stylesheet build. | The marketing harness has both; this page is English with hand-written styles. | `web/`, each module's `ui/web/locales/` | M |
| B-25 | **More than one server process**: several workers on several machines, retries with back-off, GitHub rate-limit handling, cancelling a running review. | The server assumes one process per database. | `code_reviewer` worker and poller | M |
| B-26 | **A shared platform crate** for this harness and the marketing harness. | The model trait, prompt engine and usage code are duplicated; a fix in one must be made in the other. | a separate repository both depend on | M |
| B-27 | **Review outside pull requests**: a pre-push hook or editor command that reviews local changes. | The CLI already reviews a working tree; this makes it part of a developer's flow. | `devtools/` or a small wrapper around the CLI | S |

## Suggested order

1. **B-01** together with **B-28**: the evaluation set gives the decision model's thresholds something to be chosen on, and every later quality change a number to compare against.
2. **B-30** and **B-29**: the security checks the owner asked for, the first on top of the decision model, the second needing no model at all.
3. **B-02** and **B-03**: the simple repository index for context beyond the diff, and new commits on a reviewed pull request.
4. **B-08** and **B-07**: control over cost and over the rules, once reviews run by themselves.
5. **B-11** stays in the backlog while this is a prototype; it comes before any deployment that others can reach.
6. The rest as the team feels the need.
