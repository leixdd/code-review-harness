//! Layer 1, shared: plain data every tool may use, running git, a git
//! host's API, and the sources of known vulnerabilities.

pub mod git;
pub mod github;
pub mod types;
pub mod vulns;
