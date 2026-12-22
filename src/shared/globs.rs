//! Simple name patterns (globs) for a repository's review rules (decision
//! 0034): which base branches to review and which paths to ignore. Small
//! and fully defined:
//!
//! - `*` is any run of characters but `/` (also none), `?` one character
//!   but `/`; every other character is itself (`[` and `{` too: a route
//!   file is really called `app/[id]/page.tsx`); upper and lower case differ.
//! - `**` is only ever a whole part between slashes: any number of folders,
//!   none included (`src/**/gen.ts` is also `src/gen.ts`); at the end
//!   (`dist/**`) everything under the folder.
//! - A pattern matches the whole name. For a path, one with no `/` is
//!   matched against the file's name in any folder (`*.snap`); a leading
//!   `/` holds it to the repository's root (`/README.md`).
//!
//! A match walks the name once with the set of pattern places it may be
//! at, so its time is the name's length times the pattern's (at most
//! `MAX_CHARS`), whatever either says: there is no backtracking.

/// The most patterns in one list, and the longest pattern.
pub const MAX_PATTERNS: usize = 100;
pub const MAX_CHARS: usize = 200;

/// What a list of patterns is matched against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A branch's name, whole.
    Branch,
    /// A file's path from the repository's root.
    Path,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Token {
    Char(char),
    /// `?`
    One,
    /// `*`
    Run,
    /// `**/`: any number of whole folders, none included.
    Folders,
    /// `**` at the end: everything that is left, at least one character.
    Rest,
}

#[derive(Debug, Clone, PartialEq)]
struct Glob {
    /// As written.
    text: String,
    tokens: Vec<Token>,
    /// Matched against the last part of the name only.
    last_part: bool,
}

/// A checked list of patterns.
#[derive(Debug, Clone, PartialEq)]
pub struct Globs {
    list: Vec<Glob>,
}

/// Why a pattern is refused, as the end of a sentence; `None` when it is fine.
fn problem(p: &str, kind: Kind) -> Option<String> {
    if p.chars().count() > MAX_CHARS {
        return Some(format!("is longer than {MAX_CHARS} characters"));
    }
    if p.chars().any(char::is_control) {
        return Some("holds a line break or another control character".into());
    }
    if p.starts_with('!') {
        return Some("starts with !: a pattern cannot be turned around, list only what to match".into());
    }
    if p.contains('\\') {
        return Some("holds a \\: write folders with / (nothing needs escaping)".into());
    }
    let body = match kind {
        Kind::Path => p.strip_prefix('/').unwrap_or(p),
        Kind::Branch => p,
    };
    if kind == Kind::Path && body.ends_with('/') {
        return Some(format!("ends with /: write {}/** for everything in a folder", p.trim_end_matches('/')));
    }
    if body.is_empty() || body.split('/').any(str::is_empty) {
        return Some("has an empty part between slashes".into());
    }
    if body.split('/').any(|s| s == "." || s == "..") {
        return Some("holds a . or .. part: write it from the repository's root".into());
    }
    if body.split('/').any(|s| s.contains("**") && s != "**") {
        return Some("uses ** inside a name: ** stands alone between slashes (src/**/x.ts, dist/**), * is for part of a name".into());
    }
    None
}

impl Glob {
    fn new(p: &str, kind: Kind) -> Glob {
        let rooted = kind == Kind::Path && p.starts_with('/');
        let body = if rooted { &p[1..] } else { p };
        let parts: Vec<&str> = body.split('/').collect();
        let mut tokens = Vec::new();
        for (i, part) in parts.iter().enumerate() {
            let last = i + 1 == parts.len();
            if *part == "**" {
                if last {
                    tokens.push(Token::Rest);
                } else if tokens.last() != Some(&Token::Folders) {
                    tokens.push(Token::Folders);
                }
                continue;
            }
            tokens.extend(part.chars().map(|c| match c {
                '*' => Token::Run,
                '?' => Token::One,
                c => Token::Char(c),
            }));
            if !last {
                tokens.push(Token::Char('/'));
            }
        }
        Glob { text: p.to_string(), tokens, last_part: kind == Kind::Path && !rooted && parts.len() == 1 && body != "**" }
    }

    /// Marks place `i` reached, and the places reached from it with no
    /// character read.
    fn reach(&self, places: &mut [bool], mut i: usize) {
        places[i] = true;
        while matches!(self.tokens.get(i), Some(Token::Run | Token::Folders)) {
            i += 1;
            places[i] = true;
        }
    }

