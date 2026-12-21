# index_repository: index a repository's names and definitions

**Its one job:** List a repository's source files and find where each name is defined, and which files import which package, with plain line rules per language. No parser, no embeddings, no model (backlog B-02, decision 0027).

| | |
|---|---|
| Category | code |
| In | A source of files (`&dyn SourceFiles`, `src/shared/sources.rs`: a checkout, a git host's tree, a folder), a cache of each file's symbols by content id (`&dyn SymbolCache`, `src/shared/symbols.rs`), the limits (`Budget`: 5,000 files, 40 MB read). |
| Out | `index` → an `Index` (`shared::symbols`): `definitions(name)`, `enclosing(path, line)` (the innermost), `in_file(path)`, `importers(package)`, and `files_indexed`, `symbols`, `left_out`, `truncated`, `notes` (what the limits or a failed read left out, in words). An error only when the files cannot be listed at all. |
| Model | None. Reads each source file once; a file whose content id is in the cache is not read again. |
| Used by | `src/pipeline.rs`, stage `indexing`, before reviewing, when the context is on and the review has files to read. |

## How it works

- **Which files.** The listing's files that `shared::sources::wanted` keeps (a safe path, not a lock, secret-named, minified, vendored or build path, at most 400 KB) and whose extension is a language indexed: Rust (`.rs`), TypeScript and JavaScript (`.ts .tsx .js .jsx .mjs .cjs .mts .cts`), Python (`.py .pyi`). Others are not indexed. Sorted by path; over 5,000, the rest are left out and counted; past 40 MB read, the same. A file that cannot be read as text is counted as left out.
- **The cache.** Files with a content id (a git blob id) are looked up in the cache in one batch (`get_many`); the rest are read (`read_many`, 200 at a time: one `git cat-file --batch` for a checkout, eight requests at once for a git host), parsed, and put back in one batch (`put_many`). A cached symbol takes the path of the file it is found in again, so the same content under another path or in another repository is right.
- **Masking** (`mask.rs`). Each file is scanned with the text of strings and comments blanked (quotes kept, columns kept): Rust strings, raw strings, character literals (not lifetimes) and nested block comments; JavaScript strings and template literals; Python strings, triple-quoted strings and `#` comments. A brace, a keyword or a name inside them is never read as code. A JavaScript regular expression holding a quote or a brace can still mislead it.
- **Definitions** (`parse.rs`), by the first words of a masked line:
  - Rust: `fn`, `struct`, `union`, `enum`, `trait`, `type`, `const NAME:`, `static [mut] NAME:`, `mod`, `macro_rules! NAME`, after any of `pub`, `pub(…)`, `async`, `unsafe`, `default`, `extern "…"`, `const fn`; `impl<…> Trait for Type` and `impl<…> Type` as `impl` blocks named by the type (a place code is in, not a definition of the name). A `fn` inside an `impl` or a trait is a method.
  - TypeScript and JavaScript: `function [*] NAME`, `class`, `interface`, `type NAME =`/`<`, `enum`, `const enum`, `namespace`, after any of `export`, `default`, `declare`, `async`, `abstract`; `const|let|var NAME =` (or `:`) only at the top level (brace depth 0), a function when its value holds `=>` or `function`; a class's methods one level inside its body (`name(`, `name<`, `name = (…) =>`, after modifiers such as `static`, `async`, `get`, `private`).
  - Python: `def` and `async def` (a method directly inside a class), `class`, and top-level assignments (`NAME = …`, `NAME: type = …`); decorators above a `def` or `class` belong to it.
- **Where a block ends.** By matching braces on the masked text from the definition's line (parentheses and brackets tracked so a `{` inside them does not open the body); a `;` with nothing open ends a declaration without a body (`struct A;`, `fn f();` in a trait); a one-line `const` or `type` ends with its line when nothing is open. Python: the last line indented more than the `def` or `class`. A block is cut at 200 lines.
- **The signature.** The definition's lines up to the one that opens its body (at most 6), without a function's trailing `{`; a type keeps its brace. With decorators, from the first decorator.
- **Imports**, as `SymbolKind::Import` symbols named by the package: JavaScript's `import … from "x"`, `import "x"`, `require("x")`, `import("x")` (a scoped `@scope/name` kept whole, a sub-path cut, relative paths left out); Rust's `use x::…`, `extern crate x` and any path `x::` whose first part the file does not bind with a `use` or `mod` (`std`, `core`, `alloc`, `crate`, `self`, `super` left out); Python's `import x.y`, `from x.y import …` (relative imports left out).

## Limits

Text rules, not a parser: no scope, no types, no references or callers; macros that define items, code generated at build time and definitions spread oddly over lines are not seen. A name defined in several places is found everywhere it is defined; choosing among them is `read_context`'s job.
