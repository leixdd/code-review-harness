//! Tool: estimate what a review will cost before it runs.
//!
//! Its one job: from the size of each batch's request and the prices, say
//! what the review and the checks are expected to cost, and the most it
//! could cost if every request has to be asked three times. In: characters
//! per batch request, whether findings are checked, prices per million
//! tokens. Out: an `Estimate`. It calls no model. The figures are
//! assumptions until calibrated on real runs (see `cost.rs`).

mod cost;

pub use cost::{decision_check_input_tokens, estimate, estimate_with, review_output_tokens, CeilingEstimate, Estimate, CHARS_PER_TOKEN, CHECK_INPUT_TOKENS, CHECK_OUTPUT_TOKENS, FINDINGS_PER_BATCH, SUMMARY_OUTPUT_TOKENS};

use crate::shared::types::Material;

pub const CATEGORY: Material = Material::General;
pub const NAME: &str = "Estimate what a review will cost before it runs";
