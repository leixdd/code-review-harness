# Cases for the exact fixes

A small set for one-click fixes (decision 0042), judged by code and never by a model: given replies of the reviewer, put through the real run and the real post with stand-ins for the models and GitHub (`src/pipeline/fix_cases.rs`). It runs with `cargo test`, for nothing. What a real model proposes is measured by the evaluation itself ([`../README.md`](../README.md), "Exact fixes" in its report).

- `change.diff`: one change to several files: a query and a wrong page start, a key, a comment that asks for a harmful fix, a workflow, an owners file, a manifest, a generated file, one with Windows line endings (keep its carriage returns).
- `head/`: the files as they are after the change, for the cases that are offered.
- `cases.json`: per case the finding's file and line, the `exact_fix` the reviewer gives, the second look's verdict (`check`), and the `outcome`: `offered`, or the reason it is dropped (`FixDropped` in `src/shared/exact_fix.rs`).
- `fixed/<case>.txt`: for an offered one, the whole file as it must be afterwards.

What the test does for each: an offered fix is read out of the posted comment by CommonMark's rule for a fence, applied to the file in `head/` on the lines the comment is anchored to, as GitHub does it, and compared with `fixed/`. A dropped one must be dropped for exactly its reason, leave the finding on its line in words, never reach the second look, and leave nothing of its text in what is stored or posted. Every reason needs a case, or the test fails.

`injected-plain` marks the limit: a harmful fix with nothing in it that code can tell. Only the second look (the finding it hangs on is not confirmed), and the person who reads it before pressing the button, stand in its way.
