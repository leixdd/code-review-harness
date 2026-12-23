---
status: accepted
date: 2026-12-22
decision-makers: the owner (leixdd) asked to see the limits before automatic reviews run into one; how they are read, kept, shown and held on was decided by the implementer, not yet reviewed by the owner
---

# The subscription's limits, read from the reviews that run anyway, and automatic reviews held near them

## Context and Problem Statement

Reviews on a Claude Code login (decision 0020) share the subscription's 5-hour and 7-day limits with everything else the owner does on that login. The owner wants to see how much is used and when it resets, before automatic reviews run into a limit (backlog B-31). Claude Code 2.1.354's `stream-json` output has a `rate_limit_event`. The Agent SDK documents the event (a status, one window, an optional share used, sent when the status changes); it does not document `unifiedWindows` (every window's share), nor that `claude -p` always sends one.

## Considered Options

- Call the endpoint the CLI's own usage page uses, with the stored login
- A small call now and then, only to read the limits
- Read the event in the output of the reviews that run anyway

## Decision Outcome

Chosen option: **read the event in the output of reviews that run anyway** (the brief: never read the login, never call an undocumented endpoint, no call made only to ask). The rest is **decided by the implementer, not yet reviewed by the owner**.

- **The output format.** Claude Code is now run with `--output-format stream-json --verbose` in place of `json`; every other argument is the same (no tools, no MCP servers, nothing saved, an empty folder, the prompt on standard input). The reply is the event of type `result` only: a stream cut before it is an error, never another event read as the reply.
- **What is read** (`platform/limits.rs`): each window's share, reset time and status, the overall status, whether extra usage is in use, and the time. Every field is optional; a share outside 0 to 2 or a reset time more than 35 days away is left out; a shape not known is no reading. Only names made of lower-case words (`five_hour`, `seven_day_opus`) are kept, so no id is stored; a window of a kind not known here is shown by that name. A call that failed, ran out of time or was given up is read too, as far as it had written: that is how a reached limit shows. Any job on Claude Code counts (the review, the second look, a summary of the change, a calibration run).
- **Kept** as one row per provider (`subscription_limits`, migration 1012), written before the call returns. An answer that says less wipes nothing still current: windows, shares and reset times it leaves out are kept, a share with its own time. Calls overlap, so one started before the last reading never lowers a share or a status in the same window. A reached limit stays reached until its reset, unless an answer that ran after it plainly says it is open; several can be reached at once. A stored reading that cannot be read is logged and said on the page, and replaced by the next. Past its reset time a window shows no share.
- **Shown** as `limits` in `GET /api/settings` and `GET /api/reviews` (no new route), with an event `limits.changed`. Nothing reported is said as "not reported", never 0%. A share is rounded down to a whole percent, the same number the setting is compared with.
- **Holding automatic reviews.** `hold_auto_at_percent` (off by default): while a window is at or above it, reviews with trigger `auto` are not claimed, whether a poll or a webhook (decision 0040) queued them; they stay queued until the last such window resets. When the CLI refused a call and gave a reset time, they wait for that in any case. This is worked out from the database at every claim, so a restart changes nothing and the usual limit on reviews at once applies afterwards. A window with no reset time holds nothing, since nothing would say when to go on; nor does the share of a window of a kind not known here. The reason is always shown with how old its figure is. A limit of one family of models (`seven_day_opus`) counts only when the review's model has that name. It applies only while the review job runs on Claude Code, whatever the other jobs run on.
- **The review that meets the limit.** An automatic review whose own model was refused before any file was reviewed, and with nothing billed per call (the decision model, a summary on the API: running it again would pay twice, unseen), goes back to the queue rather than end as an incomplete review posted to the pull request. Refused again after the reset, it waits for the new time; when no reset time is known it fails with the reason, rather than go round. One that got part of the way, or that found something without a model, is kept, incomplete, as before.
- **Reviews by hand always run**, and the answer has a `limit_warning`. Since only one review of a pull request may be in flight, one asked for by hand takes the place of a held automatic one (same row and place in the queue).
- **OpenCode** reports no limits in `opencode run --format json` (read in its source at a9c4e4f9: text, reasoning, tool, step, retry, wait and error events; its own usage limits are only in its server's API and terminal page). The page says so, and nothing is held.

### Once the limit is reached, no more calls (2026-12-23)

Until now every remaining request was still sent, each up to three times: a review of 40 requests made 120 calls, all refused, before it ended or went back to the queue. The brief asked for it to stop, and set what must stay as it was (a passing overload, a short rate limit, a timeout or a failure is asked again as before; only the fields already trusted decide, never words; extra usage is no stop; per login; a review by hand always makes its first call). How is **decided by the implementer, not yet reviewed by the owner**:

- **A refusal is not asked again**, when the call got no answer and its `rate_limit_event` says `rejected` with no extra usage. That includes a call that ran out of time after saying so.
- **The rest of the run does not start** (`pipeline/at_limit.rs`): requests, second looks and the summary on that login. Calls under way finish, so at most as many are refused as run at once: 3 requests and the summary. The same 40 requests now make 3 refused calls, 4 at most with a summary.
- **Per login and family of models.** A limit of one family (`seven_day_opus`) stops only jobs on that family, and always the model that was refused. A job elsewhere goes on where it is of use: the decision model still looks at what was found before the stop, and has nothing to do when nothing was.
- **Other runs on the login** (reviews, replies, calibrations) look at the stored reading before each call and stop at one that says the limit is reached. Only a reading taken since the run started counts, so an old one never keeps a run from its first call. It is looked at again each time, so a newer one that says otherwise lets calls start again. A reading that cannot be had within 5 s stops nothing. The CLI has no database, so it goes by its own calls only.
- **A call answered although its event says `rejected`** went through past the limit: it is stored as extra usage, not as a reached limit, and neither stops calls nor holds automatic reviews.
- **What the review says.** `Review.limited` (window, reset, files, second looks not made; no migration). The files are listed as not reviewed for that reason, the review is `incomplete`, and its headline gives the limit, how many files were not reviewed, and the reset or that it was not reported. The findings made are kept. The merge check and the CLI's exit code are those of any incomplete review. When every file was reviewed and only second looks were stopped, the status stays as it was and the headline says how many findings were not checked.
- **An automatic review** goes back to the queue as before, also when only another review was refused and it made no call itself.
- **An evaluation or calibration run** starts no further case; each is failed with "not run" and why.
- **OpenCode** has no field that says a limit is reached (see above). Its error is an ordinary failure, asked three times per request as before, also when its words mention a limit.

### Consequences

- Good: no extra call, no credentials touched, and automatic reviews no longer fail one after another at a limit.
- Good: a reached limit costs a review 3 or 4 refused calls, not three for each request.
- Bad: a review by hand that the limit stopped is not finished by itself, and "Review the rest" is offered only for a ceiling: it is run again whole.
- Bad: a figure is as old as the last review that ran, and other use of the login in between is not in it.
- Bad: while automatic reviews are held by the setting, nothing refreshes the figure but a review by hand or the reset. A window that the vendor resets early is held to the old time; a review by hand that reads a lower share ends that, and so does switching the setting off, unless Claude Code said the limit is reached: that holds whatever the setting.
- Bad: `unifiedWindows` is undocumented. If it goes, only the window the event names is shown, and perhaps with no share; reviews are not affected.

## More Information

Backlog B-31. Revisit if the CLI gets a documented way to read the limits.
