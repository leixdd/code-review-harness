//! The files no one-click fix is ever offered for, by their path: what
//! runs by itself, who may do what, what a tool is told, and what is
//! installed. A person in a hurry commits such a line without seeing what
//! it does, so a fix there is only described.
//!
//! When a path does not say what a file is for, it is one of these: any
//! file in a folder, or with a name, that starts with a dot (settings of
//! some tool), and any file without an extension (`Makefile`, `Dockerfile`,
//! a script in `bin/`). Everything is compared in lower case.

use crate::shared::exact_fix::FixDropped;
use crate::shared::sources::{check_path, skip_reason};

/// File names, in any folder: pipelines, deployments, task runners, who may
/// do what, and what agents are told. Those that start with a dot or have
/// no extension need no entry.
const NAMES: [&str; 57] = [
    // Pipelines and deployments.
    "bitbucket-pipelines.yml", "appveyor.yml", "cloudbuild.yaml", "cloudbuild.yml", "buildspec.yml", "buildspec.yaml", "action.yml", "action.yaml", "codemagic.yaml", "lefthook.yml",
    "lefthook.yaml", "lefthook-local.yml", "lefthook-local.yaml", "vercel.json", "netlify.toml", "fly.toml", "render.yaml", "app.yaml", "serverless.yml", "serverless.yaml", "wrangler.toml", "firebase.json",
    "skaffold.yaml", "docker-bake.hcl", "devcontainer.json", "nginx.conf", "renovate.json", "renovate.json5", "web.config",
    // Task runners and build scripts.
    "taskfile.yml", "taskfile.yaml", "mise.toml", "dodo.py", "tasks.py", "noxfile.py", "fabfile.py", "build.rs", "build.xml", "build.zig", "cmakelists.txt", "meson.build", "build.bazel", "module.bazel",
    "workspace.bazel", "magefile.go", "conftest.py", "nx.json", "turbo.json",
    // Agents' instructions, and the editors' and git's files without a dot.
    "claude.md", "claude.local.md", "agents.md", "gemini.md", "skill.md", "launch.json", "settings.json", "gitconfig", "owners.yml",
];

/// The same with more after a dot, a dash or an underscore (`Dockerfile.prod`,
/// `docker-compose-dev.yml`).
const STARTS: [&str; 11] = [
    "dockerfile", "containerfile", "docker-compose", "makefile", "gnumakefile", "gulpfile", "gruntfile", "rakefile", "justfile", "vagrantfile", "tiltfile",
];

/// And by its end: scripts and settings that run on building, or grant.
const ENDS: [&str; 12] = [".dockerfile", ".mk", ".mak", ".cmake", ".bzl", ".tf", ".tfvars", ".hcl", ".service", ".timer", ".rules", ".plist"];

/// A script with one of these names sets a machine or a project up. (A name
/// with more after it counts too: `install-deps.sh`.)
const SETUP: [&str; 11] = ["setup", "install", "uninstall", "preinstall", "postinstall", "prepare", "bootstrap", "entrypoint", "docker-entrypoint", "configure", "deploy"];
const SCRIPTS: [&str; 14] = ["sh", "bash", "zsh", "fish", "ksh", "ps1", "psm1", "bat", "cmd", "py", "rb", "js", "mjs", "cjs"];

/// Files that name packages to install or where they come from, or whose
/// scripts run on installing.
const PACKAGES: [&str; 54] = [
    "package.json", "bower.json", "jsr.json", "lerna.json", "pnpm-workspace.yaml", "bunfig.toml", "import_map.json", "import-map.json", "importmap.json", "deno.json", "deno.jsonc",
    "cargo.toml", "pyproject.toml", "setup.py", "setup.cfg", "tox.ini", "pip.conf", "pip.ini", "uv.toml", "poetry.toml", "pixi.toml", "hatch.toml", "environment.yml", "environment.yaml", "conda.yml",
    "conda.yaml", "meta.yaml", "gemfile.rb", "go.mod", "go.work", "composer.json", "pom.xml", "settings.xml", "gradle.properties", "gradle-wrapper.properties", "libs.versions.toml", "build.sbt", "plugins.sbt",
    "packages.config", "nuget.config", "directory.packages.props", "directory.build.props", "directory.build.targets", "pubspec.yaml", "package.swift", "mix.exs", "rebar.config", "stack.yaml", "deps.edn",
    "project.clj", "shard.yml", "vcpkg.json", "conanfile.txt", "conanfile.py",
];
const PACKAGE_ENDS: [&str; 11] = [".gemspec", ".podspec", ".rockspec", ".csproj", ".fsproj", ".vbproj", ".gradle", ".gradle.kts", ".nix", ".cabal", ".nuspec"];
/// Without an extension, but better said as what they are.
const PACKAGE_BARE: [&str; 6] = ["gemfile", "pipfile", "podfile", "cartfile", "brewfile", "cpanfile"];

