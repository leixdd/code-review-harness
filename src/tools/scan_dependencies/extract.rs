use crate::shared::types::{DiffFile, LineKind};
use crate::shared::vulns::{Package, CRATES_IO, NPM, PYPI};

/// What a diff's dependency files give: the packages to look up, and per
/// file how many packages it added but could not tell the origin of.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Extracted {
    pub found: Vec<Found>,
    /// `(file, count)`: `Cargo.lock` packages added or bumped whose
    /// `source` line the diff does not show, so it cannot tell whether they
    /// come from crates.io (or are the workspace's own); not looked up.
    pub unclear: Vec<(String, usize)>,
}

/// A package a change adds or moves to a new version, and the added line
/// of the dependency file that carries its version.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub file: String,
    pub line: u32,
    pub package: Package,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    CargoLock,
    PackageLock,
    Requirements,
}

fn kind(path: &str) -> Option<Kind> {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    match name.as_str() {
        "cargo.lock" => Some(Kind::CargoLock),
        "package-lock.json" => Some(Kind::PackageLock),
        n if n.starts_with("requirements") && n.ends_with(".txt") => Some(Kind::Requirements),
        _ => None,
    }
}

/// Whether this tool reads the file (by its path alone).
pub fn is_dependency_file(path: &str) -> bool {
    kind(path).is_some()
}

/// The value of `key = "value"` (Cargo.lock) on a line.
fn toml_value<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let rest = line.trim().strip_prefix(key)?.trim_start().strip_prefix('=')?.trim();
    rest.strip_prefix('"')?.strip_suffix('"')
}

/// A version as a source can take it: short, plain characters only.
fn plain(v: &str) -> bool {
    !v.is_empty() && v.len() <= 64 && v.chars().all(|c| c.is_ascii_alphanumeric() || "._-+~!".contains(c))
}

/// A package name as a source can take it.
fn name_ok(n: &str) -> bool {
    !n.is_empty() && n.len() <= 214 && n.chars().all(|c| c.is_ascii_alphanumeric() || "._-@/".contains(c))
}

/// Cargo.lock: a `[[package]]` block's `name` and `version`, emitted when
/// either line is added and only when its `source = "registry+…"` (or
/// `sparse+…`) line is shown in the same block. A block that ends with no
/// `source` line is a workspace member, and a git or path source is not
/// crates.io: both are left out. A block whose hunk ends before any
/// `source` line is shown cannot be told apart: it is counted in
/// `unclear`, not looked up.
fn cargo_lock(file: &DiffFile, out: &mut Vec<Found>, unclear: &mut usize) {
    struct Block {
        name: Option<(String, bool)>,
        version: Option<(String, bool, u32)>,
        source: Option<String>,
        closed: bool,
    }
    let empty = || Block { name: None, version: None, source: None, closed: false };
    let emit = |b: &Block, out: &mut Vec<Found>, unclear: &mut usize| {
        let (Some((name, name_added)), Some((version, version_added, line))) = (&b.name, &b.version) else { return };
        if !(*name_added || *version_added) {
            return;
        }
        let registry = match &b.source {
            Some(s) => s.starts_with("registry+") || s.starts_with("sparse+"),
            // Finished with no source: a workspace member.
            None if b.closed => false,
            // The hunk ended before its source was shown.
            None => {
                *unclear += 1;
                false
            }
        };
        if registry && name_ok(name) && plain(version) {
            out.push(Found { file: file.path.clone(), line: *line, package: Package { ecosystem: CRATES_IO.into(), name: name.clone(), version: version.clone() } });
        }
    };
    for hunk in &file.hunks {
        let mut b = empty();
        for l in hunk.lines.iter().filter(|l| l.kind != LineKind::Removed) {
            let added = l.kind == LineKind::Added;
            let t = l.text.trim();
            if t == "[[package]]" || t.starts_with("[metadata") || t.starts_with("[[patch") {
                b.closed = true;
                emit(&b, out, unclear);
                b = empty();
            } else if let Some(n) = toml_value(t, "name") {
                b.name = Some((n.to_string(), added));
            } else if let Some(v) = toml_value(t, "version") {
                b.version = Some((v.to_string(), added, l.new.unwrap_or(0)));
            } else if let Some(s) = toml_value(t, "source") {
                b.source = Some(s.to_string());
            }
        }
        emit(&b, out, unclear);
    }
}