    fn matches(&self, name: &str) -> bool {
        let name = if self.last_part { name.rsplit('/').next().unwrap_or(name) } else { name };
        let end = self.tokens.len();
        let mut now = vec![false; end + 1];
        let mut next = vec![false; end + 1];
        self.reach(&mut now, 0);
        for c in name.chars() {
            next.fill(false);
            for (i, token) in self.tokens.iter().enumerate().filter(|(i, _)| now[*i]) {
                match token {
                    Token::Char(t) if *t == c => self.reach(&mut next, i + 1),
                    Token::One if c != '/' => self.reach(&mut next, i + 1),
                    Token::Run if c != '/' => self.reach(&mut next, i),
                    // Inside a folder's name: on to the next token only
                    // once that name has ended.
                    Token::Folders if c == '/' => self.reach(&mut next, i),
                    Token::Folders => next[i] = true,
                    Token::Rest => {
                        next[i] = true;
                        self.reach(&mut next, i + 1);
                    }
                    _ => {}
                }
            }
            std::mem::swap(&mut now, &mut next);
        }
        now[end]
    }
}

impl Globs {
    /// The patterns as a person gave them, checked: each trimmed, empty
    /// ones and repeats left out. `what` names one of them in the error's
    /// sentence ("base branch", "path to ignore").
    pub fn checked(given: &[String], kind: Kind, what: &str) -> Result<Globs, String> {
        let mut list: Vec<Glob> = Vec::new();
        for p in given.iter().map(|p| p.trim()).filter(|p| !p.is_empty()) {
            if let Some(why) = problem(p, kind) {
                let mut shown: String = p.chars().take(80).map(|c| if c.is_control() { ' ' } else { c }).collect();
                if p.chars().count() > 80 {
                    shown.push('…');
                }
                return Err(format!("The {what} \"{shown}\" {why}."));
            }
            if list.iter().any(|g| g.text == p) {
                continue;
            }
            // Stopped here, so a long list costs no more than a full one.
            if list.len() == MAX_PATTERNS {
                return Err(format!("The list has more than {MAX_PATTERNS} patterns ({what}): at most {MAX_PATTERNS} are taken."));
            }
            list.push(Glob::new(p, kind));
        }
        Ok(Globs { list })
    }

    /// Patterns already checked when they were saved; one that no longer
    /// passes the check matches nothing.
    pub fn stored(patterns: &[String], kind: Kind) -> Globs {
        Globs { list: patterns.iter().filter(|p| problem(p, kind).is_none()).map(|p| Glob::new(p, kind)).collect() }
    }

