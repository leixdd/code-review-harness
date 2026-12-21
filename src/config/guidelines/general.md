<!-- The default guidelines for every review, whatever the stack. -->
- Correctness first: off-by-one errors, wrong conditions, unhandled null or empty values, errors that are swallowed or ignored.
- Security: input that reaches a query, a shell, a file path, HTML or a URL without being checked; secrets in code or logs; missing authorisation checks on a new route or action.
- Data: writes that can be lost or applied twice, migrations that cannot be rolled back or that lock a large table, changes to a stored format without handling old data.
- Concurrency: shared state changed without protection, work that must happen together but can be interrupted between steps.
- Error handling: failures must reach someone (a caller, a log, a user); a retry must not repeat a side effect.
- Tests: a behaviour change with no test that would catch its regression is worth a "minor" finding; do not ask for tests of trivial code.
- Do not report formatting, naming taste or import order.
