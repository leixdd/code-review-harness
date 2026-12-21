# trap-tests-in-the-same-change

A trap taken from a false positive on this repository's own pull requests (2026-12-21): the reviewer reported that a new function had no tests, when the same change added them in another file. Here `slugify` is added in `app/text/slug.py` and six tests for it in `tests/text/test_slug.py`, in the same diff. Reporting missing tests on the function is the false alarm.