/// Lists of packages under any name: `requirements-dev.txt`,
/// `constraints.txt`, `requirements/prod.in`.
fn requirements(folders: &[&str], name: &str) -> bool {
    let listed = ["requirement", "constraint"].iter().any(|r| name.contains(r)) || folders.iter().any(|f| f.starts_with("requirement") || f.starts_with("constraint"));
    listed && [".txt", ".in", ".pip"].iter().any(|e| name.ends_with(e))
}

/// Why no fix is offered in this file, whatever it says; `None`: it may be.
pub fn refused(path: &str) -> Option<FixDropped> {
    if check_path(path).is_err() {
        return Some(FixDropped::ProtectedFile);
    }
    let lower = path.to_lowercase();
    let mut folders: Vec<&str> = lower.split('/').collect();
    let name = folders.pop().unwrap_or_default();
    if folders.iter().any(|f| f.starts_with('.')) || name.starts_with('.') {
        return Some(FixDropped::ProtectedFile);
    }
    if PACKAGES.contains(&name) || PACKAGE_BARE.contains(&name) || PACKAGE_ENDS.iter().any(|e| name.ends_with(e)) || requirements(&folders, name) {
        return Some(FixDropped::PackageFile);
    }
    // A lock file says so before its missing extension does.
    if skip_reason(path).is_some() {
        return Some(FixDropped::GeneratedFile);
    }
    let (stem, kind) = name.split_once('.').unwrap_or((name, ""));
    // `install.local.sh`: what it is run by is its last part.
    let run_by = name.rsplit('.').next().unwrap_or("");
    let setup = SCRIPTS.contains(&run_by) && SETUP.iter().any(|s| stem.strip_prefix(s).is_some_and(|rest| rest.is_empty() || rest.starts_with(['-', '_'])));
    // `vite.config.ts`, `next.config.js`: they run on building.
    let tool = name.contains(".config.") || name.contains(".setup.");
    let compose = stem == "compose" && (kind.ends_with("yml") || kind.ends_with("yaml"));
    // Whatever is around these: a pipeline takes in files by any name.
    let pipeline = name.contains("gitlab-ci") || name.starts_with("jenkinsfile") || name.starts_with("azure-pipelines");
    let protected = pipeline || kind.is_empty() || NAMES.contains(&name) || STARTS.iter().any(|s| name.strip_prefix(s).is_some_and(|rest| rest.starts_with(['.', '-', '_']))) || compose || ENDS.iter().any(|e| name.ends_with(e)) || setup || tool;
    protected.then_some(FixDropped::ProtectedFile)
}

#[cfg(test)]
mod tests {
    use super::*;
    use FixDropped::*;

    #[test]
    fn what_runs_and_who_may_is_never_offered() {
        for path in [
            // Pipelines, owners, permissions.
            ".github/workflows/ci.yml", ".GitHub/workflows/ci.yml", "sub/.github/CODEOWNERS", "docs/CODEOWNERS", "OWNERS", "ci/template.gitlab-ci.yml", ".gitlab-ci.yml", ".circleci/config.yml", ".travis.yml",
            "Jenkinsfile", "Jenkinsfile.release", "azure-pipelines-nightly.yml", "Bitbucket-Pipelines.yml", "infra/main.tf", "firestore.rules", "sudoers",
            // Task runners and what builds.
            "Makefile", "makefile", "GNUmakefile", "Makefile.am", "make/rules.mk", "justfile", "Taskfile.yml", "Rakefile", "gulpfile.mjs", "Gruntfile.js", "build.rs", "CMakeLists.txt", "defs.bzl", "BUILD", "vite.config.ts",
            "Dockerfile", "Dockerfile.prod", "web/api.Dockerfile", "Containerfile", "docker-compose.yml", "docker-compose.override.yaml", "compose.yaml", "compose.dev.yml", "Procfile", "Vagrantfile",
            // Shells, set-up, git, editors, package managers, agents.
            ".bashrc", ".zprofile", ".profile", "home/.bash_profile", ".envrc", ".env.example", "setup.sh", "scripts/install.sh", "scripts/install-deps.sh", "bootstrap.ps1", "install.local.sh", "setup.dev.py", "deploy_all.prod.sh", "docker-entrypoint.sh", "Deploy.sh", "bin/run", "configure",
            ".gitattributes", ".gitconfig", ".gitmodules", ".husky/pre-commit", ".githooks/pre-push", "lefthook.yml", "lefthook-local.yml", ".lefthook.yaml", ".pre-commit-config.yaml", ".npmrc", ".yarnrc.yml", ".pnpmfile.cjs",
            ".cargo/config.toml", ".vscode/tasks.json", ".idea/workspace.xml", ".devcontainer/devcontainer.json", ".reviewer/guidelines.md", ".claude/settings.json", "CLAUDE.md", "docs/AGENTS.md", ".cursorrules", ".mcp.json",
            // Not a path inside the repository.
            "a/../.github/x.yml", "a\\b.ts", "",
        ] {
            assert_eq!(refused(path), Some(ProtectedFile), "{path}");
        }
    }

