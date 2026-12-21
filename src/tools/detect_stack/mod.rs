//! Tool: detect the stacks a change is built on.
//!
//! Its one job: say which stacks (Next.js, React, JavaScript/TypeScript,
//! Rust, Python) a review concerns, so the right default guidelines are
//! used. In: the paths the diff touches and, when there is a checkout, the
//! text of its manifests (`package.json`, `Cargo.toml`, `pyproject.toml`,
//! `requirements.txt`), which the caller reads. Out: the stacks, most
//! specific last. It calls no model and reads no file itself.

mod detect;

pub use detect::{detect, Manifests};

use crate::shared::types::Material;

pub const CATEGORY: Material = Material::Code;
pub const NAME: &str = "Detect the stacks a change is built on";
