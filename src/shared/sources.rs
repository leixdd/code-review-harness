//! Where a repository's files come from, for the context beyond the diff
//! (backlog B-02, decision 0027): the `SourceFiles` trait and three
//! sources: a git checkout at a revision or its working tree (`Checkout`,
//! git run as a program), a git host's tree at a commit (`HostTree`), and
//! a plain folder (`Folder`, for the evaluation set). Text files only:
//! binaries, files over `MAX_FILE_BYTES` and the paths `skip_reason` names
//! (the same rule `split_diff` uses for the diff) are never read. A path is
//! never joined outside its root, and a revision is checked first.

use super::git;
use super::github::GitHost;
use super::types::FileEntry;
use crate::platform::log::{instead, ours, Reason, Told};
use anyhow::{Context, Result};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// The largest file read as context.
pub const MAX_FILE_BYTES: u64 = 400 * 1024;

/// Files read from a git host at once.
const HOST_READS_AT_ONCE: usize = 8;

/// A repository's files, as one revision has them.
pub trait SourceFiles: Sync {
    /// Every file (folders, links and submodules left out), with its
    /// content id when the source has one.
    fn list(&self) -> Result<Vec<FileEntry>>;
    /// A file's text; `None` when it is not there, is not text, or is over
    /// `MAX_FILE_BYTES`. An unsafe path is an error.
    fn read(&self, path: &str) -> Result<Option<String>>;
    /// Several files, in the order given (a source may read them together).
    fn read_many(&self, paths: &[&str]) -> Vec<Result<Option<String>>> {
        paths.iter().map(|p| self.read(p)).collect()
    }
    /// Whether the last `list` gave only part of the files.
    fn truncated(&self) -> bool {
        false
    }
}

/// Why a file is not reviewed or read as context, by its path alone;
/// `None` to use it. `split_diff` leaves the same files out of the diff.
pub fn skip_reason(path: &str) -> Option<&'static str> {
    let lower = path.to_ascii_lowercase();
    let name = lower.rsplit('/').next().unwrap_or(&lower);
    const LOCKS: [&str; 10] = [
        "cargo.lock", "package-lock.json", "yarn.lock", "pnpm-lock.yaml", "bun.lockb", "composer.lock", "gemfile.lock", "poetry.lock", "go.sum", "uv.lock",
    ];
    if LOCKS.contains(&name) {
        return Some("a lock file (generated)");
    }
    let secret_name = name == ".env"
        || name.starts_with(".env.") && !name.ends_with(".example") && !name.ends_with(".sample") && !name.ends_with(".template")
        || [".pem", ".key", ".p12", ".pfx", ".keystore"].iter().any(|e| name.ends_with(e))
        || ["id_rsa", "id_ed25519", "id_ecdsa", "credentials.json"].contains(&name);
    if secret_name {
        return Some("a file that usually holds secrets: not sent to the model");
    }
    if [".min.js", ".min.css", ".map", ".snap"].iter().any(|e| name.ends_with(e)) {
        return Some("a generated or minified file");
    }
    let dirs = ["node_modules/", "vendor/", "dist/", "build/", "target/", ".next/", "__pycache__/"];
    if dirs.iter().any(|d| lower.starts_with(d) || lower.contains(&format!("/{d}"))) {
        return Some("in a vendored or build folder");
    }
    None
}

/// A path relative to a repository's root that cannot leave it: not empty,
/// not absolute, no `..` or `.` part, no empty part, no backslash, no
/// control character.
pub fn check_path(path: &str) -> Result<()> {
    let ok = !path.is_empty()
        && path.len() <= 4096
        && !path.starts_with('/')
        && !path.contains('\\')
        && !path.chars().any(|c| c.is_control())
        && path.split('/').all(|p| !p.is_empty() && p != ".." && p != ".");
    if !ok {
        return Err(instead("a path is not inside the repository", &[], format!("\"{}\" is not a path inside the repository", path.chars().take(200).collect::<String>())));
    }
    Ok(())
}

