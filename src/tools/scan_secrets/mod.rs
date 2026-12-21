//! Tool: find secrets in added lines, and take them out.
//!
//! Its one job: look at every line a diff adds for things that look like
//! credentials (private keys, cloud and API tokens, a password or secret
//! assigned a literal), report each as a finding that never repeats the
//! value, and replace the value with `[REDACTED]` in the diff, so nothing
//! that looks like a secret is sent to a model or stored. In: the parsed
//! files. Out: findings; the files are changed in place. It calls no model.
//! Each line is searched again only after its last replacement, so it
//! cannot loop. `redact_lines` does the same to plain lines (unchanged code read as
//! context beyond the diff), reporting nothing. It is a pattern check: it misses secrets that look like ordinary text,
//! and flags test values that look like secrets.

mod scan;

pub use scan::{redact_lines, scan_and_redact, SOURCE};

use crate::shared::types::Material;

pub const CATEGORY: Material = Material::Code;
pub const NAME: &str = "Find and redact secrets in added lines";
