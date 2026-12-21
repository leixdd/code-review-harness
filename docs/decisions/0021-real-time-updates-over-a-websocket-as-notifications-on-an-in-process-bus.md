---
status: accepted
date: 2026-12-21
decision-makers: the owner (real-time job status over a WebSocket, top priority); the implementer (notification-sized payloads with a REST refetch, an in-process bus, polling as the fallback), not yet reviewed by the owner
---

# Real-time updates over a WebSocket, as notifications on an in-process bus

## Context and Problem Statement

The page learned what the background jobs were doing by asking again every 2 to 5 seconds, only on some views and only while it believed something was running. A pull request picked up by automatic review did not appear until the page was reloaded, and nothing showed which job was running now. On 2026-12-21 the owner decided that job status must reach the UI in real time over a WebSocket, as the top priority (backlog B-32, issue #34). The backend is a REST API independent of its front ends (0017), so whatever carries the updates must serve any client, also in API-only mode, and must not let one module learn about another.

## Considered Options

- **What travels:** whole objects (the review, the repository) in each event, or small notifications (ids, counts, a stage) after which a client refetches over REST.
- **Where events come from:** an in-process bus (a `tokio` broadcast channel) handed by the shell to each module, or Postgres `LISTEN/NOTIFY`.
- **The transport:** a WebSocket, or Server-Sent Events.
- **Polling:** removed, or kept only as the fallback while the socket is down.

## Decision Outcome

- **A WebSocket** at `GET /api/events` (the owner's choice), served by the shell (`server/live`), in normal and API-only mode. A `hello` frame, then one JSON text frame per event (`{kind, data, at}`), a ping every 25 s, and `resync` when a listener fell behind.
- **Notifications with small payloads, refetched over REST** (implementer). The REST routes stay the one source of each object's shape; an event never carries findings, diffs, guidelines or tokens, so nothing new can leak through it and a missed event costs one refetch, not a wrong screen. Stage and progress carry the few numbers the running card shows, so the commonest events need no request.
- **An in-process bus** (implementer): `server/events` in layer 4, below the modules, knows no module; the shell makes one and hands a clone to each module that is on; a module publishes right after its database write succeeds and never waits on a listener. This matches today's one server process per database. Several processes would need `LISTEN/NOTIFY` behind the same `publish` (backlog B-25).
- **Polling as the fallback only** (implementer): while the socket is up no view runs a timer; while it is down each view asks as it did before, and after a reconnect the page refetches once (`live.resync`).

### Consequences

- Good: every list and detail view updates without a refresh; the header shows the review running now; an idle page makes no requests; any front end subscribes the same way.
- Good: the layering holds: modules publish to a bus below them and know no listener; in the page, views hear events only through the registry and unsubscribe when left.
- Bad: a refetch per burst of events (debounced 300 ms) costs a request; the repository page's refetch also asks GitHub for the open pull requests, so it reacts only to a review's status changes there, not to its progress.
- Bad: events are not replayed: a client that was away refetches everything it shows. Several server processes on one database would each see only their own events until B-25.

## More Information

The kinds and payloads are listed in `docs/api.md` ("Events"). Revisit when there is more than one server process (B-25), or if refetching on every status change becomes a load on GitHub's rate limit.