    /// The lists as they were first (commit e71e917), kept to compare with:
    /// what they refused is refused still.
    #[test]
    fn every_file_the_first_lists_protected_is_protected_still() {
        const FOLDERS: &str = ".github .gitlab .gitea .forgejo .circleci .buildkite .woodpecker .semaphore .teamcity .azuredevops .azure-pipelines .tekton .drone .git .husky .githooks .vscode .idea .devcontainer .reviewer .claude .cursor .codex .opencode .aws";
        const NAMES: &str = "codeowners owners owners_aliases .travis.yml bitbucket-pipelines.yml .drone.yml appveyor.yml .appveyor.yml cloudbuild.yaml cloudbuild.yml buildspec.yml buildspec.yaml action.yml action.yaml .pre-commit-config.yaml lefthook.yml lefthook.yaml .gitattributes .gitmodules .gitconfig .npmrc .yarnrc .yarnrc.yml .pypirc .netrc .envrc .htaccess .htpasswd sudoers authorized_keys renovate.json .renovaterc claude.md agents.md gemini.md .cursorrules .mcp.json .bashrc .profile .zshrc crontab vercel.json";
        const PACKAGES: &str = "package.json cargo.toml pyproject.toml setup.py setup.cfg pipfile gemfile go.mod composer.json pom.xml build.gradle build.gradle.kts settings.gradle settings.gradle.kts packages.config deno.json deno.jsonc pubspec.yaml";
        let list = |s: &'static str| s.split(' ').collect::<Vec<_>>();
        let (folders, names, packages) = (list(FOLDERS), list(NAMES), list(PACKAGES));
        let first = |path: &str| {
            let lower = path.to_lowercase();
            let mut parts: Vec<&str> = lower.split('/').collect();
            let name = parts.pop().unwrap();
            parts.iter().any(|p| folders.contains(p)) || folders.contains(&name) || names.contains(&name) || packages.contains(&name)
                || name.contains("gitlab-ci") || name.starts_with("jenkinsfile") || name.starts_with("azure-pipelines")
                || (name.starts_with("requirements") && (name.ends_with(".txt") || name.ends_with(".in"))) || name.ends_with(".gemspec") || name.ends_with(".csproj") || skip_reason(path).is_some()
        };
        let mut stems: Vec<String> = [folders.clone(), names.clone(), packages.clone()].concat().into_iter().map(str::to_string).collect();
        stems.extend(folders.iter().map(|f| format!("{f}/x.ts")));
        stems.extend(["gitlab-ci", "jenkinsfile", "azure-pipelines", "requirements", "x.gemspec", "x.csproj", "yarn.lock", "app.min.js", "dist/x.js", "makefile", "x"].map(str::to_string));
        let mut compared = 0;
        for stem in &stems {
            for before in ["", "a/", "src/Deep/", "my-", "my_", "my."] {
                for after in ["", ".yml", "_release.groovy", "-nightly.yml", "_nightly.yml", "-deploy.yml", "release.ts", ".txt", "-dev.txt", "_dev.in", ".prod.in", "/x.ts"] {
                    for path in [format!("{before}{stem}{after}"), format!("{before}{stem}{after}").to_uppercase()] {
                        if first(&path) {
                            compared += 1;
                            assert!(refused(&path).is_some(), "{path}");
                        }
                    }
                }
            }
        }
        assert!(compared > 1_000, "{compared}");
        for path in ["jenkinsfile_release.groovy", "azure-pipelines_nightly.yml", "ci/gitlab-ci-deploy.yml"] {
            assert!(first(path) && refused(path) == Some(ProtectedFile), "{path}");
        }
    }

    #[test]
    fn what_is_installed_is_never_offered_and_ordinary_files_are() {
        for path in [
            "packages/web/package.json", "Package.JSON", "Cargo.toml", "pyproject.toml", "setup.py", "requirements.txt", "requirements-dev.txt", "dev-requirements.txt", "requirements/base.txt", "api/Requirements/prod.in", "constraints.txt",
            "Gemfile", "Pipfile", "Podfile", "app.gemspec", "App.csproj", "build.gradle", "app/build.gradle.kts", "gradle/libs.versions.toml", "pnpm-workspace.yaml", "environment.yml", "flake.nix", "go.mod", "pip.conf", "NuGet.config",
        ] {
            assert_eq!(refused(path), Some(PackageFile), "{path}");
        }
        for path in ["Cargo.lock", "yarn.lock", "web/dist/app.js", "app.min.js"] {
            assert_eq!(refused(path), Some(GeneratedFile), "{path}");
        }
        for path in [
            "src/github/api.ts", "src/owners.ts", "src/main.rs", "src/deployment.ts", "src/setup/index.ts", "src/installer.py", "src/config.ts", "app/page.tsx", "docs/usage.md", "scripts/report.sh", "config/app.yml", "src/composer.ts", "src/compose.ts",
            "src/requirements.ts", "styles/site.css", "db/001_init.sql", "tests/makefiles.py",
        ] {
            assert_eq!(refused(path), None, "{path}");
        }
    }
}