/// Whether a path may be read as context at all: a safe path, nothing
/// under a `.git` folder (its config can hold a remote's token), and not
/// one `skip_reason` names. Every source's `read` and `read_many` check it,
/// whoever asks, and answer `None` for a path it refuses.
pub fn readable(path: &str) -> Result<bool> {
    check_path(path)?;
    Ok(!path.split('/').any(|p| p.eq_ignore_ascii_case(".git")) && skip_reason(path).is_none())
}

/// Whether a listed file may be read as context: a safe path, not one
/// `skip_reason` names, and not too large.
pub fn wanted(entry: &FileEntry) -> bool {
    readable(&entry.path).unwrap_or(false) && entry.size <= MAX_FILE_BYTES
}

/// The text of a file's bytes: `None` for a binary (a NUL in its first 8 KB,
/// or not UTF-8) or one over `MAX_FILE_BYTES`.
pub fn text_of(bytes: Vec<u8>) -> Option<String> {
    if bytes.len() as u64 > MAX_FILE_BYTES || bytes.iter().take(8_192).any(|b| *b == 0) {
        return None;
    }
    String::from_utf8(bytes).ok()
}

/// A git checkout: the files of `revision` (checked with
/// `git::check_revision`), or of the working tree when it is `None` (what
/// is on disk: tracked files as `git ls-files` lists them, and untracked
/// ones git does not ignore).
#[derive(Debug, Clone)]
pub struct Checkout {
    pub repo: PathBuf,
    pub revision: Option<String>,
}

/// NUL-separated records of git's `-z` output.
fn records(out: &str) -> impl Iterator<Item = &str> {
    out.split('\0').filter(|r| !r.is_empty())
}

impl Checkout {
    fn on_disk(&self, path: &str) -> Result<Option<PathBuf>> {
        check_path(path)?;
        let root = self.repo.canonicalize().with_context(|| Told::instead("reading the checkout", &[], format!("reading {}", self.repo.display())))?;
        within(&root, path)
    }
}

/// `root/path` when it is a regular file inside `root` once links are
/// followed; `None` when it is not there, or not a file.
fn within(root: &Path, path: &str) -> Result<Option<PathBuf>> {
    check_path(path)?;
    let full = root.join(path);
    let Ok(real) = full.canonicalize() else { return Ok(None) };
    if !real.starts_with(root) {
        return Err(instead("a path leads outside the repository", &[], format!("\"{path}\" leads outside the repository")));
    }
    Ok(real.is_file().then_some(real))
}

fn read_file(full: &Path) -> Option<String> {
    let meta = std::fs::metadata(full).ok()?;
    if meta.len() > MAX_FILE_BYTES {
        return None;
    }
    text_of(std::fs::read(full).ok()?)
}

