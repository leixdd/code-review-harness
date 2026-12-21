//! Tool: report known vulnerabilities in the dependencies a change adds.
//!
//! Its one job: read the packages a change adds or moves to a new version
//! from the dependency files it knows (`Cargo.lock`, `package-lock.json`
//! version 2 or 3, pinned `requirements*.txt`), from the diff's lines
//! alone, and report each known vulnerability the configured sources have
//! for them. In: the parsed files; the sources. Out: findings (one per
//! package and vulnerability, at most 50) and the sources that could not
//! be reached. It calls no model; each source is a few HTTPS requests.

mod extract;
mod scan;

pub use extract::{extract, is_dependency_file, Extracted, Found};
pub use scan::{scan, severity_for, Scan, MAX_FINDINGS, SOURCE};

use crate::shared::types::Material;

pub const CATEGORY: Material = Material::Code;
pub const NAME: &str = "Report known vulnerabilities in changed dependencies";
