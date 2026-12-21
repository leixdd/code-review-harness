# trap-js-shadowed-import

A trap taken from a real false positive (2026-12-21, the harness reviewing its own page code): an imported `on(...)` is called in a function, and further down a `const on = ...` is declared inside a `try { }` block. The block's `on` is scoped to the block, so the earlier call uses the import; the reviewer reported a temporal-dead-zone ReferenceError. Reporting that is the false alarm; a note that the name shadows the import is fair and allowed. `repo/` holds the files after the change: the view, and the registry and API it imports (decision 0027).
