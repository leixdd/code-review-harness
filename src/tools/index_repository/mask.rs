//! A line scanner's view of a source file: the text of strings and
//! comments replaced by spaces (quotes kept), so braces, keywords and names
//! inside them are never read as code. As good as a line scanner can be:
//! a regular expression literal in JavaScript, or an unusual raw string, can
//! still mislead it.

/// The languages indexed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Rust,
    /// JavaScript and TypeScript, JSX and TSX included.
    Js,
    Python,
}

/// The language of a path, by its extension; `None`: not indexed.
pub fn lang_of(path: &str) -> Option<Lang> {
    let ext = path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase())?;
    match ext.as_str() {
        "rs" => Some(Lang::Rust),
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "mts" | "cts" => Some(Lang::Js),
        "py" | "pyi" => Some(Lang::Python),
        _ => None,
    }
}

/// The file's lines with strings and comments blanked: each masked line has
/// the same characters as the original line where it is code.
pub fn mask(text: &str, lang: Lang) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out: Vec<char> = Vec::with_capacity(chars.len());
    let mut i = 0;
    let n = chars.len();
    let at = |i: usize| chars.get(i).copied().unwrap_or('\0');
    // Blanks chars[from..to] (keeping line breaks) onto `out`.
    let blank = |out: &mut Vec<char>, from: usize, to: usize| {
        for c in &chars[from..to.min(n)] {
            out.push(if *c == '\n' { '\n' } else { ' ' });
        }
    };
    while i < n {
        let c = chars[i];
        let line_comment = match lang {
            Lang::Python => c == '#',
            _ => c == '/' && at(i + 1) == '/',
        };
        if line_comment {
            let end = chars[i..].iter().position(|c| *c == '\n').map(|p| i + p).unwrap_or(n);
            blank(&mut out, i, end);
            i = end;
            continue;
        }
        if lang != Lang::Python && c == '/' && at(i + 1) == '*' {
            // Rust's block comments nest; JavaScript's do not.
            let mut depth = 1;
            let mut j = i + 2;
            while j < n && depth > 0 {
                if chars[j] == '*' && at(j + 1) == '/' {
                    depth -= 1;
                    j += 2;
                } else if lang == Lang::Rust && chars[j] == '/' && at(j + 1) == '*' {
                    depth += 1;
                    j += 2;
                } else {
                    j += 1;
                }
            }
            blank(&mut out, i, j);
            i = j;
            continue;
        }
        match (lang, c) {
            // Python: '...', "...", '''...''', """...""" (prefixes are code).
            (Lang::Python, '"' | '\'') => {
                let q = if at(i + 1) == c && at(i + 2) == c { 3 } else { 1 };
                let mut j = i + q;
                let mut closed = false;
                while j < n {
                    if chars[j] == '\\' {
                        j += 2;
                    } else if q == 1 && chars[j] == '\n' {
                        break;
                    } else if chars[j] == c && (q == 1 || (at(j + 1) == c && at(j + 2) == c)) {
                        closed = true;
                        break;
                    } else {
                        j += 1;
                    }
                }
                let j = j.min(n);
                out.extend(&chars[i..i + q]);
                blank(&mut out, i + q, j);
                if closed {
                    out.extend(&chars[j..j + q]);
                    i = j + q;
                } else {
                    i = j;
                }
                continue;
            }
            // JavaScript: '...', "..." on one line; `...` across lines.
            (Lang::Js, '"' | '\'' | '`') => {
                let mut j = i + 1;
                while j < n && chars[j] != c && (c == '`' || chars[j] != '\n') {
                    j += if chars[j] == '\\' { 2 } else { 1 };
                }
                let j = j.min(n);
                out.push(c);
                blank(&mut out, i + 1, j);
                if j < n && chars[j] == c {
                    out.push(c);
                    i = j + 1;
                } else {
                    i = j;
                }
                continue;
            }
            // Rust: "...", r"...", r#"..."#, b"..."; 'x' and '\n' (not 'a lifetimes).
            // A `b` or `c` before the `r` (`br"…"`, `cr#"…"#`) is still a raw string.
            (Lang::Rust, 'r')
                if (at(i + 1) == '"' || (at(i + 1) == '#' && (at(i + 2) == '"' || at(i + 2) == '#')))
                    && (i == 0 || !is_ident(chars[i - 1]) || (matches!(chars[i - 1], 'b' | 'c') && (i == 1 || !is_ident(chars[i - 2])))) =>
            {
                let hashes = chars[i + 1..].iter().take_while(|c| **c == '#').count();
                let open = i + 1 + hashes;
                if at(open) == '"' {
                    let mut j = open + 1;
                    while j < n && !(chars[j] == '"' && chars[j + 1..].iter().take(hashes).filter(|c| **c == '#').count() == hashes) {
                        j += 1;
                    }
                    out.extend(&chars[i..=open]);
                    blank(&mut out, open + 1, j);
                    let end = (j + 1 + hashes).min(n);
                    out.extend(&chars[j.min(n)..end]);
                    i = end;
                    continue;
                }
                out.push(c);
                i += 1;
                continue;
            }
            (Lang::Rust, '"') => {
                let mut j = i + 1;
                while j < n && chars[j] != '"' {
                    j += if chars[j] == '\\' { 2 } else { 1 };
                }
                let j = j.min(n);
                out.push('"');
                blank(&mut out, i + 1, j);
                if j < n {
                    out.push('"');
                }
                i = j + 1;
                continue;
            }
            (Lang::Rust, '\'') => {
                // A character literal: '\x', '\u{..}', or one character then '.
                let end = if at(i + 1) == '\\' {
                    // After the escaped character: `'\''` closes at its last quote.
                    chars.get(i + 3..).and_then(|rest| rest.iter().take(12).position(|c| *c == '\'')).map(|p| i + 3 + p)
                } else if at(i + 2) == '\'' {
                    Some(i + 2)
                } else {
                    None
                };
                match end {
                    Some(e) => {
                        out.push('\'');
                        blank(&mut out, i + 1, e);
                        out.push('\'');
                        i = e + 1;
                    }
                    None => {
                        out.push(c);
                        i += 1;
                    }
                }
                continue;
            }
            _ => {}
        }
        out.push(c);
        i += 1;
    }
    let masked: String = out.into_iter().collect();
    let mut lines: Vec<String> = masked.split('\n').map(str::to_owned).collect();
    if text.ends_with('\n') {
        lines.pop();
    }
    lines
}