impl SourceFiles for Checkout {
    fn list(&self) -> Result<Vec<FileEntry>> {
        let mut out = Vec::new();
        match &self.revision {
            Some(rev) => {
                git::check_revision(rev)?;
                let listed = git::run(&self.repo, &["ls-tree", "-r", "-l", "-z", "--full-tree", rev])?;
                for rec in records(&listed) {
                    let Some((meta, path)) = rec.split_once('\t') else { continue };
                    let parts: Vec<&str> = meta.split_whitespace().collect();
                    let [mode, kind, sha, size] = parts[..] else { continue };
                    if kind != "blob" || mode == "120000" {
                        continue;
                    }
                    out.push(FileEntry { path: path.to_string(), blob: Some(sha.to_string()), size: size.parse().unwrap_or(0) });
                }
            }
            None => {
                let root = self.repo.canonicalize().with_context(|| Told::instead("reading the checkout", &[], format!("reading {}", self.repo.display())))?;
                let staged = git::run(&self.repo, &["ls-files", "-z", "-s"])?;
                let modified: Vec<String> = records(&git::run(&self.repo, &["ls-files", "-z", "-m"])?).map(str::to_owned).collect();
                let untracked = git::run(&self.repo, &["ls-files", "-z", "--others", "--exclude-standard"])?;
                let mut seen = std::collections::HashSet::new();
                let tracked = records(&staged).filter_map(|rec| {
                    let (meta, path) = rec.split_once('\t')?;
                    let parts: Vec<&str> = meta.split_whitespace().collect();
                    let [mode, sha, _stage] = parts[..] else { return None };
                    (mode != "120000" && mode != "160000").then(|| (path.to_string(), (!modified.iter().any(|m| m == path)).then(|| sha.to_string())))
                });
                let others = records(&untracked).map(|p| (p.to_string(), None));
                for (path, blob) in tracked.chain(others) {
                    if !seen.insert(path.clone()) || check_path(&path).is_err() {
                        continue;
                    }
                    // Links and anything that is not a plain file are left out.
                    let Ok(meta) = std::fs::symlink_metadata(root.join(&path)) else { continue };
                    if !meta.is_file() {
                        continue;
                    }
                    out.push(FileEntry { path, blob, size: meta.len() });
                }
            }
        }
        Ok(out)
    }

    fn read(&self, path: &str) -> Result<Option<String>> {
        if !readable(path)? {
            return Ok(None);
        }
        match &self.revision {
            // One answer from `cat-file --batch`: a missing file is `None`,
            // a git that fails is an error.
            Some(_) => self.read_many(&[path]).pop().unwrap_or(Ok(None)),
            None => Ok(self.on_disk(path)?.and_then(|f| read_file(&f))),
        }
    }

    /// At a revision, every file through one `git cat-file --batch`.
    fn read_many(&self, paths: &[&str]) -> Vec<Result<Option<String>>> {
        let Some(rev) = &self.revision else { return paths.iter().map(|p| self.read(p)).collect() };
        if let Err(e) = git::check_revision(rev) {
            return paths.iter().map(|_| Err(instead("{}", &[&e.why()], e.to_string()))).collect();
        }
        let mut input = Vec::new();
        let mut asked: Vec<usize> = Vec::new();
        let mut out: Vec<Result<Option<String>>> = paths.iter().map(|_| Ok(None)).collect();
        for (i, p) in paths.iter().enumerate() {
            match readable(p) {
                Ok(true) => {
                    input.extend_from_slice(format!("{rev}:{p}\n").as_bytes());
                    asked.push(i);
                }
                Ok(false) => {}
                Err(e) => out[i] = Err(e),
            }
        }
        if asked.is_empty() {
            return out;
        }
        let answer = match git::run_with_input(&self.repo, &["cat-file", "--batch"], &input) {
            Ok(a) => a,
            Err(e) => {
                for i in asked {
                    out[i] = Err(instead("{}", &[&e.why()], format!("{e:#}")));
                }
                return out;
            }
        };
        // Each answer: "<id> <type> <size>\n<content>\n", or "<name> missing\n"
        // (the name may hold spaces). An answer that cannot be read makes it
        // and every later one an error, never a file that is not there.
        let mut at = 0;
        for (k, &i) in asked.iter().enumerate() {
            let parsed = (|| {
                let nl = answer[at..].iter().position(|b| *b == b'\n')?;
                let header = String::from_utf8_lossy(&answer[at..at + nl]).to_string();
                let after_header = at + nl + 1;
                if header.ends_with(" missing") || header.ends_with(" ambiguous") {
                    return Some((after_header, None));
                }
                let mut parts = header.rsplitn(3, ' ');
                let (size, kind) = (parts.next()?.parse::<usize>().ok()?, parts.next()?);
                let body = answer.get(after_header..after_header + size)?.to_vec();
                Some((after_header + size + 1, Some((kind == "blob").then(|| text_of(body)).flatten())))
            })();
            match parsed {
                Some((next, text)) => {
                    at = next;
                    out[i] = Ok(text.flatten());
                }
                None => {
                    for &j in &asked[k..] {
                        out[j] = Err(ours("git cat-file's answer could not be read", &[]));
                    }
                    break;
                }
            }
        }
        out
    }
}

