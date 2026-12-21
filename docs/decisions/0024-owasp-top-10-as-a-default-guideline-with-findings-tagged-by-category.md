---
status: accepted
date: 2026-12-21
decision-makers: the owner (leixdd) chose the OWASP Top 10 as a default and the tagging by category; the implementer chose how the tag is made and checked (marked below)
---

# OWASP Top 10 as a default guideline, with findings tagged by category

## Context and Problem Statement

The default guidelines mentioned security in general terms only (`general.md`: input reaching a query, secrets, missing authorisation). The owner asked that every review look for the OWASP Top 10 and that security findings be readable as a security review: grouped by category (backlog B-30, issue #5).

## Considered Options

- Leave security to `general.md`
- An `owasp.md` default file, with the categories named, and no tagging
- An `owasp.md` default file, and each security finding tagged with its OWASP category and CWE, shown and counted in the report, the posted review and the page
- The same, with the category chosen by a separate decision model (a new tool `classify_finding`) instead of by the reviewer

## Decision Outcome

Chosen option (the owner, 2026-12-21): `src/config/guidelines/owasp.md`, the ten categories of the current OWASP Top 10, each with what to look for in a code change; every review that uses the defaults gets it after `general` and before the stacks. A repository's own guidelines, or a request's, still replace the defaults entirely, as decision 0006 says. Each security finding carries its OWASP category and its CWE; the report and the posted review show the tag on the finding ("OWASP A05:2025 Injection · CWE-89") and a count per category, and so does the page.

The implementer's choices, not yet reviewed by the owner:

- **Tagged by the reviewer itself, for now**, not by the decision model the backlog named: the reply format gains two optional fields per finding, `owasp` and `cwe`, which costs no extra call. A separate classifier (B-28's decision model) can replace it later without changing the stored shape.
- **The current edition, 2025, and the edition in every stored tag** (changed after the harness's own review of this change, which said a newer edition had replaced 2021). Checked on the source on 2026-12-21: `https://owasp.org/Top10/` redirects to `top10.owasp.org`, "OWASP Top 10:2025", whose list is A01 Broken Access Control, A02 Security Misconfiguration, A03 Software Supply Chain Failures, A04 Cryptographic Failures, A05 Injection, A06 Insecure Design, A07 Authentication Failures, A08 Software or Data Integrity Failures, A09 Security Logging and Alerting Failures, A10 Mishandling of Exceptional Conditions (SSRF, A10 in 2021, is now under A01, which maps CWE-918). A number means another category in another edition (A03 was Injection in 2021), so a tag is stored as `A05:2025`. The edition is one constant (`OWASP_EDITION`), with `OWASP_TOP_10` beside it and `owasp.md`: a new edition is those three.
- **Checked, never trusted.** The reviewer's `owasp` is read into the stored id: `A05`, `a5`, `A05:2025`, `A05 Injection` become `A05:2025`; an id of another edition (`A03:2021`) or anything else becomes null and the finding is kept. `cwe` must be `CWE`, then `-`, a space or nothing, then 1 to 5 digits (a bare number in the reply is read as one). A stored tag is checked again, strictly, wherever it is printed (report, post, page), so a stored review from anywhere cannot put its own text there. The categories' names are ours (`OWASP_TOP_10` in `src/shared/types.rs`), never the model's text.
- **The two fixed tags, by the 2025 edition's own mapping:** `scan_secrets` findings are `A07:2025` (Authentication Failures, whose mapped CWEs include CWE-798 Use of Hard-coded Credentials) and `CWE-798`; known vulnerabilities in dependencies (decision 0025) are `A03:2025` (Software Supply Chain Failures, which maps CWE-1395 Dependency on Vulnerable Third-Party Component) and `CWE-1395`.
- `Finding` gains `owasp` and `cwe`, both serde-defaulted, so stored reviews load unchanged.

### Consequences

- Good: the reviewer is asked about each category by name; a review can be read as a security review; no extra model call.
- Bad: the default guidelines are longer (sent with every batch, so every request costs a little more); the reviewer may tag inconsistently, which is not measured yet (the evaluation set, B-01, will).

## More Information

OWASP Top 10:2025: https://owasp.org/Top10/ (→ https://top10.owasp.org/2025/), read on 2026-12-21. Revisit when a new edition is published, when the decision model (B-28) can classify findings, or when the evaluation set shows the tags are unreliable.
