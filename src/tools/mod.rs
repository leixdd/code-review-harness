//! Layer 2, the tools: one job each, one folder each (see docs/tools.md).
//! A tool uses the platform and the shared pieces, never another tool
//! (unless the pair is allowed in devtools/arch/layers.txt), the
//! configuration, the pipeline, a module or the server.
//!
//! This file is also the registry: every tool with its category, and the
//! tools that talk to a model, whose instruction files the run reads.

use crate::platform::prompts::Declaration;
use crate::shared::types::Material;

pub mod answer_reply;
pub mod calibrate_checks;
pub mod check_finding;
pub mod check_fix;
pub mod detect_stack;
pub mod estimate;
pub mod fetch_diff;
pub mod fetch_pull_request;
pub mod index_repository;
pub mod list_pull_requests;
pub mod match_findings;
pub mod match_learnings;
pub mod post_review;
pub mod read_context;
pub mod report;
pub mod review_changes;
pub mod scan_dependencies;
pub mod scan_secrets;
pub mod score_review;
pub mod split_diff;
pub mod summarize_changes;

/// Every tool: its folder, what it works on and its descriptive name, as
/// each declares them in its `mod.rs`; `docs/tools.md` lists the same.
pub const TOOLS: [(&str, Material, &str); 21] = [
    ("fetch_diff", fetch_diff::CATEGORY, fetch_diff::NAME),
    ("split_diff", split_diff::CATEGORY, split_diff::NAME),
    ("detect_stack", detect_stack::CATEGORY, detect_stack::NAME),
    ("scan_secrets", scan_secrets::CATEGORY, scan_secrets::NAME),
    ("scan_dependencies", scan_dependencies::CATEGORY, scan_dependencies::NAME),
    ("review_changes", review_changes::CATEGORY, review_changes::NAME),
    ("check_finding", check_finding::CATEGORY, check_finding::NAME),
    ("check_fix", check_fix::CATEGORY, check_fix::NAME),
    ("estimate", estimate::CATEGORY, estimate::NAME),
    ("report", report::CATEGORY, report::NAME),
    ("list_pull_requests", list_pull_requests::CATEGORY, list_pull_requests::NAME),
    ("fetch_pull_request", fetch_pull_request::CATEGORY, fetch_pull_request::NAME),
    ("post_review", post_review::CATEGORY, post_review::NAME),
    ("score_review", score_review::CATEGORY, score_review::NAME),
    ("calibrate_checks", calibrate_checks::CATEGORY, calibrate_checks::NAME),
    ("index_repository", index_repository::CATEGORY, index_repository::NAME),
    ("read_context", read_context::CATEGORY, read_context::NAME),
    ("match_findings", match_findings::CATEGORY, match_findings::NAME),
    ("match_learnings", match_learnings::CATEGORY, match_learnings::NAME),
    ("summarize_changes", summarize_changes::CATEGORY, summarize_changes::NAME),
    ("answer_reply", answer_reply::CATEGORY, answer_reply::NAME),
];

/// Every tool that talks to a model, in the order their files are read.
pub static MODEL_TOOLS: [&Declaration; 5] = [&review_changes::DECLARATION, &check_finding::DECLARATION, &match_learnings::DECLARATION, &summarize_changes::DECLARATION, &answer_reply::DECLARATION];

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn every_model_tool_has_its_files_and_a_readme() {
        for tool in MODEL_TOOLS {
            let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join(tool.home);
            assert!(dir.join("README.md").is_file(), "{} has no README.md", tool.folder);
            for f in tool.files {
                assert!(dir.join(f.name).is_file(), "{}", tool.path(f));
            }
        }
    }

    /// Every tool folder is listed here, and the tool map in docs/tools.md
    /// gives each the same category and name.
    #[test]
    fn every_tool_has_a_category_and_the_map_agrees() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/tools");
        let mut folders: Vec<String> =
            std::fs::read_dir(&dir).unwrap().flatten().filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        folders.sort();
        let mut listed: Vec<String> = TOOLS.iter().map(|(t, _, _)| t.to_string()).collect();
        listed.sort();
        assert_eq!(folders, listed);
        let map = include_str!("../../docs/tools.md");
        for (tool, category, name) in TOOLS {
            let row = map.lines().find(|l| l.starts_with(&format!("| `{tool}` "))).unwrap_or_else(|| panic!("{tool} has no row in docs/tools.md"));
            let cells: Vec<&str> = row.split('|').map(str::trim).collect();
            assert_eq!(cells[2], category.name(), "{tool}'s category in docs/tools.md");
            assert_eq!(cells[3], name, "{tool}'s name in docs/tools.md");
        }
    }
}
