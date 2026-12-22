//! The files no one-click fix is ever offered for, by their path: what
//! runs by itself, who may do what, what a tool is told, and what is
//! installed. A person in a hurry commits such a line without seeing what
//! it does, so a fix there is only described.

use crate::shared::exact_fix::FixDropped;
use crate::shared::sources::{check_path, skip_reason};

/// Folders, at any depth: pipelines, hooks, editors' tasks, agents'
/// instructions, and this reviewer's own guidelines.
const FOLDERS: [&str; 25] = [
    ".github", ".gitlab", ".gitea", ".forgejo", ".circleci", ".buildkite", ".woodpecker", ".semaphore", ".teamcity", ".azuredevops", ".azure-pipelines", ".tekton", ".drone", ".git", ".husky",
    ".githooks", ".vscode", ".idea", ".devcontainer", ".reviewer", ".claude", ".cursor", ".codex", ".opencode", ".aws",
];

/// File names, in any folder.
const NAMES: [&str; 42] = [
    "codeowners", "owners", "owners_aliases", ".travis.yml", "bitbucket-pipelines.yml", ".drone.yml", "appveyor.yml", ".appveyor.yml", "cloudbuild.yaml", "cloudbuild.yml", "buildspec.yml",
    "buildspec.yaml", "action.yml", "action.yaml", ".pre-commit-config.yaml", "lefthook.yml", "lefthook.yaml", ".gitattributes", ".gitmodules", ".gitconfig", ".npmrc", ".yarnrc", ".yarnrc.yml",
    ".pypirc", ".netrc", ".envrc", ".htaccess", ".htpasswd", "sudoers", "authorized_keys", "renovate.json", ".renovaterc", "claude.md", "agents.md", "gemini.md", ".cursorrules", ".mcp.json",
    ".bashrc", ".profile", ".zshrc", "crontab", "vercel.json",
];

/// Files that name packages to install, or scripts run on installing.
const PACKAGES: [&str; 18] = [
    "package.json", "cargo.toml", "pyproject.toml", "setup.py", "setup.cfg", "pipfile", "gemfile", "go.mod", "composer.json", "pom.xml", "build.gradle", "build.gradle.kts", "settings.gradle",
    "settings.gradle.kts", "packages.config", "deno.json", "deno.jsonc", "pubspec.yaml",
];

/// Why no fix is offered in this file, whatever it says; `None`: it may be.
pub fn refused(path: &str) -> Option<FixDropped> {
    if check_path(path).is_err() {
        return Some(FixDropped::ProtectedFile);
    }
    let lower = path.to_lowercase();
    let mut parts: Vec<&str> = lower.split('/').collect();
    let name = parts.pop().unwrap_or_default();
    let pipeline = name.contains("gitlab-ci") || name.starts_with("jenkinsfile") || name.starts_with("azure-pipelines");
    if parts.iter().any(|p| FOLDERS.contains(p)) || FOLDERS.contains(&name) || NAMES.contains(&name) || pipeline {
        return Some(FixDropped::ProtectedFile);
    }
    let requirements = name.starts_with("requirements") && (name.ends_with(".txt") || name.ends_with(".in"));
    if PACKAGES.contains(&name) || requirements || name.ends_with(".gemspec") || name.ends_with(".csproj") {
        return Some(FixDropped::PackageFile);
    }
    skip_reason(path).map(|_| FixDropped::GeneratedFile)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_runs_who_may_and_what_is_installed_is_never_offered() {
        use FixDropped::*;
        for (path, why) in [
            (".github/workflows/ci.yml", Some(ProtectedFile)),
            (".GitHub/workflows/ci.yml", Some(ProtectedFile)),
            ("sub/.github/CODEOWNERS", Some(ProtectedFile)),
            ("docs/CODEOWNERS", Some(ProtectedFile)),
            ("ci/template.gitlab-ci.yml", Some(ProtectedFile)),
            ("Jenkinsfile.release", Some(ProtectedFile)),
            (".reviewer/guidelines.md", Some(ProtectedFile)),
            (".husky/pre-commit", Some(ProtectedFile)),
            ("a/../.github/x.yml", Some(ProtectedFile)),
            ("a\\b.ts", Some(ProtectedFile)),
            ("packages/web/package.json", Some(PackageFile)),
            ("requirements-dev.txt", Some(PackageFile)),
            ("Cargo.lock", Some(GeneratedFile)),
            ("web/dist/app.js", Some(GeneratedFile)),
            ("app.min.js", Some(GeneratedFile)),
            ("src/github/api.ts", None),
            ("src/owners.ts", None),
            ("src/main.rs", None),
        ] {
            assert_eq!(refused(path), why, "{path}");
        }
    }
}
