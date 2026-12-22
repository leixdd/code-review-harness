//! The run's instructions: every model tool's files and the default
//! guidelines, read at the start of every run (see `platform::prompts`).

use super::guidelines::GUIDELINES;
use crate::platform::prompts::{Declaration, Prompts};
use crate::tools::MODEL_TOOLS;
use std::path::Path;

fn owners() -> Vec<&'static Declaration> {
    MODEL_TOOLS.iter().copied().chain([&GUIDELINES]).collect()
}

pub fn load(dir: &Path) -> Prompts {
    Prompts::load(dir, &owners())
}

/// `load`, with the owner's stored overrides of the default guidelines in
/// place of their files (`guidelines::apply`; none on the CLI).
pub fn load_with(dir: &Path, overrides: &std::collections::BTreeMap<String, String>) -> Prompts {
    let mut prompts = load(dir);
    super::guidelines::apply(&mut prompts, overrides);
    prompts
}

pub fn built_in() -> Prompts {
    Prompts::built_in(&owners())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// From a checkout, the default folder reads each owner's own files:
    /// the same text as built in, found in the source tree.
    #[test]
    fn the_committed_files_are_the_built_in_text() {
        let from_tree = load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("prompts"));
        assert!(from_tree.used.problems.is_empty(), "{:?}", from_tree.used.problems);
        assert!(from_tree.used.built_in.is_empty());
        assert_eq!(from_tree.used.from_folder.len(), 6 + 10 + 2 + 3 + 2 + 5, "the two context.md files, exact_fix.md, fix.md, match-learnings' three, summarize-changes' two and answer-reply's five included");
        assert_eq!(from_tree.used.fingerprint, built_in().used.fingerprint);
    }
}
