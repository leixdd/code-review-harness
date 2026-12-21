//! Tool: write a review up as Markdown.
//!
//! Its one job: turn a finished `Review` into a report a person reads: how
//! the review ended, which guidelines it used, the findings by severity
//! with their checks, the likely false positives set apart, and everything
//! that was not reviewed with the reason. In: a `Review`. Out: Markdown. It
//! calls no model. A review that is not complete never reads as clean.

mod markdown;

pub use markdown::{headline, markdown};

use crate::shared::types::Material;

pub const CATEGORY: Material = Material::Text;
pub const NAME: &str = "Write a review up as Markdown";
