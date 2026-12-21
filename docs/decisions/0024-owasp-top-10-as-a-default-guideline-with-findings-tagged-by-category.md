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

Chosen option (the owner, 2026-12-21): `src/config/guidelines/owasp.md`, the ten categories of the OWASP Top 10 (2021), each with what to look for in a code change; every review that uses the defaults gets it after `general` and before the stacks. A repository's own guidelines, or a request's, still replace the defaults entirely, as decision 0006 says. Each security finding carries its OWASP category and its CWE; the report and the posted review show the tag on the finding ("OWASP A03 Injection · CWE-89") and a count per category, and so does the page.

The implementer's choices, not yet reviewed by the owner:

- **Tagged by the reviewer itself, for now**, not by the decision model the backlog named: the reply format gains two optional fields per finding, `owasp` and `cwe`, which costs no extra call. A separate classifier (B-28's decision model) can replace it later without changing the stored shape.
- **Checked, never trusted.** `owasp` must be one of the ten ids (`A03:2021`, `a03` and `A3` are read as `A03`); `cwe` must be `CWE-` and 1 to 5 digits. Anything else becomes null and the finding is kept. The categories' names are ours (`OWASP_TOP_10` in `src/shared/types.rs`), never the model's text.
- `scan_secrets` findings are tagged `A07` (Identification and Authentication Failures, OWASP's home for hard-coded credentials) and `CWE-798`; known vulnerabilities in dependencies (decision 0025) `A06` and `CWE-1395`.
- `Finding` gains `owasp` and `cwe`, both serde-defaulted, so stored reviews load unchanged.

### Consequences

- Good: the reviewer is asked about each category by name; a review can be read as a security review; no extra model call.
- Bad: the default guidelines are longer (sent with every batch, so every request costs a little more); the reviewer may tag inconsistently, which is not measured yet (the evaluation set, B-01, will).

## More Information

OWASP Top 10 (2021): https://owasp.org/Top10/. Revisit when the decision model (B-28) can classify findings, or when the evaluation set shows the tags are unreliable.
