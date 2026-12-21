//! The dependencies a change adds to a manifest (`package.json`,
//! `Cargo.toml`, `requirements*.txt`, `pyproject.toml`), and the name code
//! imports each by.

use crate::shared::types::{DiffFile, LineKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ecosystem {
    Npm,
    Cargo,
    Pip,
}

/// The manifest a path is, by its file name.
pub fn manifest(path: &str) -> Option<Ecosystem> {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    match name.as_str() {
        "package.json" => Some(Ecosystem::Npm),
        "cargo.toml" => Some(Ecosystem::Cargo),
        "pyproject.toml" => Some(Ecosystem::Pip),
        n if n.starts_with("requirements") && n.ends_with(".txt") => Some(Ecosystem::Pip),
        _ => None,
    }
}

/// The names code imports a package by.
pub fn import_names(package: &str, eco: Ecosystem) -> Vec<String> {
    match eco {
        Ecosystem::Npm => vec![package.to_string()],
        Ecosystem::Cargo => vec![package.replace('-', "_")],
        Ecosystem::Pip => {
            let base = package.to_ascii_lowercase().replace(['-', '.'], "_");
            let mut out = vec![base.clone()];
            if let Some(rest) = base.strip_prefix("py").filter(|r| r.len() > 2) {
                out.push(rest.trim_start_matches('_').to_string());
            }
            out
        }
    }
}

/// Manifest keys that are never a dependency.
const NOT_DEPS: [&str; 26] = [
    "name", "version", "description", "main", "module", "types", "typings", "type", "license", "private", "node", "npm", "yarn", "pnpm", "edition", "authors", "readme",
    "repository", "homepage", "documentation", "rust-version", "publish", "resolver", "python", "requires-python", "build",
];

/// A value that can only be a version range: a number, a range operator, or
/// one of the protocols only dependencies use. Used where the hunk does not
/// show the section a line is in, so it must not take a URL (`"url":
/// "https://…"`) or a script (`"dev": "next dev"`) for one.
fn version_like(v: &str) -> bool {
    let v = v.trim().trim_start_matches(['"', '\'']);
    v.starts_with(|c: char| c.is_ascii_digit() || "^~*><=".contains(c)) || ["workspace:", "npm:", "file:", "link:"].iter().any(|p| v.starts_with(p))
}

/// A requirement written as a string (`"httpx>=0.27"`): its package name,
/// when it looks like one (no spaces or `::`, which classifiers have).
fn requirement(spec: &str) -> Option<String> {
    let spec = spec.trim_end_matches([',', '"', '\'']).trim();
    if spec.contains("::") || spec.split(['<', '>', '=', '!', '~', ';', '[', '@']).next().is_some_and(|n| n.trim().contains(' ')) {
        return None;
    }
    let name: String = spec.chars().take_while(|c| c.is_ascii_alphanumeric() || "._-".contains(*c)).collect();
    (!name.is_empty() && name.starts_with(|c: char| c.is_ascii_alphabetic())).then_some(name)
}

/// The dependencies added on `file`'s added lines, each with its line,
/// read with the section the hunk shows each line in when it shows one.
pub fn added(file: &DiffFile, eco: Ecosystem) -> Vec<(String, u32)> {
    let mut out: Vec<(String, u32)> = Vec::new();
    for hunk in &file.hunks {
        // None: the hunk does not show which section a line is in.
        let mut in_deps: Option<bool> = None;
        // pyproject.toml: whether the array a line is in lists dependencies.
        let mut in_array: Option<bool> = None;
        for l in hunk.lines.iter().filter(|l| l.kind != LineKind::Removed) {
            let t = l.text.trim();
            let found: Option<String> = match eco {
                Ecosystem::Npm => {
                    if let Some(key) = t.strip_prefix('"').and_then(|r| r.split_once('"')).filter(|(_, rest)| rest.trim_start().starts_with(':') && rest.trim_end().ends_with('{')).map(|(k, _)| k) {
                        in_deps = Some(key.to_ascii_lowercase().ends_with("dependencies"));
                        None
                    } else if t.starts_with('}') {
                        in_deps = Some(false);
                        None
                    } else {
                        t.strip_prefix('"').and_then(|r| r.split_once('"')).and_then(|(k, rest)| {
                            let value = rest.trim_start().strip_prefix(':')?.trim();
                            let dep = match in_deps {
                                Some(on) => on && value.starts_with('"'),
                                None => version_like(value) && !NOT_DEPS.contains(&k),
                            };
                            dep.then(|| k.to_string())
                        })
                    }
                }
                Ecosystem::Cargo | Ecosystem::Pip if t.starts_with('[') => {
                    let header = t.trim_matches(['[', ']']).to_ascii_lowercase();
                    in_array = Some(false);
                    match header.split_once("dependencies.") {
                        // `[dependencies.serde]` names one; its keys (version,
                        // features) are its settings, not dependencies.
                        Some((_, name)) => {
                            in_deps = Some(false);
                            (l.kind == LineKind::Added && eco == Ecosystem::Cargo).then(|| name.to_string())
                        }
                        None => {
                            in_deps = Some(header.contains("dependencies"));
                            None
                        }
                    }
                }
                Ecosystem::Cargo => t.split_once('=').and_then(|(k, v)| {
                    let k = k.trim().split('.').next().unwrap_or("").trim_matches('"');
                    let v = v.trim();
                    let dep = match in_deps {
                        Some(on) => on,
                        None => (version_like(v) || v.starts_with('{')) && !NOT_DEPS.contains(&k),
                    };
                    (dep && !k.is_empty() && !k.starts_with('#')).then(|| k.to_string())
                }),
                Ecosystem::Pip if file.path.to_ascii_lowercase().ends_with(".txt") => {
                    let name: String = t.chars().take_while(|c| c.is_ascii_alphanumeric() || "._-".contains(*c)).collect();
                    (!name.is_empty() && !t.starts_with('#') && !t.starts_with('-')).then_some(name)
                }
                Ecosystem::Pip => {
                    if let Some(spec) = t.strip_prefix('"').or_else(|| t.strip_prefix('\'')) {
                        // An entry of an array: only one that lists dependencies
                        // (`dependencies = [`, or any array under
                        // `[project.optional-dependencies]`); when the hunk does
                        // not show which, only what reads as a requirement.
                        match in_array {
                            Some(true) | None => requirement(spec),
                            Some(false) => None,
                        }
                    } else if t.starts_with(']') {
                        in_array = Some(false);
                        None
                    } else if let Some((k, v)) = t.split_once('=') {
                        let k = k.trim().trim_matches('"');
                        if v.trim_start().starts_with('[') {
                            let lists = k == "dependencies" || in_deps == Some(true);
                            in_array = Some(lists && !v.contains(']'));
                            None
                        } else if in_deps == Some(true) {
                            // Poetry's `name = "^1.0"` under a dependencies table.
                            Some(k.to_string()).filter(|k| !k.is_empty() && !NOT_DEPS.contains(&k.as_str()))
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                }
            };
            if let (Some(name), LineKind::Added, Some(n)) = (found, l.kind, l.new) {
                if !name.is_empty() && !out.iter().any(|(d, _)| *d == name) {
                    out.push((name, n));
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::types::{DiffLine, FileStatus, Hunk};

    fn file(path: &str, lines: &[(LineKind, &str)]) -> DiffFile {
        let mut n = 0;
        let lines = lines
            .iter()
            .map(|(k, t)| {
                if *k != LineKind::Removed {
                    n += 1;
                }
                DiffLine { kind: *k, old: None, new: (*k != LineKind::Removed).then_some(n), text: t.to_string() }
            })
            .collect();
        DiffFile { path: path.into(), old_path: None, status: FileStatus::Modified, binary: false, hunks: vec![Hunk { old_start: 1, new_start: 1, header: String::new(), lines }] }
    }

    #[test]
    fn added_dependencies_are_read_per_manifest() {
        use LineKind::{Added as A, Context as C};
        let pkg = file(
            "packages/forms/package.json",
            &[(A, "{"), (A, "  \"name\": \"@acme/forms\","), (A, "  \"version\": \"0.1.0\","), (A, "  \"dependencies\": {"), (A, "    \"zod\": \"^3.24.1\","), (A, "    \"@hookform/resolvers\": \"^3.9.1\""), (A, "  },"), (A, "  \"engines\": {"), (A, "    \"node\": \">=18\""), (A, "  }"), (A, "}")],
        );
        assert_eq!(added(&pkg, Ecosystem::Npm), [("zod".to_string(), 5), ("@hookform/resolvers".to_string(), 6)]);
        // A hunk that shows no section: the value must look like a version.
        let part = file("package.json", &[(C, "    \"react\": \"^19.0.0\","), (A, "    \"lodash\": \"4.17.21\","), (A, "    \"title\": \"Shop\",")]);
        assert_eq!(added(&part, Ecosystem::Npm), [("lodash".to_string(), 2)]);
        let cargo = file("Cargo.toml", &[(C, "[package]"), (C, "name = \"x\""), (A, "edition = \"2021\""), (C, "[dependencies]"), (A, "serde-json = \"1\""), (A, "tokio = { version = \"1\", features = [\"rt\"] }"), (A, "[dependencies.rand]")]);
        assert_eq!(added(&cargo, Ecosystem::Cargo).iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["serde-json", "tokio", "rand"]);
        let req = file("requirements-dev.txt", &[(A, "requests==2.31.0"), (A, "# a comment"), (A, "-r base.txt"), (A, "PyYAML>=6")]);
        assert_eq!(added(&req, Ecosystem::Pip).iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["requests", "PyYAML"]);
        let py = file("pyproject.toml", &[(C, "dependencies = ["), (A, "    \"httpx>=0.27\",")]);
        assert_eq!(added(&py, Ecosystem::Pip)[0].0, "httpx");
        // Other arrays are not dependencies; optional ones are.
        let py = file(
            "pyproject.toml",
            &[(A, "classifiers = ["), (A, "    \"Programming Language :: Python\","), (A, "    \"typing-extras\","), (A, "]"), (A, "[build-system]"), (A, "requires = [\"setuptools\"]"), (A, "[project.optional-dependencies]"), (A, "dev = ["), (A, "    \"pytest>=8\","), (A, "]")],
        );
        assert_eq!(added(&py, Ecosystem::Pip).iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["pytest"]);
        // Unknown array: only a requirement-shaped entry.
        let py = file("pyproject.toml", &[(A, "    \"Programming Language :: Python\","), (A, "    \"rich>=13\",")]);
        assert_eq!(added(&py, Ecosystem::Pip).iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["rich"]);
        // A `[dependencies.<name>]` table's keys are its settings.
        let cargo = file("Cargo.toml", &[(A, "[dependencies.rand]"), (A, "version = \"0.8\""), (A, "features = [\"small_rng\"]"), (A, "default-features = false")]);
        assert_eq!(added(&cargo, Ecosystem::Cargo).iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["rand"]);
        // No section shown: a URL or a script is no version.
        let part = file("package.json", &[(A, "    \"url\": \"https://github.com/acme/x\","), (A, "    \"dev\": \"next dev\","), (A, "    \"zod\": \"^3.24.1\",")]);
        assert_eq!(added(&part, Ecosystem::Npm).iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["zod"]);
        assert_eq!((manifest("a/Cargo.toml"), manifest("requirements.txt"), manifest("src/x.ts")), (Some(Ecosystem::Cargo), Some(Ecosystem::Pip), None));
        assert_eq!(import_names("serde-json", Ecosystem::Cargo), ["serde_json"]);
        assert_eq!(import_names("PyYAML", Ecosystem::Pip), ["pyyaml", "yaml"]);
    }
}