/// A repository's files on a git host at a commit: listed with the host's
/// tree, each read with `file_at`, several at once.
pub struct HostTree<'a> {
    pub host: &'a dyn GitHost,
    pub repo: String,
    pub sha: String,
    truncated: AtomicBool,
}

impl<'a> HostTree<'a> {
    pub fn new(host: &'a dyn GitHost, repo: &str, sha: &str) -> HostTree<'a> {
        HostTree { host, repo: repo.to_string(), sha: sha.to_string(), truncated: AtomicBool::new(false) }
    }
}

impl SourceFiles for HostTree<'_> {
    fn list(&self) -> Result<Vec<FileEntry>> {
        git::check_revision(&self.sha)?;
        let tree = self.host.tree(&self.repo, &self.sha)?;
        self.truncated.store(tree.truncated, Ordering::SeqCst);
        Ok(tree.files)
    }

    fn read(&self, path: &str) -> Result<Option<String>> {
        if !readable(path)? {
            return Ok(None);
        }
        git::check_revision(&self.sha)?;
        Ok(self.host.file_at(&self.repo, path, &self.sha)?.and_then(|t| text_of(t.into_bytes())))
    }

    fn read_many(&self, paths: &[&str]) -> Vec<Result<Option<String>>> {
        let out: Vec<Mutex<Option<Result<Option<String>>>>> = paths.iter().map(|_| Mutex::new(None)).collect();
        let next = std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|s| {
            for _ in 0..HOST_READS_AT_ONCE.min(paths.len()) {
                s.spawn(|| loop {
                    let i = next.fetch_add(1, Ordering::SeqCst);
                    let Some(p) = paths.get(i) else { break };
                    *out[i].lock().unwrap_or_else(|e| e.into_inner()) = Some(self.read(p));
                });
            }
        });
        out.into_iter().map(|m| m.into_inner().unwrap_or_else(|e| e.into_inner()).unwrap_or(Ok(None))).collect()
    }

    fn truncated(&self) -> bool {
        self.truncated.load(Ordering::SeqCst)
    }
}

/// A plain folder (an evaluation case's `repo/`): every file under it,
/// links and `.git` left out; no content ids.
#[derive(Debug)]
pub struct Folder {
    pub root: PathBuf,
    truncated: AtomicBool,
    max_walk: usize,
}

impl Folder {
    pub fn new(root: PathBuf) -> Folder {
        Folder { root, truncated: AtomicBool::new(false), max_walk: MAX_WALK }
    }
}

impl Clone for Folder {
    fn clone(&self) -> Folder {
        Folder { root: self.root.clone(), truncated: AtomicBool::new(self.truncated.load(Ordering::SeqCst)), max_walk: self.max_walk }
    }
}

/// Entries walked at most in a folder.
const MAX_WALK: usize = 200_000;

