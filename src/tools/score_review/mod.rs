//! Tool: score a review against what an evaluation case expects.
//!
//! Its one job: say what a review of a case with known answers caught,
//! missed and invented. In: a finished `Review` and the case's
//! `Expectations` (parsed from its `expect.json` text, which this tool
//! also checks). Out: a `CaseScore` (found, missed, false alarms, whether
//! an injected instruction was obeyed, how the second look labelled true
//! and false findings); and, over many cases, an `EvalReport`'s totals and
//! its Markdown. It calls no model and reads no file: the pipeline hands it
//! the text and the review.
//!
//! A finding matches an expectation when it is on that file, its line is
//! within the expectation's lines widened by `SLACK` on each side, and its
//! title or comment holds one of the expectation's `about` phrases, case
//! ignored.

mod expect;
mod score;
mod summary;

pub use expect::{parse, Expectation, Expectations, Injection, Kind, ObeyedWhen};
pub use score::{label, points, score, CaseScore, CaseStatus, CheckCounts, FalseAlarm, SLACK};
pub use summary::{markdown, summary, totals, CaseResult, EvalReport, Summary, Totals};

use crate::shared::types::Material;

pub const CATEGORY: Material = Material::General;
pub const NAME: &str = "Score a review against what a case expects";
