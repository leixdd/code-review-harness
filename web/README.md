# web: the web shell

The page is plain ES modules and plain CSS, served as static files. Nothing is built. It is one front end of the API ([docs/api.md](../docs/api.md)) and holds no logic of its own; `REVIEWER_WEB_DIR=none` runs the server without it.

| File | What |
|---|---|
| `index.html` | The header and an empty `<main>`. |
| `app.css` | Every style. Colours are tokens with a light and a dark set. |
| `js/shell/app.js` | Asks `GET /api/modules`, loads each enabled module's `/js/modules/<id>/index.js`, draws the navigation and routes between pages. It names no module. |
| `js/shell/registry.js` | What modules register: pages, and what they lend each other (`provide`/`hook`, `on`/`emit`). |
| `js/shell/api.js` | The thin client: every call to the server (`get`, `post`, `put`, `del`). |
| `js/shell/dom.js` | `h()` for building elements. Text from the server, a model or a repository only ever goes in as text. |

Each module's own page lives with the module, in `src/modules/<module>/ui/web/`. The shell imports no module; a module imports only the shell and itself. `devtools/arch/jsdeps.py` checks this.
