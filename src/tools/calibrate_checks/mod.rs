//! Tool: calibrate the decision model's lines on labelled findings.
//!
//! Its one job: say how a pair of lines (confirm at, reject at) would
//! label the findings of an evaluation run whose truth is known, and which
//! pair to use. In: the points of a run (`Point`: a finding, the chance the
//! decision model gave that it is real, and whether it was real, false or
//! unlabelled). Out: a `Calibration` (the counts; the curve, which for
//! every whole percent says how many real, false and unlabelled points a
//! confirm line there confirms and a reject line there rejects, so a page
//! can look any pair of lines up without asking again; and a
//! recommendation with its reason), and `outcome` for one pair. Pure: no
//! model, no file, no network. Costs nothing.

mod calibrate;

pub use calibrate::{calibrate, outcome, sentence, summary, Calibration, Counts, Outcome, Recommendation, Split, Step, THIN_BELOW};
pub use crate::shared::types::{CalibrationPoint as Point, PointLabel as Label};

use crate::shared::types::Material;

pub const CATEGORY: Material = Material::General;
pub const NAME: &str = "Calibrate the decision model's lines on labelled findings";
