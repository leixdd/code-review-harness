//! Tool: index a repository's names and definitions.
//!
//! Its one job: list a repository's source files (Rust, TypeScript and
//! JavaScript with JSX and TSX, Python; nothing else), find where each name
//! is defined with plain line rules per language (functions, methods,
//! types, classes, constants, modules, macros, top-level variables; where
//! each block ends by brace matching, or by indentation for Python; the
//! lines that declare it), and note which files import which package. No
//! parser, no embeddings. In: a source of files (`shared::sources`), a
//! cache of each file's symbols by its content id, the limits. Out: an
//! `Index` (`shared::symbols`) and what it left out. It calls no model;
//! it reads every source file once, then only the files whose content is
//! new to the cache (decision 0027).

mod index;
mod mask;
mod parse;

pub use index::{cache_key, index, Budget, RULES_VERSION};
pub use mask::lang_of;
pub use parse::{parse, MAX_SYMBOL_LINES};

use crate::shared::types::Material;

pub const CATEGORY: Material = Material::Code;
pub const NAME: &str = "Index a repository's names and definitions";
