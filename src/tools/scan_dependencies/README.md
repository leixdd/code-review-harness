# scan_dependencies: report known vulnerabilities in changed dependencies

**Its one job:** Read the packages a change adds or moves to a new version from the dependency files it knows, from the diff alone, and report each known vulnerability the configured sources have for them.

| | |
|---|---|
| Category | code |
| In | The parsed files (after `scan_secrets`); the sources (`&[&dyn VulnSource]`, from `src/shared/vulns.rs`). |
| Out | `extract` → `Extracted { found, unclear }`. `scan` → `Scan { findings, unreachable, unchecked, more }`: one finding per package and vulnerability (at most 50), the sources that could not be reached as sentences, what a source answered only in part (per dependency file, with the count and the packages), and how many vulnerabilities were left out past 50. |
| Model | None. Each source is a few HTTPS requests (OSV.dev: one `querybatch`, then each advisory once, eight at a time; CISA KEV: its catalogue once). |
| Used by | `src/pipeline.rs`, after `scan_secrets` and before batching, only when the change adds a package and at least one source is on. |

## How it works

- `extract` reads three kinds of file, by name, from their added and context lines (removed lines are ignored):
  - `Cargo.lock`: a `[[package]]` block whose `name` or `version` line is added, and only when its `source = "registry+…"` (or `sparse+…`) line is shown in the same block; the version line is where the finding points. A block that ends with no `source` line (a workspace member) or with a `git+`/path source is not a crates.io package and is left out. A block whose hunk ends before any `source` line is shown cannot be told apart from a workspace member: it is not looked up, and counted in `Extracted::unclear`, which the pipeline lists as "could not be looked up" (by design, not a failure).
  - `package-lock.json`, lockfileVersion 2 or 3: a `"node_modules/<name>": {` entry whose key or `"version"` line is added. The name is what follows the last `node_modules/` (`@scope/name` kept whole; nested copies are read too). The root entry (`""`) is not a package.
  - `requirements*.txt`: each added `name==version` line (extras, an environment marker, a hash option or a comment after it are allowed). The name is put in PEP 503 form. Ranges (`>=`, `~=`), `===`, `-r`/`-e` lines and URLs are not read.
  A package (ecosystem, name, version) is reported once.
- `scan` asks every source for every package, then lets each source mark what was found (CISA KEV sets "known exploited"). A source answers by the package's index in the request, so a source that spells a name its own way cannot lose its answer. A source that fails is named in `unreachable` and the others go on; a package a source could check only in part (an advisory it could not read, more pages than it reads) is in `unchecked`, and what it did find is kept. The pipeline lists the dependency file as not checked for either, so the review is incomplete rather than clean.
- Advisories that are the same vulnerability are one finding: two are the same when they share an id, and sameness carries over (A~B and B~C make A, B and C one), worked out as connected components (union-find). The first is kept, with the highest score and the others' fixed versions and ids; each id is listed once.
- A finding: on the added line that carries the version, `source: "scan-dependencies"`, `owasp: A03:2025` (Software Supply Chain Failures, which maps CWE-1395), `cwe: CWE-1395`, no check. Title: "`name` `version` has a known vulnerability (CVE-…)" (its first CVE id, else the advisory's own id). Comment: the advisory's summary (cut to 500 characters), where the severity came from, "Fixed in: …" when known, "Listed by CISA as exploited in the wild." when it is, and the advisory ids. Severity from the score: 9.0 or more, or known exploited, critical; 7.0 or more major; 4.0 or more minor; below, trivial; no score, minor.
- The most serious first; at most 50, and the last one says how many more there are.
- The advisories' text comes from outside: it is kept as text (control characters removed), never executed, and neutralised like a model's text where it is posted.

## Files

| File | What |
|---|---|
| `mod.rs` | The tool's job, its `CATEGORY` and `NAME`, and what it exports. |
| `extract.rs` | `extract` (the packages from the diff), `is_dependency_file`, `Found`. |
| `scan.rs` | `scan`, `severity_for`, `Scan`, `SOURCE`, `MAX_FINDINGS`. |

## Limits: what a diff alone cannot give

- A `Cargo.lock` hunk that starts below a package's `name` line (a version bump with more than three lines of context above it does not happen with git's default diff, but a hand-made diff may).
- `package-lock.json` version 1 (its `dependencies` tree), `yarn.lock`, `pnpm-lock.yaml`, `bun.lockb`, `poetry.lock`, `uv.lock`, `Pipfile.lock`, `go.sum`, `composer.lock`, `Gemfile.lock`; manifests (`Cargo.toml`, `package.json`, `pyproject.toml`) give ranges, not versions, and are not read.
- Packages that were already in the lock file before the change: only what the change adds is looked up.
- Ecosystems other than crates.io, npm and PyPI.
- NVD is not a source (it needs an API key and adds little over OSV for packages); OSV covers the GitHub Advisory Database.

Like every tool, it uses only the platform (`src/platform/`) and the shared pieces (`src/shared/`), and imports no other tool (its tests read their small diffs with a parser of their own). See [the tool map](../../../docs/tools.md).
