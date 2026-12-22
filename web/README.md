# web: the web shell

The page is plain ES modules and plain CSS, served as static files. Nothing is built. It is one front end of the API ([docs/api.md](../docs/api.md)) and holds no logic of its own; `REVIEWER_WEB_DIR=none` runs the server without it.

| File | What |
|---|---|
| `index.html` | The header (navigation, the modules' "now running" widgets, the live status) and an empty `<main>`. |
| `app.css` | Every style. Colours are tokens with a light and a dark set. |
| `js/shell/app.js` | Asks `GET /api/modules`, loads each enabled module's `/js/modules/<id>/index.js`, draws the navigation and routes between pages. It names no module. |
| `js/shell/registry.js` | What modules register: pages, header status widgets (`status(fn)`: fn returns a node the module keeps up to date), and what they lend each other (`provide`/`hook`, `on`/`off`/`emit`). |
| `js/shell/live.js` | One WebSocket to `GET /api/events`; each server event is `emit`ted through the registry by its kind (`review.finished`, `queue.changed`, ...). Reconnects by itself (1 s doubling to 15 s); after a reconnect or a server `resync` it emits `live.resync` (refetch what you show); each change of state is `live.state` `{connected}`, and `connected()` says it now. The header shows "Live" or "Reconnecting…". |
| `js/shell/api.js` | The thin client: every call to the server (`get`, `post`, `put`, `del`). |
| `js/shell/session.js` | Who is signed in, the sign-in form, and signing in again over the page when a session ends, so typed text stays. `may(role)`, `needs(role, ...nodes)` (controls a role may not use: disabled, with the reason). The server decides; this only shows it. |
| `js/shell/dom.js` | `h()` for building elements. Text from the server, a model or a repository only ever goes in as text. |

Views update from events, not timers: a view subscribes with `on(kind, fn)`, refetches over the API (debounced) or patches from the small payload, and unsubscribes in the cleanup it returns. It asks the API on a timer only while `connected()` is false. A form the person is typing in is never redrawn by an event.

Each module's own page lives with the module, in `src/modules/<module>/ui/web/`. The shell imports no module; a module imports only the shell and itself. `devtools/arch/jsdeps.py` checks this.