pub fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// A masked line's tokens: names (letters, digits, `_`, `$`) and single
/// punctuation characters.
pub fn tokens(line: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    for (i, c) in line.char_indices() {
        if is_ident(c) {
            if start.is_none() {
                start = Some(i);
            }
            continue;
        }
        if let Some(s) = start.take() {
            out.push(&line[s..i]);
        }
        if !c.is_whitespace() {
            out.push(&line[i..i + c.len_utf8()]);
        }
    }
    if let Some(s) = start {
        out.push(&line[s..]);
    }
    out
}

/// Whether a token is a name (not punctuation, not a number).
pub fn is_name(t: &str) -> bool {
    t.chars().next().is_some_and(|c| c.is_alphabetic() || c == '_' || c == '$')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_and_comments_are_blanked_and_code_kept() {
        let m = mask("let s = \"a { b\"; // }\nlet c = '{'; let l: &'a str = x;\n/* { /* } */ */ fn f() {}\n", Lang::Rust);
        assert_eq!(m[0], "let s = \"     \";     ");
        assert_eq!(m[1], "let c = ' '; let l: &'a str = x;");
        assert_eq!(m[2].trim(), "fn f() {}");
        // An escaped quote as a character, then code with braces.
        let m = mask("let q = '\\''; fn g() { \"}\" }\n", Lang::Rust);
        assert_eq!(m[0], "let q = '  '; fn g() { \" \" }", "{:?}", m[0]);
        // Raw byte and raw C strings are raw.
        let m = mask("let a = br#\"x \" { \"#; let b = cr\"\\\"; fn h() {}\n", Lang::Rust);
        assert!(m[0].ends_with("fn h() {}") && m[0].matches('{').count() == 1, "{:?}", m[0]);
        let m = mask("const t = `a ${x} {`;\nconst r = 'it\\'s {';\n", Lang::Js);
        assert_eq!(m[0].matches('{').count(), 0, "{:?}", m[0]);
        assert_eq!(m[1].matches('{').count(), 0, "{:?}", m[1]);
        let m = mask("x = \"\"\"doc {\nstill doc\"\"\"\ny = 1  # {\n", Lang::Python);
        assert_eq!(m.len(), 3);
        assert!(!m.iter().any(|l| l.contains('{')), "{m:?}");
        assert_eq!(m[2].trim_end(), "y = 1");
        let m = mask("let r = r#\"a \" { \"#; let b = 1;\n", Lang::Rust);
        assert!(!m[0].contains('{') && m[0].ends_with("let b = 1;"), "{:?}", m[0]);
        assert_eq!(tokens("pub(crate) fn f<'a>(x: &str)"), ["pub", "(", "crate", ")", "fn", "f", "<", "'", "a", ">", "(", "x", ":", "&", "str", ")"]);
        assert_eq!((lang_of("a/b.TSX"), lang_of("x.py"), lang_of("README.md")), (Some(Lang::Js), Some(Lang::Python), None));
    }
}