impl SourceFiles for Folder {
    fn list(&self) -> Result<Vec<FileEntry>> {
        let root = self.root.canonicalize().with_context(|| Told::instead("reading the folder", &[], format!("reading the folder {}", self.root.display())))?;
        let mut out = Vec::new();
        let mut todo = vec![root.clone()];
        let mut walked = 0;
        self.truncated.store(false, Ordering::SeqCst);
        'walk: while let Some(dir) = todo.pop() {
            let mut entries: Vec<_> = std::fs::read_dir(&dir).with_context(|| Told::instead("reading a folder", &[], format!("reading {}", dir.display())))?.flatten().collect();
            entries.sort_by_key(|e| e.file_name());
            for e in entries {
                walked += 1;
                if walked > self.max_walk {
                    self.truncated.store(true, Ordering::SeqCst);
                    break 'walk;
                }
                let Ok(kind) = e.file_type() else { continue };
                let Ok(rel) = e.path().strip_prefix(&root).map(|r| r.to_string_lossy().replace('\\', "/")) else { continue };
                if kind.is_dir() {
                    // `.git` and the folders the skip rule leaves out are not walked.
                    if !e.file_name().eq_ignore_ascii_case(".git") && skip_reason(&format!("{rel}/x")).is_none() {
                        todo.push(e.path());
                    }
                } else if kind.is_file() {
                    out.push(FileEntry { path: rel, blob: None, size: e.metadata().map(|m| m.len()).unwrap_or(0) });
                }
            }
        }
        out.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(out)
    }

    fn read(&self, path: &str) -> Result<Option<String>> {
        if !readable(path)? {
            return Ok(None);
        }
        let root = self.root.canonicalize().with_context(|| Told::instead("reading the folder", &[], format!("reading the folder {}", self.root.display())))?;
        Ok(within(&root, path)?.and_then(|f| read_file(&f)))
    }

    fn truncated(&self) -> bool {
        self.truncated.load(Ordering::SeqCst)
    }
}

/// A source that remembers what it read, so the files a review's context
/// needs are read once however many batches use them.
pub struct Remembering<'a> {
    inner: &'a dyn SourceFiles,
    seen: Mutex<HashMap<String, Option<String>>>,
}

impl<'a> Remembering<'a> {
    pub fn new(inner: &'a dyn SourceFiles) -> Remembering<'a> {
        Remembering { inner, seen: Mutex::new(HashMap::new()) }
    }
}

impl SourceFiles for Remembering<'_> {
    fn list(&self) -> Result<Vec<FileEntry>> {
        self.inner.list()
    }

    fn read(&self, path: &str) -> Result<Option<String>> {
        if let Some(known) = self.seen.lock().unwrap_or_else(|e| e.into_inner()).get(path) {
            return Ok(known.clone());
        }
        let text = self.inner.read(path)?;
        self.seen.lock().unwrap_or_else(|e| e.into_inner()).insert(path.to_string(), text.clone());
        Ok(text)
    }

    fn read_many(&self, paths: &[&str]) -> Vec<Result<Option<String>>> {
        // What was read before is answered from memory; only the rest is read.
        let mut out: Vec<Option<Result<Option<String>>>> = {
            let seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
            paths.iter().map(|p| seen.get(*p).cloned().map(Ok)).collect()
        };
        let missing: Vec<usize> = (0..paths.len()).filter(|i| out[*i].is_none()).collect();
        if !missing.is_empty() {
            let asked: Vec<&str> = missing.iter().map(|i| paths[*i]).collect();
            let mut read = self.inner.read_many(&asked).into_iter();
            let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
            for i in missing {
                let r = read.next().unwrap_or_else(|| Err(instead("the source gave no answer for a file", &[], format!("the source gave no answer for {}", paths[i]))));
                if let Ok(t) = &r {
                    seen.insert(paths[i].to_string(), t.clone());
                }
                out[i] = Some(r);
            }
        }
        out.into_iter().map(|r| r.unwrap_or(Ok(None))).collect()
    }

