//! Layer 5, the modules: the features the team uses, one folder each (see
//! `docs/modules.md`). Each owns its routes, handlers, JSON, queries,
//! migrations and web page. A module never imports another.
pub mod code_reviewer;
pub mod insights;
pub mod costs;
pub mod guidelines;
pub mod learnings;
pub mod notifications;
pub mod accounts;
