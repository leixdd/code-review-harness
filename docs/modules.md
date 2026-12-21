# The modules

A module is a feature the team uses. Its behaviour is all behind its API (`/api/...`, listed in [api.md](api.md)); its page in `ui/web/` is one front end of it, and the server runs without any page with `REVIEWER_WEB_DIR=none`. Each is one folder you can carry, `src/modules/<module>/`: its routes and handlers (`api.rs`), its JSON and pure logic (`model.rs`), its queries (`db.rs`), its workers, its tables (`migrations/`), its web page (`ui/web/`) and its README. Logic stays behind the API; the page stays thin. A module uses tools (through the pipeline or directly) and never imports another module.

## The map

| Module | Category | What it is for | Routes | Tables | Uses |
|---|---|---|---|---|---|
| `code_reviewer` | code | Ask for a review of a change, watch it run, read its findings; connect GitHub repositories, review their pull requests by hand or automatically, post the reviews back as comments; calibrate the decision model's lines on the evaluation set. | `/api/repos`, `/api/estimates`, `/api/reviews`, `/api/reviews/{id}`, `/api/reviews/{id}/report`, `/api/reviews/{id}/post-preview`, `/api/reviews/{id}/post`, `/api/settings`, `/api/github`, `/api/repositories`, `/api/repositories/{id}`, `/api/repositories/{id}/pulls`, `/api/repositories/{id}/pulls/{number}/reviews` (GET and POST: a follow-up of new commits), `/api/calibration`, `/api/calibration/runs`, `/api/calibration/runs/import`, `/api/calibration/lines`, `/api/calibration/runs/{id}/points/{key}` ([docs/api.md](api.md)); pages `/reviews`, `/repositories`, `/settings`, `/calibration` | `reviews`, `repositories`, `settings`, `decision_profiles`, `calibration_runs`, `symbols` (1000-1999) | `pipeline` (all the tools; follow-up reviews with `match_findings`), `report`, `list_pull_requests`, `calibrate_checks`, `shared::github`, `shared::symbols` (its `symbols` table is the pipeline's `SymbolCache`) |
| `insights` | general | See how the reviewer is doing on real reviews: each finished review's record added up over 7, 30 or 90 days and per repository, stack, severity, tool, provider and model, instructions; people's marks on findings (useful, wrong); the server's health. | `/api/insights`, `/api/insights/reviews`, `/api/insights/reviews/{id}`, `/api/insights/reviews/{id}/feedback`, `/api/insights/reviews/{id}/findings/{finding}/feedback`, `/api/metrics` ([docs/api.md](api.md#insights)); page `/insights`; mark buttons on the code reviewer's finding cards (`insights.feedback` in the page registry) | `finding_feedback` (2000-2999) | `pipeline::record`, `shared::github` (the rate limit last seen); the code reviewer's `finished_since`, `finished_one`, `queue_now`, handed over by the shell |

## Switching modules on and off

`REVIEWER_MODULES` / `--modules`: a comma list of ids (default: all). An unknown id or an empty list stops the server with a message naming the modules. A module that is off has no routes (its paths answer 404 like unknown ones), no migrations run, no page. Switching it off never drops its tables. The default is every module (`code_reviewer,insights`): a server upgraded without `REVIEWER_MODULES` switches on a module added since; set the list to keep one off. `GET /api/modules` → `{modules: [{id, enabled, category, order, name}]}` is how any front end learns what is on.

## Module to module

One today: the shell hands the insights module the code reviewer's finished reviews (as `pipeline::record::ReviewRecord`, a plain type below both) and its queue, as the plain functions `insights::Reviews` declares (`server::reviews_for_insights`); in the page, the insights module `provide`s the finding cards' mark buttons and the code reviewer's review page uses them only when `hook("insights.feedback")` is there. The rule: a module never imports another. Where one needs another's function, it declares the plain function it wants in its own `mod.rs`, and the shell (`src/server/mod.rs`), which sees every module, hands over an adapter when both are on, so each module works with the others off. A foreign key between two modules' tables is a bridge: `migrations/with_<other>/`, run only when both are on.

## Adding a module

1. A folder `src/modules/<module>/` with a `mod.rs`: a doc comment (what it is for, its routes, its tables, what it offers others), a `pub fn router(...) -> Router`, and a `pub static MODULE: Module`.
2. A line `pub mod <module>;` in `src/modules/mod.rs`, an entry in `server::MODULES`, and where the routers are put together (`server::router`) a `.merge(<module>::router(...))` when it is on. A `start` like the code reviewer's if it has workers.
3. A line `modules/<module> 5` in `devtools/arch/layers.txt` (no allow line). Run `devtools/arch/check-deps.sh`.
4. Its tables in `migrations/<version>_<name>.sql`, in the next free thousand (2000-2999). Never edit a committed migration: add one.
5. Its page in `ui/web/` with an `index.js` (`export default {id, setup(module)}`) that registers in `web/js/shell/registry.js`; its files import only the shell (`../../shell/...`) and themselves.
6. Its README.md, and a row in the map above.
