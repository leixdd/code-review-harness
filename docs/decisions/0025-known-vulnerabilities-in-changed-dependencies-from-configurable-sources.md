---
status: accepted
date: 2026-12-21
decision-makers: the owner (leixdd) chose the check and its configurable sources with a default list; the implementer chose how packages are read and what an unreachable source does (marked below)
---

# Known vulnerabilities in changed dependencies from configurable sources (OSV and CISA KEV by default)

## Context and Problem Statement

Lock files are left out of the model's review (they are generated), so a change that adds a package with a known vulnerability passed without a word. The owner asked that a change adding or changing a dependency be checked for known vulnerabilities (CVE), from sources a team can switch on and off, with a default list (backlog B-29, issue #6). The lookup is exact and needs no model.

## Considered Options

- Sources: OSV.dev; the GitHub Advisory Database directly; NVD; CISA's Known Exploited Vulnerabilities catalogue (KEV)
- Reading packages: from the diff alone, or from the whole lock file at the head revision

## Decision Outcome

Chosen option (the owner, 2026-12-21): a new tool, `scan_dependencies`, with no model, that looks the packages a change adds or moves to a new version up in configurable sources; the known sources are `osv` and `kev`, both on by default. OSV.dev gathers the GitHub Advisory Database, RustSec, PyPA and npm's advisories, so the GitHub Advisory Database is covered through it; CISA KEV marks a vulnerability known to be exploited in the wild, which makes its finding critical. The CLI takes `--vuln-sources` (`REVIEWER_VULN_SOURCES`, `none` turns it off); the server keeps the list as a setting (`settings.vulnerability_sources`, the Settings page), read when each review starts. NVD is not built: it needs an API key to be usable at any rate and adds little over OSV for packages.

The implementer's choices, not yet reviewed by the owner:

- **Packages are read from the diff alone**: `Cargo.lock` (a `[[package]]` block whose name or version line is added, from a registry), `package-lock.json` lockfileVersion 2 or 3 (a `"node_modules/<name>": {` entry whose key or `"version"` line is added) and pinned `requirements*.txt` lines (`name==version`). The diff is all the pipeline has for every source (a pasted diff has no repository), and it says exactly what the change adds. What it cannot recover is listed in the tool's README.
- **An unreachable source makes the review incomplete, not failed and not clean**: the dependency file is listed as not reviewed ("known vulnerabilities could not be checked: OSV.dev could not be reached (…)"), so the review reads incomplete rather than clean (decision 0009), and the rest of the review still stands. The same for a source that answers only in part (an advisory it could not read, more result pages than it follows: what it found is kept, and the packages are named with their count), and on the server for a review that could not read the setting: the check is then not run, never run with the defaults, which could switch on a check someone switched off.
- **A `Cargo.lock` package is looked up only when its `registry+` source line is shown** in the same block: a bump whose hunk ends before the source line may be the workspace's own crate, so it is not looked up and is listed as "could not be looked up" (by design, not a failure).
- While the lookups run, the review's stage is `dependencies` (reported only when they run).
- One finding per package and vulnerability, on the added line that carries the version; severity from the CVSS v3 base score (computed from the vector by a small calculator) or the advisory's own word when there is no vector: 9.0 or more, or known exploited, critical; 7.0 major; 4.0 minor; below, trivial; none, minor. Advisories that share an id (a GHSA and a PYSEC for one CVE) are one finding. At most 50 findings; the last says how many more. Tagged `A03:2025` (Software Supply Chain Failures) and `CWE-1395` (decision 0024). Never sent to the second look; nothing counts as model usage; the time is `usage.stages["dependencies"]`.
- The sources' base URLs are settings (`REVIEWER_OSV_URL`, `REVIEWER_KEV_URL`) for a mirror or a stand-in.

### Consequences

- Good: a change that adds a vulnerable package is reported, with the CVE, severity and fixed versions, at no model cost; a team can switch sources off.
- Bad: the review now makes HTTPS requests to OSV.dev and CISA when a dependency file changes (a few seconds; tens for a package with a hundred advisories); only three file kinds and three ecosystems are read; a package that was already vulnerable before the change is not reported.

## More Information

OSV API: https://google.github.io/osv.dev/api/. CISA KEV: https://www.cisa.gov/known-exploited-vulnerabilities-catalog. Revisit to add ecosystems and lock files (yarn, pnpm, poetry, uv, Go), NVD if a key becomes available, or a team's own source.
