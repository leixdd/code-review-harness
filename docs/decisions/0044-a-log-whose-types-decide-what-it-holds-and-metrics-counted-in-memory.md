---
status: accepted
date: 2026-12-22
decision-makers: the brief of backlog B-33 (what a log never holds, both formats, metrics text beside the JSON, bounded labels, dismissed as an outcome of its own), implementer (the rest, not yet reviewed by the owner)
---

# A log whose types decide what a line holds, metrics counted in memory, and a dismissed finding as an outcome

## Context and Problem Statement

The server wrote sentences to standard error in many places, and an error's text can quote a model's answer, a pull request's title or a token. Nothing outside could watch the server: `GET /api/metrics` is JSON of our own. And a finding a person turned down ("Don't flag this here", decision 0035) still read as left as is, or unknown.

## Considered Options

- **The log:** the `tracing` crates, or a small module of our own.
- **Texts from elsewhere in a log line:** redacted, or not logged at all.
- **Metrics:** a client crate, or the text written by us; counters kept in the database, or in memory.
- **A scraper's sign-in:** an account's API token, or a token for the metrics alone (`REVIEWER_METRICS_TOKEN`).
- **A dismissed finding in the rates:** left out of the known outcomes, or in them.

## Decision Outcome

From the brief: what a line may never hold, enforced in one place; readable lines, or JSON with `REVIEWER_LOG_FORMAT=json`; `REVIEWER_LOG_LEVEL`; `GET /api/metrics/prometheus` from the same figures as the JSON, with bounded labels; `dismissed` as an outcome apart from `left_as_is` and from "wrong"; the CLI's output unchanged.

**Decided by the implementer, not yet reviewed by the owner:**

- **Our own `platform/log`.** `tracing` takes any text as a message or a field, so the rule would rest on care at every call. Here the message and the names are fixed texts, a field has a type, and an error passes through `Reason`. It is one file and adds no crate; there are no spans, and nothing here needs them.
- **Text from elsewhere is not logged at all,** which is stricter than the brief. The scanner finds secrets, not titles or code. But a line has to say what kind of failure it was, or it is no help at night (the coordinator's change after the harness's review): our own error sentences are logged in full (`ours`, whose gaps take only numbers, fixed words and names the operator set), as are the HTTP status, the database's code and the kinds of a failed connection; of another's text, what it reads like out of a fixed list (`not logged in`, `out of credit`, `a limit was reached`, ...) and its length. That guess goes by phrases and can be wrong or missing, which the words "it reads like" and "of no kind known here" say. The review's or repository's page has the whole reason, behind sign-in. What is logged is still redacted, cleaned and cut.
- **A line is given up rather than waited for:** a queue of 4096 lines and a thread of its own. Lines left out are counted and said. At the end, and before the last line of a panic on the main thread, it waits at most 2 seconds; if the thread cannot start, lines are written where they are told.
- **Replies are counted when they end,** each once, by what came of them; a draft is not an end. Their log lines have ids and the outcome: never the reply, its author or the answer.
- **Counters are in memory,** from 0 at each start, as Prometheus expects. What can fall is a gauge read from the database. The queue is read at most every 5 seconds and the last day every minute, one reader at a time. A failed read leaves out its gauges and sets `reviewer_metrics_read_failed`; the counters are answered all the same, since they matter most then.
- **The model's label is the configured name,** in one `model_info` gauge that holds only the last review's setting per job. The job's label is `model_job`, since Prometheus uses `job` itself.
- **Prometheus signs in with a viewer's API token** (decision 0036): it exists, is stored as a hash, can expire and be revoked, and leaves the guard as it is. `REVIEWER_METRICS_TOKEN` was not added.
- **Dismissed is worked out, not stored:** the learning is the record of it. It wins over what happened to the lines; it does not touch a finding held back from posting. It is in the known outcomes, so turning findings down cannot raise the acted-on rate. Those also marked wrong are counted apart (`dismissed_marked_wrong`), so nobody counts them twice. A learning only switched off still counts as a dismissal; removing it takes the dismissal back. A finding the model withdrew after a reply (decision 0043) stands beside it: not an outcome, since it is the model's word about itself, but a count apart, with how many of them were dismissed too (`withdrawn_dismissed`).

### Consequences

- Good: a new line cannot leak a title or forge another line without changing `log.rs`, and a test refuses `eprintln!` elsewhere.
- Good: a line about a model's request names its review. The worker says once which review its thread works on (`log::about`), and the four places that start threads pass it on.
- Bad: of a failure told in a provider's words the log has a kind, not the words; for those somebody has to open the page. An error built as text in our own code is taken for another's until its source says it is ours.
- Bad: a viewer's token given to Prometheus can read every review. A token for this one route would be safer there, at the price of a second kind of token and an exception in the guard.
- Bad: the Prometheus counters forget at a restart. Money and history are the Costs and Insights pages' job.

## More Information

The metrics were checked with `promtool` 2.45 (`check metrics` on real scrapes, `check rules` and `check config` on the examples of [deploying.md](../deploying.md#metrics-and-logs)); no Prometheus server has scraped it. The routes are in [api.md](../api.md).

To revisit: a token for the metrics alone, should the owner want it; several server processes would each count their own (B-25).
