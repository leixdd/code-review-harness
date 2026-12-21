<!-- Added for Rust code. -->
- `unwrap`, `expect`, indexing and slicing that can panic on input the program does not control; arithmetic that can overflow or divide by zero.
- Errors discarded with `let _ =` or `.ok()` where the failure matters; error context lost on the way up.
- `unsafe` without a stated invariant; a lock held across an `.await` or a blocking call made on an async runtime.
- Clones, allocations or collects in a hot loop where a borrow would do.
- Programs started with a shell or with arguments built from input; paths joined from input without checking they stay inside the intended folder.
- Public types and functions that expose more than callers need.
