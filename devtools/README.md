# devtools: scripts for developing the harness

| Script | What |
|---|---|
| `arch/check-deps.sh` | Run before committing. Checks the Rust imports against `arch/layers.txt`, then the page's imports. Exits 1 naming the edge on a problem. `--graph`, `--tests` and `--mermaid` print the graph. |
| `arch/layers.txt` | The layer of every unit, which layers are closed or sealed, and the allow list (empty). A new tool or module needs a line here. |
| `arch/deps.py` | The Rust check: no cycles, no import of a higher layer, no tool-to-tool or module-to-module import. |
| `arch/jsdeps.py` | The page check: the shell imports no module, a module only the shell and itself. |

These three scripts are the marketing harness's, used unchanged.

| Folder | What |
|---|---|
| `eval/` | The evaluation set: `cases/` (one folder per change with known answers: `change.diff`, `expect.json`, `notes.md`), `baselines/` (the summaries of runs to compare against) and how to run, read and extend it ([eval/README.md](eval/README.md)). Run with `reviewer --eval devtools/eval/cases`. |

| Script | What |
|---|---|
| `ui/demo/rec-pull-requests.js` | Records a walkthrough video of the pull request features on a real server: connect a repository, automatic review of a pull request opened during the recording, then a manual review previewed, edited and posted, then Settings. It makes two paid reviews and posts two real reviews, so point it at a test repository. Adapted from the marketing harness's `rec-walkthrough.js` (visible cursor, paced clicks). Usage is in the file's header. |
| `ui/demo/record-pull-requests.sh` | The same recording as one command, converted to MP4, for running without an AI assistant: `OPEN_PR_CMD=... devtools/ui/demo/record-pull-requests.sh <owner/name> <manual pr> <auto pr> [out.mp4]`. |
| `ui/demo/rec-live-updates.js` | Records the real-time updates on a real server: a pull request opened during the recording appears, is reviewed and posted with no reload, while the header shows the running job. One paid review, one real post. It fails if the page reloaded. Usage is in the file's header. |
| `ui/demo/rec-security-checks.js` | Records the security checks on a real server from a pasted diff: the OWASP default guidelines, the dependency lookup stage, findings tagged by OWASP category and CWE, known vulnerabilities with their fixed versions, the second look by the decision model, then Settings. One review on the server's provider and free OSV.dev and CISA lookups. `node rec-security-checks.js <base> <outdir> samples/security-change.diff`. |
| `ui/demo/samples/security-change.diff` | The change that recording reviews: a Next.js route with planted security bugs, and `package-lock.json` adding lodash 4.17.15 and minimist 0.0.8. |
| `ui/demo/rec-re-review.js` | Records follow-up reviews on a real server: "Review new commits" switched on, a commit pushed during the recording reviewed by itself as only the range, the follow-up's page (what it follows, new and already reported findings, "Addressed?"), then the switch off, another commit and "Review again" by hand; the switch is put back as it was at the end. Two reviews on the server's provider and, with auto post on, two posts: point it at a test repository or at stand-ins. Usage is in the file's header. |
| `ui/demo/rec-calibration.js` | Records the Calibration page: a stored evaluation run imported (no model), the lines in force, both sliders moved slowly while the table, the sentence and the strip chart follow, "Use the recommended lines", one point relabelled, Save, then a review started afterwards showing the saved lines it used. One review on the server's provider at the end; the saved lines stay (press "Back to the default" to undo). `node rec-calibration.js <base> <outdir> <eval.json> <diff file>`. |
| `ui/demo/rec-insights.js` | Records the Insights page: the totals for 30 days, 90 and 7 days, bars of the per-day charts hovered and their table, the breakdown by stack, severity, provider and model and repository; then a finding marked useful, then wrong, on its review's page, the dashboard counting it, the mark taken back; last `GET /api/metrics`. No model call; the marks are taken back. `node rec-insights.js <base> <outdir> [review id]`. |
| `ui/demo/rec-costs.js` | Records the Costs page: this month against the budget, the 12-month chart hovered with its table view and a month chosen, the repositories and most expensive reviews; then a budget set at half this month's spend with "Pause automatic review": the header notice, the repository page saying why automatic review is paused, back to Costs from the notice. No model call; the budget's settings are put back at the end (also on failure), and automatic review on that server is paused while it records. `node rec-costs.js <base> <outdir> [repository id]`. |
| `ui/demo/rec-guidelines.js` | Records the Guidelines page: the default files and repositories, the React file edited and saved (differs from the built-in), the list following the change, the preview of what the reviewer will be told, an empty OWASP file refused, leaving with unsaved text asked about, back to the built-in, guidelines stored for a repository. No model call; what it changes is put back at the end. `node rec-guidelines.js <base> <outdir> [owner/name]`. |
