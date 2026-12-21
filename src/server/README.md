# server: the shell (layers 4 and 6)

The shell is in two parts because the code needs it that way.

**Below the modules (layer 4):** what every module stands on.

| File | What |
|---|---|
| `http.rs` | `ApiError` (every error is `{"error": "sentence"}` with a status) and `ApiJson` (a body extractor whose rejections are answered in that shape, in plain words: 400 "The request body is not the JSON this route expects: …", 413 for a body over the limit; `json_error` and `bytes_rejection` say the same for a body read by hand). |
| `module.rs` | `Module`: what a module says about itself (id, category, nav order, name, page paths, migrations, bridges). |

**Above the modules (layer 6):** what starts and joins them.

| File | What |
|---|---|
| `mod.rs` | `MODULES`, `Enabled` (parsing `REVIEWER_MODULES`), `GET /api/modules`, the router put together from the modules that are on, `serve`. |
| `migrate.rs` | Runs the migrations of the modules that are on, then the bridges whose two modules are both on. |
| `pages.rs` | Serves `index.html` for the modules' page paths, each module's web folder at `/js/modules/<id>/`, and the static files of `web/`. With `REVIEWER_WEB_DIR=none` none of this is mounted: only `/api` is served. |

The shell is the only place that sees every module, so it is where one module's function is handed to another.
