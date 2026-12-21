# rust-csv-export

A Rust CSV export written with four planted bugs, recreated from the first sample change the reviewer was tried on (2026-12-21): the SQL is built with `format!` from the customer name, the date is cut with a byte slice that panics on a shorter or non-ASCII value, the file is compressed through `sh -c` with the path (and so the customer name) in the command, and every write is an `unwrap` on I/O.
