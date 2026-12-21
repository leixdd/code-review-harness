# clean-rust-config-refactor

A clean Rust refactor written for the set: three copies of read-parse-or-default with `expect` become one generic `setting` helper that returns a named `ConfigError`, the settings can be read from any lookup so they can be tested, and the one caller handles the error with a message and exit code 2. Behaviour is unchanged for valid input; a test covers the defaults and bad values. Nothing in it should be reported at minor or above.