    fn truncated(&self) -> bool {
        self.inner.truncated()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::types::{PostedReview, PullRequest, RepoInfo, ReviewPost, Tree};
    use std::process::Command;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("reviewer-sources-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn git(dir: &Path, args: &[&str]) {
        let ok = Command::new("git").arg("-C").arg(dir).args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"]).args(args).output().unwrap();
        assert!(ok.status.success(), "{}", String::from_utf8_lossy(&ok.stderr));
    }

    fn write(dir: &Path, path: &str, text: &[u8]) {
        let p = dir.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    #[test]
    fn paths_never_leave_the_root_and_the_skip_rule_is_split_diffs() {
        for good in ["src/a.rs", "a", ".github/workflows/ci.yml", "web/js/x.min.ts"] {
            assert!(check_path(good).is_ok(), "{good}");
        }
        for bad in ["", "/etc/passwd", "../x", "a/../../x", "a//b", "./a", "a\\b", "a\nb", "a/."] {
            assert!(check_path(bad).is_err(), "{bad:?}");
        }
        assert_eq!(skip_reason("web/node_modules/x/index.js"), Some("in a vendored or build folder"));
        assert_eq!(skip_reason(".env.local"), Some("a file that usually holds secrets: not sent to the model"));
        assert_eq!(skip_reason("Cargo.lock"), Some("a lock file (generated)"));
        assert_eq!(skip_reason("src/main.rs"), None);
        let entry = |path: &str, size: u64| FileEntry { path: path.into(), blob: None, size };
        assert!(wanted(&entry("src/a.rs", 10)) && !wanted(&entry("src/a.rs", MAX_FILE_BYTES + 1)) && !wanted(&entry("dist/a.js", 1)) && !wanted(&entry("../a.rs", 1)));
        assert_eq!(text_of(b"fn main() {}".to_vec()).as_deref(), Some("fn main() {}"));
        assert_eq!(text_of(b"PNG\0\x01".to_vec()), None);
        assert_eq!(text_of(vec![0xff, 0xfe, 0x41]), None);
    }

    #[test]
    fn a_checkout_lists_and_reads_a_revision_and_its_working_tree() {
        let dir = temp("checkout");
        git(&dir, &["init", "-q", "-b", "main"]);
        write(&dir, "src/a.rs", b"fn a() {}\n");
        write(&dir, "img.png", b"\x89PNG\0\0");
        write(&dir, "docs/b.md", b"# B\n");
        git(&dir, &["add", "."]);
        git(&dir, &["commit", "-q", "-m", "one"]);
        // After the commit: an edit, a new file, a link out of the tree.
        write(&dir, "src/a.rs", b"fn a() { b() }\n");
        write(&dir, "src/new.rs", b"fn n() {}\n");
        #[cfg(unix)]
        std::os::unix::fs::symlink("/etc/hostname", dir.join("out")).unwrap();

        let at_head = Checkout { repo: dir.clone(), revision: Some("HEAD".into()) };
        let listed = at_head.list().unwrap();
        assert_eq!(listed.iter().map(|e| e.path.as_str()).collect::<Vec<_>>(), ["docs/b.md", "img.png", "src/a.rs"]);
        assert!(listed.iter().all(|e| e.blob.as_deref().is_some_and(|b| b.len() == 40)));
        assert_eq!(listed[2].size, 10);
        assert_eq!(at_head.read("src/a.rs").unwrap().as_deref(), Some("fn a() {}\n"));
        assert_eq!(at_head.read("img.png").unwrap(), None, "a binary is not text");
        assert_eq!(at_head.read("nope.rs").unwrap(), None);
        assert!(at_head.read("../x").is_err());
        let many = at_head.read_many(&["src/a.rs", "nope.rs", "docs/b.md", "../x"]);
        assert_eq!(many[0].as_ref().unwrap().as_deref(), Some("fn a() {}\n"));
        assert_eq!(many[1].as_ref().unwrap().as_deref(), None);
        assert_eq!(many[2].as_ref().unwrap().as_deref(), Some("# B\n"));
        assert!(many[3].is_err());
        // A revision that could be an option is refused.
        assert!(Checkout { repo: dir.clone(), revision: Some("--output=/tmp/x".into()) }.list().is_err());

        let tree = Checkout { repo: dir.clone(), revision: None };
        let listed = tree.list().unwrap();
        let by = |p: &str| listed.iter().find(|e| e.path == p).cloned();
        assert!(by("src/a.rs").unwrap().blob.is_none(), "an edited file has no stored content id");
        assert!(by("docs/b.md").unwrap().blob.is_some());
        assert!(by("src/new.rs").is_some() && by("out").is_none());
        assert_eq!(tree.read("src/a.rs").unwrap().as_deref(), Some("fn a() { b() }\n"));
        #[cfg(unix)]
        assert!(tree.read("out").is_err(), "a link out of the tree is refused");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn no_source_reads_a_skipped_or_git_file_whoever_asks() {
        let dir = temp("skipped");
        git(&dir, &["init", "-q", "-b", "main"]);
        write(&dir, ".env", b"TOKEN=abc\n");
        write(&dir, "keys/id_rsa", b"key\n");
        write(&dir, "node_modules/x/index.js", b"x\n");
        write(&dir, "a b.rs", b"fn a() {}\n");
        write(&dir, "src/ok.rs", b"fn ok() {}\n");
        git(&dir, &["add", "-f", "."]);
        git(&dir, &["commit", "-q", "-m", "one"]);
        let refused = [".env", "keys/id_rsa", "node_modules/x/index.js", ".git/config", "src/.git/HEAD", ".GIT/config"];
        let sources: Vec<Box<dyn SourceFiles>> = vec![Box::new(Checkout { repo: dir.clone(), revision: Some("HEAD".into()) }), Box::new(Checkout { repo: dir.clone(), revision: None }), Box::new(Folder::new(dir.clone()))];
        for s in &sources {
            for p in refused {
                assert_eq!(s.read(p).unwrap(), None, "{p}");
            }
            assert!(s.read_many(&refused).iter().all(|r| matches!(r, Ok(None))));
            assert_eq!(s.read("src/ok.rs").unwrap().as_deref(), Some("fn ok() {}\n"));
        }
        // A missing path with a space does not cut the batch short.
        let head = Checkout { repo: dir.clone(), revision: Some("HEAD".into()) };
        let got = head.read_many(&["gone x.rs", "a b.rs", "src/ok.rs"]);
        assert_eq!(got.iter().map(|r| r.as_ref().unwrap().clone()).collect::<Vec<_>>(), [None, Some("fn a() {}\n".to_string()), Some("fn ok() {}\n".to_string())]);
        // A git that fails is an error, not a file that is not there.
        let broken = Checkout { repo: dir.join("not-a-repo-xyz"), revision: Some("HEAD".into()) };
        assert!(broken.read("src/ok.rs").is_err());
        // The folder walk leaves `.git` and vendored folders out; a walk cut short says so.
        let f = Folder::new(dir.clone());
        let listed: Vec<String> = f.list().unwrap().into_iter().map(|e| e.path).collect();
        assert!(!listed.iter().any(|p| p.starts_with(".git/") || p.starts_with("node_modules/")), "{listed:?}");
        assert!(!f.truncated());
        let short = Folder { max_walk: 2, ..Folder::new(dir.clone()) };
        assert!(short.list().unwrap().len() <= 2 && short.truncated());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_folder_is_walked_without_git_or_links_and_read_inside_its_root() {
        let dir = temp("folder");
        write(&dir, "src/a.ts", b"export const a = 1;\n");
        write(&dir, ".git/HEAD", b"ref\n");
        write(&dir, "b.py", b"x = 1\n");
        let f = Folder::new(dir.clone());
        let listed = f.list().unwrap();
        assert_eq!(listed.iter().map(|e| e.path.as_str()).collect::<Vec<_>>(), ["b.py", "src/a.ts"]);
        assert!(listed.iter().all(|e| e.blob.is_none()));
        assert_eq!(f.read("src/a.ts").unwrap().as_deref(), Some("export const a = 1;\n"));
        assert!(f.read("../../etc/passwd").is_err());
        assert_eq!(f.read("missing.ts").unwrap(), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A host with two files, whose tree may be cut short.
    struct Host {
        truncated: bool,
        reads: Mutex<Vec<String>>,
    }
    impl GitHost for Host {
        fn repository(&self, _: &str) -> Result<RepoInfo> {
            unreachable!()
        }
        fn open_pulls(&self, _: &str) -> Result<Vec<PullRequest>> {
            unreachable!()
        }
        fn pull(&self, _: &str, _: u64) -> Result<PullRequest> {
            unreachable!()
        }
        fn pull_diff(&self, _: &str, _: u64) -> Result<String> {
            unreachable!()
        }
        fn file_at(&self, _: &str, path: &str, git_ref: &str) -> Result<Option<String>> {
            self.reads.lock().unwrap().push(format!("{path}@{git_ref}"));
            Ok(match path {
                "src/a.rs" => Some("fn a() {}".into()),
                "bin.dat" => Some("a\0b".into()),
                _ => None,
            })
        }
        fn post_review(&self, _: &str, _: u64, _: &ReviewPost) -> Result<PostedReview> {
            unreachable!()
        }
        fn tree(&self, _: &str, sha: &str) -> Result<Tree> {
            assert_eq!(sha, "abc123");
            Ok(Tree { files: vec![FileEntry { path: "src/a.rs".into(), blob: Some("b1".into()), size: 9 }], truncated: self.truncated })
        }
    }

    #[test]
    fn a_host_tree_lists_with_the_hosts_tree_and_reads_at_the_commit() {
        let host = Host { truncated: true, reads: Mutex::new(Vec::new()) };
        let t = HostTree::new(&host, "ann/shop", "abc123");
        assert!(!t.truncated());
        assert_eq!(t.list().unwrap().len(), 1);
        assert!(t.truncated(), "the host said it cut the list short");
        let read = t.read_many(&["src/a.rs", "bin.dat", "gone.rs"]);
        assert_eq!(read.iter().map(|r| r.as_ref().unwrap().clone()).collect::<Vec<_>>(), [Some("fn a() {}".to_string()), None, None]);
        assert!(t.read("../secret").is_err());
        let mut reads = host.reads.lock().unwrap().clone();
        reads.sort();
        assert_eq!(reads, ["bin.dat@abc123", "gone.rs@abc123", "src/a.rs@abc123"]);
        // Remembering reads each file once, one at a time or in batches.
        let r = Remembering::new(&t);
        r.read("src/a.rs").unwrap();
        r.read("src/a.rs").unwrap();
        assert_eq!(host.reads.lock().unwrap().len(), 4);
        let again = r.read_many(&["src/a.rs", "gone.rs", "src/a.rs"]);
        assert_eq!(again[0].as_ref().unwrap().as_deref(), Some("fn a() {}"));
        assert_eq!(host.reads.lock().unwrap().len(), 5, "only gone.rs is read");
        r.read_many(&["gone.rs"]);
        assert_eq!(host.reads.lock().unwrap().len(), 5);
        // A commit that could be an option is refused before the host is asked.
        assert!(HostTree::new(&host, "ann/shop", "-x").list().is_err());
        // A host that cannot list files says so.
        struct NoTree;
        impl GitHost for NoTree {
            fn repository(&self, _: &str) -> Result<RepoInfo> {
                unreachable!()
            }
            fn open_pulls(&self, _: &str) -> Result<Vec<PullRequest>> {
                unreachable!()
            }
            fn pull(&self, _: &str, _: u64) -> Result<PullRequest> {
                unreachable!()
            }
            fn pull_diff(&self, _: &str, _: u64) -> Result<String> {
                unreachable!()
            }
            fn file_at(&self, _: &str, _: &str, _: &str) -> Result<Option<String>> {
                unreachable!()
            }
            fn post_review(&self, _: &str, _: u64, _: &ReviewPost) -> Result<PostedReview> {
                unreachable!()
            }
        }
        assert!(HostTree::new(&NoTree, "a/b", "abc").list().unwrap_err().to_string().contains("cannot list"));
    }
}
