# src: the code, one folder per layer

The folders are the layers, lowest first. A folder may use the ones above it in this table, never the ones below.

| Layer | Folder | What it holds | README |
|---|---|---|---|
| 0 | `platform/` | The model trait, the prompt engine, usage and cost. Knows nothing about code review. | [platform](platform/README.md) |
| 1 | `shared/` | Plain data every layer uses, and running git. | [shared](shared/README.md) |
| 2 | `tools/` | One job each, reusable, never importing each other. | [tools](tools/README.md) |
| 2 | `config/` | The review guidelines and the run's instructions, built on the tools. | [config](config/README.md) |
| 3 | `pipeline.rs`, `pipeline/` | One review: the tools put together in order; the evaluation set run through it. | below |
| 4-6 | `server/` | The shell: what modules stand on, switching them on, the router, migrations, pages. | [server](server/README.md) |
| 5 | `modules/` | The features people use, one folder each. | [modules](modules/README.md) |

Also here: `lib.rs` (the crate), `main.rs` (the `reviewer` CLI) and `bin/server.rs` (`reviewer-server`).

## pipeline.rs

The only place that knows the order of the tools. `run` does a whole review of a `Source` (a checkout, a pasted diff, or a GitHub pull request); `estimate` and `show_prompt` do the first two stages and stop without calling a model; `run_with` takes the model, `run_with_host` the model and the git host, `run_with_sources` also the sources of known vulnerabilities, and `run_with_files` also the files the context beyond the diff is read from, as arguments so tests can use fakes (`estimate_with_context` also says what context it counted). `draft` and `post` (`post_with` with a host) put a finished pull request review into words and post it; `run` never posts.