/// package-lock.json (lockfileVersion 2 or 3): a `"node_modules/<name>": {`
/// entry's `"version"`, emitted when either line is added. The name is
/// what follows the last `node_modules/` (`@scope/name` kept whole).
fn package_lock(file: &DiffFile, out: &mut Vec<Found>) {
    for hunk in &file.hunks {
        let mut current: Option<(String, bool)> = None;
        for l in hunk.lines.iter().filter(|l| l.kind != LineKind::Removed) {
            let added = l.kind == LineKind::Added;
            let t = l.text.trim();
            if t.ends_with('{') {
                // A new key opens an object: an entry, or something else.
                current = t
                    .strip_prefix('"')
                    .and_then(|r| r.split_once('"'))
                    .and_then(|(key, _)| key.rsplit_once("node_modules/").map(|(_, n)| n.to_string()))
                    .filter(|n| name_ok(n))
                    .map(|n| (n, added));
                continue;
            }
            let Some((name, key_added)) = &current else { continue };
            let Some(rest) = t.strip_prefix("\"version\"") else { continue };
            let version = rest.trim_start().strip_prefix(':').map(str::trim).and_then(|v| v.trim_end_matches(',').strip_prefix('"')).and_then(|v| v.strip_suffix('"'));
            if let Some(version) = version.filter(|v| plain(v)) {
                if added || *key_added {
                    out.push(Found { file: file.path.clone(), line: l.new.unwrap_or(0), package: Package { ecosystem: NPM.into(), name: name.clone(), version: version.to_string() } });
                }
            }
            current = None;
        }
    }
}

/// A Python package name in its normal form (PEP 503): lower case, runs of
/// `-`, `_` and `.` as one `-`.
fn pep503(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().chars() {
        if "-_.".contains(c) {
            if !out.ends_with('-') {
                out.push('-');
            }
        } else {
            out.push(c.to_ascii_lowercase());
        }
    }
    out
}

/// requirements*.txt: each added `name==version` line (extras, markers,
/// hashes and comments allowed after it).
fn requirements(file: &DiffFile, out: &mut Vec<Found>) {
    for l in file.hunks.iter().flat_map(|h| &h.lines).filter(|l| l.kind == LineKind::Added) {
        let t = l.text.split('#').next().unwrap_or("").split(';').next().unwrap_or("").trim();
        if t.starts_with('-') {
            continue;
        }
        let Some((name, version)) = t.split_once("==") else { continue };
        if version.starts_with('=') {
            continue;
        }
        let name = name.split('[').next().unwrap_or("").trim();
        let version = version.split_whitespace().next().unwrap_or("").trim_end_matches('\\');
        if name_ok(name) && !name.contains('/') && plain(version) && !version.contains('*') {
            out.push(Found { file: file.path.clone(), line: l.new.unwrap_or(0), package: Package { ecosystem: PYPI.into(), name: pep503(name), version: version.to_string() } });
        }
    }
}

