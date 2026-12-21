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
