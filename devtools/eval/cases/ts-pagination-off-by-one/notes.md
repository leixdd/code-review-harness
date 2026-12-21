# ts-pagination-off-by-one

A TypeScript pagination helper moved from an offset to a 1-based page number, written with one planted off-by-one: the start is `page * pageSize` instead of `(page - 1) * pageSize`, so page 1 skips the first page of items and the last page is always empty. Recreated from the off-by-one sample used on 2026-12-21.