1. **Fetching:** `fetch_diff`, the pasted text, or `fetch_pull_request` (for a follow-up, `Source::Pull { since }`: the commits since an earlier head when the head descends from it, else the whole pull request with the reason).
2. **Splitting:** `split_diff::parse`, `scan_secrets`, `scan_dependencies::extract`, `detect_stack`, `config::guidelines::resolve`, `split_diff::plan`. Then, before reviewing, in the stage `dependencies` (reported only when it runs), `scan_dependencies::scan` looks the packages the change adds up in the sources of known vulnerabilities (no model; its time is `usage.stages["dependencies"]`; a source not reached lists the dependency file as not checked).
   Then, when `Config.context` is on and the review has files to read (`Source::Repo`: a `Checkout` at the head, or its working tree; `Source::Pull`: a `HostTree` at the pull request's head commit; `Source::Diff` with a `folder`: a `Folder`, for the evaluation set), in the stage `indexing` (reported only when it runs, timed in `usage.stages["indexing"]`): `index_repository::index` (a local checkout's symbols in memory, else in `Config.context.cache`, the server's table), then for each batch `read_context::context`, redacted with `scan_secrets::redact_lines`. A failure to index never fails the review: it goes on without context and `Review.context` says why (decision 0027).
3. **Reviewing:** `review_changes` per batch, three at a time, each with its batch's context.
4. **Checking:** `check_finding` per finding, four at a time, each with its own context (`read_context::for_finding`, redacted) when there is an index.
   Then, in the stage `learnings` (reported only when a question is asked), `match_learnings::compare_all` compares a pull request's new findings with what its repository dismissed (`Config.learnings`, a `shared::learnings::Store`); `post_review::hold_back` keeps the matches from posting, with those below the rules' minimum severity; none is removed (decisions 0034 and 0035).
   Beside stages 3 and 4, when a summary of the change is asked for (`Config.summary`, or the repository's rules), `pipeline/summary.rs` makes its one call on a thread of its own; what is left of it is waited for before reporting, at most 20 s, in the stage `summary` (decision 0038).
5. **Reporting:** the `Review` is put together with its status: `incomplete` when anything that should have been looked at was not (a batch, a source of known vulnerabilities), even if no batch was sent. For a follow-up, `pipeline/follow_up.rs` matches its findings against the earlier ones (`match_findings`, with the parsed diff between the two heads) into `Review.follow_up` (decision 0029).

It returns `RunResult { review, usage, prompts, pull }` (`review.context`: what the context beyond the diff used, or why there was none) (`pull`: the pull request and the commit reviewed, when it was one), or `RunFailure` with what was used up to the failure.

The rules and how they are checked: [docs/architecture.md](../docs/architecture.md).

## pipeline/jobs.rs

A model choice per job (decision 0032). `Job` (`review`, `check`, `summary`, `reply`; `Job::ALL`: a later job is one more entry), `JobChoice` (one layer's provider, model, effort, base URL), `Globals` (the older variables, each unset unless given), `JobSettings` (the layers: each job's own flags and variables, the globals, the server's stored setting, and the keys, `KeySources`). `resolve` gives each job's `JobModel`: the provider (`auto` and `chat` resolved for the check), model, effort, base URL, each with where it came from (`env`, `saved`, `default`), the key chosen knowing where it is sent (`key_for`: each key only to the host and port it was given for), and the sentence when it cannot run. `check_saved` checks a choice to store as a run would use it; `fixed` / `fixed_for` say which values the environment sets. `pipeline::apply_jobs` puts the resolved jobs into `Config` (the review into the fields the run already reads, the check into `classifier` or a chat model of its own, `Models.check_chat`), and the run records them in `usage.jobs`.

## pipeline/summary.rs

The summary of the change (decision 0038). `Input::new` has `summarize_changes::choose` pick, from the files as `scan_secrets` redacted them, what one request shows; `Running::start` asks beside the review, or settles it at once when there is nothing to show, the new commits are trivial (`TRIVIAL_LINES`) or its model cannot be used; `finish` waits for at most the time given (`WAIT`, 20 s, for a finished review; none for one that failed), then gives the call up, counts what is known and gives the `ChangeSummary`. An error is a summary that says there is none, never the review's. `summary_cases.rs` (tests only) runs the cases of `devtools/eval/summaries`.

## pipeline/reply.rs

A reply to a posted finding (decision 0043). `about` takes the finding, the file at the pull request's current head (redacted by `scan_secrets`, 40 lines each side) and the thread (redacted); `answer` makes `answer_reply`'s call on the `reply` job's model and, for a withdrawal and with the check job on, its second look; the code, not the model, says what may never be withdrawn (critical, `scan_secrets`, `scan_dependencies`). It writes the words posted: inert as `post_review` makes them, cut to length, with a line saying a program answered and a mark holding the row's id. `reply_cases.rs` holds its evaluation cases to code.

## pipeline/follow_up.rs

A follow-up review of a pull request (decision 0029). `Pending::new` when the pull request is fetched with an earlier head (`Source::Pull { since: Some(Since { head, earlier }) }`), `keep` once the diff is parsed (the diff between the heads, not kept when the whole pull request was reviewed), `finish` when the review is put together: `match_findings` gives which findings were reported before, which earlier lines the new commits changed, and where each earlier finding is now; the earlier findings not found again whose lines were left as they were are carried for the next follow-up (none after a whole review). The result is `Review.follow_up` (`FollowUp`).

## pipeline/evaluate.rs

The evaluation set (`devtools/eval/`, decision 0022). `evaluate` loads the cases (`load_cases`: each folder's `change.diff` and `expect.json`, an error naming a bad case), reviews each as a `Source::Diff` (with its `repo/` folder, when it has one, so context applies) through `run_with` (the same path as a real review, checks on), at most three cases at once, watches every request for a case's `never_sent` text, and scores each review with the `score_review` tool. It returns an `EvalReport` (each case's score, findings, tokens, cost and time, and the totals). `evaluate_with` takes the model, for tests. `rescore` scores a stored run's findings again with the current `expect.json`, calling no model. Both put the run's calibration points in the report (`EvalReport.points`: each finding the decision model checked, with its chance and its label, from `score_review::points`) and the decision model's name; `points_of` gives a stored run's points, scoring an older run again to make them.

## pipeline/record.rs

One review's record (`ReviewRecord`, decision 0028): what a finished or failed review already knows, in one plain shape, for adding reviews up: the times (waited, ran, per stage), the source and repository, the provider, chat and decision models, the instructions' fingerprint, the guidelines and stacks, the cost the caller worked out, the requests (with a reply, none, out of tokens, unusable, asked again; chat and decision), proposals dropped, parts not reviewed, the second look's counts and lines, the severities, and each finding's id, severity, tool, verdict and chance; the head reviewed, when it was posted, and for a follow-up its relation to the earlier findings by ids (`FollowUpRecord`: the review it follows, whether it was whole, found again, lines changed, carried; decision 0033). Where a posted review's line comments are (`PostedComments`: the host's review id from the posted address, each comment's finding, path and line from the draft) is kept for reading reactions and never serialized. No model text: no title, comment or reason. `record(row, review, usage, prompts)` builds it; the code reviewer calls it on its rows, and the shell hands the records to the insights module.
