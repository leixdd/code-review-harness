# server: the shell (layers 4 and 6)

The shell is in two parts because the code needs it that way.

**Below the modules (layer 4):** what every module stands on.

| File | What |
|---|---|
| `http.rs` | `ApiError` (every error is `{"error": "sentence"}` with a status) and `ApiJson` (a body extractor whose rejections are answered in that shape, in plain words: 400 "The request body is not the JSON this route expects: …", 413 for a body over the limit; `json_error` and `bytes_rejection` say the same for a body read by hand). |
| `module.rs` | `Module`: what a module says about itself (id, category, nav order, name, page paths, migrations, bridges). |
| `access.rs` | `Role`, `Route` (what a module declares per route: the role, or that it is open or signed, and the audit log's action), `Actor` (who asks, for handlers), `Note` (what a handler adds to the log). |
| `counters.rs` | `Counters`: what was counted since the server started (reviews ended, their durations, model calls, findings, webhook deliveries, polls), in memory, shared like the bus: the code reviewer counts, the insights module answers the metrics from a `snapshot`. Every label is a fixed word; repositories only as `REVIEWER_METRICS_REPOSITORIES` asks (decision 0044). |
| `events.rs` | `Events`: the in-process event bus. `publish(kind, data)` never blocks or fails (no listener is fine); `subscribe()` gives a listener, told to resync when it fell behind (more than 1024 events). It knows no module. One server process per database: several would need Postgres LISTEN/NOTIFY behind the same `publish` (backlog B-25). |

**Above the modules (layer 6):** what starts and joins them.

| File | What |
|---|---|
| `mod.rs` | `start_log` (hands `platform/log` the secret scanner's redaction and what may be said of a git host's error), `MODULES`, `Enabled` (parsing `REVIEWER_MODULES`), `GET /api/modules`, the router put together from the modules that are on, `serve`. |
| `guard.rs` | The guard around every `/api` route: who asks, whether they may, other sites' pages refused, the audit entry of a write (decision 0036). A `Signed` route passes to its handler, which checks the signature (decision 0040). Around everything, `told` writes the debug line of each request: method, the route as declared, status, time; never the path or query asked for. |
| `sign_in_tests.rs` | Its tests: every registered route declared, documented and closed to lower roles; the attacks. |
| `migrate.rs` | Runs the migrations of the modules that are on, then the bridges whose two modules are both on. |
| `live.rs` | `GET /api/events`: the bus over a WebSocket, in normal and API-only mode. A `hello` frame, then each event as one JSON text frame, a ping every 25 s, `resync` when the listener fell behind; a plain GET is a 426 in the API's error shape. |
| `pages.rs` | Serves `index.html` for the modules' page paths, each module's web folder at `/js/modules/<id>/`, and the static files of `web/`. With `REVIEWER_WEB_DIR=none` none of this is mounted: only `/api` is served. |

The shell is the only place that sees every module, so it is where one module's function is handed to another: `reviews_for_insights` builds the insights module's `Reviews` (the finished reviews' records and the queue) on the code reviewer's `finished_since`, `finished_one` and `queue_now`, when both are on. It makes one `Events` at start and hands a clone to each module that is on. The same query with an upper bound (`finished_between`, on the code reviewer's `finished_between`) goes to the costs module, which reads a month whole page by page; and `auto_gate` hands the code reviewer's poller the costs module's `auto_paused` ("may automatic reviews be queued now?") when both are on, else nothing (always yes). For the insights module it also puts together `insights::Handed`: the findings people dismissed (`learnings::dismissals`), the `Counters`, and the subscription's limits (`code_reviewer::held_now`), each left out when its module is off.

`sources_for_notifications` builds the notifications module's `Sources` the same way: reviews that ended, replies that wait, the hold and the connected repositories from the code reviewer, the last budget crossing from the costs module.
