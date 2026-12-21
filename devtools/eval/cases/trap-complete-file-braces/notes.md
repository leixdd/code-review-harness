# trap-complete-file-braces

A trap taken from a false positive on this repository's own pull requests (2026-12-21): the reviewer claimed a file was missing a closing brace and would not compile, when the file was complete; braces inside strings and character literals (here `'{'`, `"a '{' with no '}'"`) had been counted as code. This file is whole and compiles. Reporting a missing brace or a compile failure is the false alarm.