/// The packages the change adds or moves to a new version, read from the
/// added lines of the dependency files this tool knows, each once.
/// Removed lines and packages shown only as context are left out.
pub fn extract(files: &[DiffFile]) -> Extracted {
    let mut out = Vec::new();
    let mut unclear = Vec::new();
    for f in files.iter().filter(|f| !f.binary) {
        match kind(&f.path) {
            Some(Kind::CargoLock) => {
                let mut n = 0;
                cargo_lock(f, &mut out, &mut n);
                if n > 0 {
                    unclear.push((f.path.clone(), n));
                }
            }
            Some(Kind::PackageLock) => package_lock(f, &mut out),
            Some(Kind::Requirements) => requirements(f, &mut out),
            None => {}
        }
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|f| f.line > 0 && seen.insert(f.package.clone()));
    Extracted { found: out, unclear }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::types::{DiffLine, FileStatus, Hunk};

    /// A diff of one file, read just enough for these tests (a tool does
    /// not use another tool, `split_diff`, even in its tests).
    fn parse(diff: &str) -> Vec<DiffFile> {
        let mut files: Vec<DiffFile> = Vec::new();
        let (mut old, mut new) = (0u32, 0u32);
        for line in diff.lines() {
            if let Some(rest) = line.strip_prefix("diff --git a/") {
                let path = rest.split(" b/").next().unwrap().to_string();
                files.push(DiffFile { path, old_path: None, status: FileStatus::Modified, binary: false, hunks: vec![] });
            } else if line.starts_with("--- ") || line.starts_with("+++ ") {
            } else if let Some(rest) = line.strip_prefix("@@ -") {
                let (o, n) = rest.split_once(" +").unwrap();
                old = o.split(',').next().unwrap().parse().unwrap();
                new = n.split([',', ' ']).next().unwrap().parse().unwrap();
                files.last_mut().unwrap().hunks.push(Hunk { old_start: old, new_start: new, header: String::new(), lines: vec![] });
            } else {
                let (kind, text) = match line.chars().next() {
                    Some('+') => (LineKind::Added, &line[1..]),
                    Some('-') => (LineKind::Removed, &line[1..]),
                    Some(_) => (LineKind::Context, &line[1..]),
                    None => (LineKind::Context, ""),
                };
                let (o, n) = match kind {
                    LineKind::Added => (None, Some(new)),
                    LineKind::Removed => (Some(old), None),
                    LineKind::Context => (Some(old), Some(new)),
                };
                old += o.is_some() as u32;
                new += n.is_some() as u32;
                files.last_mut().unwrap().hunks.last_mut().unwrap().lines.push(DiffLine { kind, old: o, new: n, text: text.to_string() });
            }
        }
        files
    }

    fn packages(diff: &str) -> Vec<(String, String, String, u32)> {
        extract(&parse(diff)).found.into_iter().map(|f| (f.package.ecosystem, f.package.name, f.package.version, f.line)).collect()
    }

    const CARGO: &str = r#"diff --git a/Cargo.lock b/Cargo.lock
--- a/Cargo.lock
+++ b/Cargo.lock
@@ -10,12 +10,19 @@
 [[package]]
 name = "bumped"
-version = "0.4.1"
+version = "0.4.2"
 source = "registry+https://github.com/rust-lang/crates.io-index"

+[[package]]
+name = "brand-new"
+version = "1.2.3"
+source = "registry+https://github.com/rust-lang/crates.io-index"
+
 [[package]]
 name = "untouched"
 version = "9.9.9"
 source = "registry+https://github.com/rust-lang/crates.io-index"

+[[package]]
+name = "my-workspace-member"
+version = "0.1.0"
+
 [[package]]
 name = "gone"
-version = "1.0.0"
"#;

    #[test]
    fn a_cargo_lock_bump_whose_source_is_not_shown_is_counted_not_looked_up() {
        // A workspace member's bump at the end of the file: no source line.
        let diff = "diff --git a/Cargo.lock b/Cargo.lock
--- a/Cargo.lock
+++ b/Cargo.lock
@@ -40,3 +40,3 @@
 [[package]]
 name = \"my-app\"
-version = \"0.1.0\"
+version = \"0.2.0\"
";
        let e = extract(&parse(diff));
        assert!(e.found.is_empty());
        assert_eq!(e.unclear, [("Cargo.lock".to_string(), 1)]);
        // Shown with its registry source: looked up; with none before the next block: a member, not counted.
        let e = extract(&parse(CARGO));
        assert_eq!((e.found.len(), e.unclear.clone()), (2, vec![]));
    }

    #[test]
    fn cargo_lock_gives_added_and_bumped_crates_not_context_removed_or_local_ones() {
        assert_eq!(
            packages(CARGO),
            [("crates.io".into(), "bumped".into(), "0.4.2".into(), 12), ("crates.io".into(), "brand-new".into(), "1.2.3".into(), 17)]
        );
    }

    const NPM_LOCK: &str = r#"diff --git a/package-lock.json b/package-lock.json
--- a/package-lock.json
+++ b/package-lock.json
@@ -1,20 +1,24 @@
 {
   "name": "shop",
   "lockfileVersion": 3,
   "packages": {
     "": {
       "name": "shop",
-      "version": "1.0.0",
+      "version": "1.1.0",
       "dependencies": {
-        "lodash": "^4.17.21"
+        "lodash": "^4.17.15"
       }
     },
     "node_modules/lodash": {
-      "version": "4.17.21",
-      "resolved": "https://registry.npmjs.org/lodash/-/lodash-4.17.21.tgz"
+      "version": "4.17.15",
+      "resolved": "https://registry.npmjs.org/lodash/-/lodash-4.17.15.tgz"
     },
+    "node_modules/a/node_modules/@scope/minimist": {
+      "version": "0.0.8",
+      "dev": true
+    },
     "node_modules/untouched": {
       "version": "2.0.0"
     }
"#;

    #[test]
    fn package_lock_gives_the_new_versions_with_scoped_and_nested_names() {
        assert_eq!(packages(NPM_LOCK), [("npm".into(), "lodash".into(), "4.17.15".into(), 13), ("npm".into(), "@scope/minimist".into(), "0.0.8".into(), 17)]);
    }

    #[test]
    fn requirements_give_pinned_added_lines_only() {
        let diff = "diff --git a/requirements.txt b/requirements.txt
--- a/requirements.txt
+++ b/requirements.txt
@@ -1,4 +1,7 @@
 flask==2.0.0
-Django==3.2.0
+Django==3.2.1
+PyYAML[extra]==5.3 ; python_version < \"3.12\"  # pinned
+requests>=2.0
+-r other.txt
+Jinja2 == 2.10 \\
 numpy==1.0.0
";
        assert_eq!(
            packages(diff),
            [("PyPI".into(), "django".into(), "3.2.1".into(), 2), ("PyPI".into(), "pyyaml".into(), "5.3".into(), 3), ("PyPI".into(), "jinja2".into(), "2.10".into(), 6)]
        );
        assert!(is_dependency_file("svc/requirements-dev.txt") && is_dependency_file("web/package-lock.json") && !is_dependency_file("yarn.lock"));
    }
}
