use crate::shared::types::Stack;

/// The text of a checkout's manifests, where it has them.
#[derive(Debug, Clone, Default)]
pub struct Manifests {
    /// Every `package.json` found (a monorepo has several).
    pub package_jsons: Vec<String>,
    pub cargo_toml: bool,
    pub python: bool,
}

/// Whether `package.json` depends on `name` (in any dependency list).
fn depends_on(package_json: &str, name: &str) -> bool {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(package_json) else { return false };
    ["dependencies", "devDependencies", "peerDependencies"].iter().any(|k| v[k].get(name).is_some())
}

/// The stacks, in `Stack::ALL`'s order. Next.js implies React, and React
/// implies JavaScript/TypeScript: each adds its own guidelines to the ones
/// below it. Without manifests (a pasted diff) the paths decide.
pub fn detect(paths: &[&str], manifests: &Manifests) -> Vec<Stack> {
    let ext = |e: &str| paths.iter().any(|p| p.to_ascii_lowercase().ends_with(e));
    let named = |n: &str| paths.iter().any(|p| p.rsplit('/').next() == Some(n));
    let pkg = &manifests.package_jsons;
    let dep = |name: &str| pkg.iter().any(|p| depends_on(p, name));

    let next = dep("next") || paths.iter().any(|p| p.rsplit('/').next().is_some_and(|n| n.starts_with("next.config.")));
    let react = next || dep("react") || ext(".tsx") || ext(".jsx");
    let script = react || !pkg.is_empty() || [".ts", ".js", ".mjs", ".cjs"].iter().any(|e| ext(e)) || named("package.json");
    let rust = manifests.cargo_toml || ext(".rs") || named("Cargo.toml");
    let python = manifests.python || ext(".py") || named("pyproject.toml") || named("requirements.txt");

    let mut found = Vec::new();
    for (stack, on) in [(Stack::TypeScript, script), (Stack::React, react), (Stack::NextJs, next), (Stack::Rust, rust), (Stack::Python, python)] {
        if on {
            found.push(stack);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_next_app_is_next_react_and_typescript() {
        let m = Manifests { package_jsons: vec![r#"{"dependencies": {"next": "15", "react": "19"}}"#.into()], ..Manifests::default() };
        assert_eq!(detect(&["app/page.tsx"], &m), [Stack::TypeScript, Stack::React, Stack::NextJs]);
        let m = Manifests { package_jsons: vec![r#"{"dependencies": {"react": "19"}}"#.into()], ..Manifests::default() };
        assert_eq!(detect(&["src/App.jsx"], &m), [Stack::TypeScript, Stack::React]);
    }

    #[test]
    fn without_manifests_the_paths_decide() {
        let none = Manifests::default();
        assert_eq!(detect(&["src/lib.rs", "README.md"], &none), [Stack::Rust]);
        assert_eq!(detect(&["web/next.config.mjs"], &none), [Stack::TypeScript, Stack::React, Stack::NextJs]);
        assert_eq!(detect(&["api/main.py", "ui/Button.tsx"], &none), [Stack::TypeScript, Stack::React, Stack::Python]);
        assert!(detect(&["docs/notes.md"], &none).is_empty());
    }
}
