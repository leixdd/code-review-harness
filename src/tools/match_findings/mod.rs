//! Tool: say which findings of a new review an earlier review of the same
//! pull request already reported.
//!
//! Its one job: given the findings of a follow-up review (at the new head),
//! the findings of the earlier reviews (at the head they covered) and the
//! diff between the two heads when there is one, say for each new finding
//! whether it is the same as an earlier one, which earlier findings had
//! their line changed or removed by that diff, and where each earlier
//! finding is now. The rule is conservative: when unsure, a finding is new
//! (a repeat is a nuisance; a finding wrongly hidden is a miss). In: new
//! findings, earlier findings, `Changes` (the diff between the heads, or
//! unknown after a history rewrite). Out: `Matched`. Pure: no model, no
//! file, no network. Costs nothing.

mod matching;

pub use matching::{match_findings, similarity, Changes, Matched, Moved, NEAR_LINES, SAME_TITLE, SAME_TITLE_WITH_TAG, WIDE_LINES};

use crate::shared::types::Material;

pub const CATEGORY: Material = Material::Code;
pub const NAME: &str = "Match findings across two reviews of a pull request";
