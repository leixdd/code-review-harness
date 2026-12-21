# trap-awaited-through-a-variable

A trap taken from a false positive on this repository's own pull requests (2026-12-21): the reviewer reported a promise as not awaited when it was stored in a variable and awaited just below. Here the update and the audit write are started together and both awaited together two lines later (`await Promise.all([cancelling, auditing])`), so neither is left floating even when the other fails. Reporting either as not awaited is the false alarm.