    /// No pattern: nothing is matched.
    pub fn none() -> Globs {
        Globs { list: Vec::new() }
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    pub fn patterns(&self) -> Vec<String> {
        self.list.iter().map(|g| g.text.clone()).collect()
    }

    /// The first pattern that matches `name`, as written.
    pub fn first_match(&self, name: &str) -> Option<&str> {
        self.list.iter().find(|g| g.matches(name)).map(|g| g.text.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(kind: Kind, pattern: &str, name: &str) -> bool {
        Globs::checked(&[pattern.to_string()], kind, "pattern").unwrap().first_match(name).is_some()
    }

    #[test]
    fn a_branch_pattern_matches_the_whole_name() {
        let b = |p, n| hit(Kind::Branch, p, n);
        assert!(b("main", "main") && !b("main", "maintenance") && !b("main", "x/main") && !b("main", "Main"));
        assert!(b("release/*", "release/1.2") && !b("release/*", "release/1/2") && !b("release/*", "release") && b("release/*", "release/"));
        assert!(b("release/**", "release/1/2") && !b("release/**", "release/"));
        assert!(b("*", "main") && !b("*", "a/b") && b("**", "a/b"));
        assert!(b("v?.x", "v1.x") && !b("v?.x", "v10.x") && !b("v?.x", "v/.x"));
        assert!(b("*-lts", "node-20-lts") && !b("*-lts", "node-20-lts2"));
    }

    #[test]
    fn a_path_pattern_without_a_slash_is_the_files_name_anywhere() {
        let p = |p, n| hit(Kind::Path, p, n);
        assert!(p("*.snap", "a.snap") && p("*.snap", "src/deep/a.snap") && !p("*.snap", "a.snap/b.ts") && !p("*.snap", "a.snapx"));
        assert!(p("README.md", "docs/README.md") && p("/README.md", "README.md") && !p("/README.md", "docs/README.md"));
        assert!(p("/*.json", "a.json") && !p("/*.json", "x/a.json"));
    }

    #[test]
    fn two_stars_are_any_number_of_folders() {
        let p = |p, n| hit(Kind::Path, p, n);
        assert!(p("dist/**", "dist/a.js") && p("dist/**", "dist/x/y/a.js"));
        assert!(!p("dist/**", "dist") && !p("dist/**", "dist/") && !p("dist/**", "app/dist/a.js") && !p("dist/**", "distant/a.js"));
        assert!(p("**/dist/**", "dist/a.js") && p("**/dist/**", "app/web/dist/a.js") && !p("**/dist/**", "app/mydist/a.js"));
        assert!(p("src/**/gen.ts", "src/gen.ts") && p("src/**/gen.ts", "src/a/b/gen.ts") && !p("src/**/gen.ts", "src/a/xgen.ts") && !p("src/**/gen.ts", "srcs/gen.ts"));
        assert!(p("src/**/*.gen.*", "src/a/b.gen.ts") && !p("src/**/*.gen.*", "src/a.gen.d/b.ts"));
        assert!(p("a/**/**/b", "a/b") && p("a/**/**/b", "a/x/y/z/b"));
        assert!(p("**", "a") && p("**", "a/b/c"));
        // Brackets and braces are themselves, as real paths have them.
        assert!(p("app/[id]/*.tsx", "app/[id]/page.tsx") && !p("app/[id]/*.tsx", "app/i/page.tsx") && p("a/{b}.ts", "a/{b}.ts"));
        assert!(p("docs/*/日?.md", "docs/x/日本.md"));
    }

    #[test]
    fn what_cannot_be_a_pattern_is_refused_with_a_sentence() {
        let e = |p: &str, kind| Globs::checked(&[p.to_string()], kind, "path to ignore").unwrap_err();
        for (p, says) in [
            ("dist/", "write dist/** for everything"),
            ("/", "empty part"),
            ("a//b", "empty part"),
            ("!keep.js", "cannot be turned around"),
            ("a\\b", "write folders with /"),
            ("./dist/**", "from the repository's root"),
            ("../x", "from the repository's root"),
            ("src/**.ts", "stands alone between slashes"),
            ("***", "stands alone between slashes"),
            ("a\nb", "control character"),
        ] {
            let got = e(p, Kind::Path);
            assert!(got.starts_with("The path to ignore \"") && got.contains(says) && got.ends_with('.'), "{p:?}: {got}");
        }
        assert!(e(&"x".repeat(201), Kind::Path).contains("longer than 200 characters"));
        assert!(Globs::checked(&["é".repeat(200)], Kind::Path, "x").is_ok());
        assert!(e("/main", Kind::Branch).contains("empty part"));
        assert!(e("main/", Kind::Branch).contains("empty part"));
    }

    #[test]
    fn a_list_is_trimmed_without_blanks_or_repeats_and_has_a_limit() {
        let g = Globs::checked(&[" main ".into(), "".into(), "  ".into(), "main".into(), "release/*".into()], Kind::Branch, "base branch").unwrap();
        assert_eq!(g.patterns(), ["main", "release/*"]);
        assert_eq!(g.first_match("release/2"), Some("release/*"));
        let many = |n: usize| (0..n).map(|i| format!("b{i}")).collect::<Vec<_>>();
        assert!(Globs::checked(&many(100), Kind::Branch, "base branch").is_ok());
        assert!(Globs::checked(&many(101), Kind::Branch, "base branch").unwrap_err().contains("at most 100"));
        assert!(Globs::none().is_empty() && Globs::none().first_match("main").is_none());
        // Stored by another version with other rules: matches nothing, never panics.
        assert!(Globs::stored(&["a//b".into()], Kind::Path).is_empty());
    }

    #[test]
    fn a_hostile_pattern_takes_no_longer_than_its_size() {
        // The classic blow-up of a backtracking matcher.
        let pattern = "*a".repeat(99) + "b";
        let name = "a".repeat(4000);
        let folders = "**/a/".repeat(39) + "b";
        let path = "a/".repeat(2000) + "c";
        let started = std::time::Instant::now();
        for _ in 0..5 {
            assert!(!hit(Kind::Path, &pattern, &name));
            assert!(!hit(Kind::Path, &folders, &path));
        }
        assert!(started.elapsed().as_secs() < 5, "{:?}", started.elapsed());
    }
}
