# The default review guidelines

One file per stack, plus `general.md`, which every review gets. A review uses these only when it was given no guidelines and the repository has none of its own (`.reviewer/guidelines.md`, read from the base revision). Then it uses `general.md` plus the file of each stack detected (a Next.js app gets general, typescript, react and nextjs), and the report says so.

Edit a file to change the default for every repository; it applies to the next review without a rebuild. Each is a plain bullet list, sent as written (comments removed). Adding a stack: a `Stack` variant in `src/shared/types.rs`, its detection in `src/tools/detect_stack/`, its file here and its entry in `src/config/guidelines.rs`. This file is never sent to a model.
