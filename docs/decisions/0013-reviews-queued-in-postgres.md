---
status: accepted
date: 2026-12-21
decision-makers: the implementer (Claude) proposed it; the owner (leixdd) confirmed it on 2026-12-21
---

# Queue reviews in Postgres and run them on workers

## Context and Problem Statement

A review takes tens of seconds and several model calls, so the API cannot answer with the result directly.

## Considered Options

- Run the review inside the request
- A queue table in Postgres with workers that claim rows
- A separate queue service

## Decision Outcome

Chosen option: a `reviews` table; workers claim the oldest queued row with `FOR UPDATE SKIP LOCKED`, run the pipeline off the async runtime, and store the result, the usage and the instructions used. Reviews left running by a stopped process are requeued at the next start.

### Consequences

- Good: No extra service; the same pattern as the marketing harness's jobs.
- Good: What a failed review spent is still recorded.
- Bad: Assumes one server process per database.
- Bad: A pasted diff is kept in a file only until its review ends, so a finished review cannot be run again from the server.

## More Information

The API names a checkout only by a folder name inside the server's repos folder; the server does not clone.
