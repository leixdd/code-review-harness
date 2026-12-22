use crate::shared::types::{owasp_full_id, DiffFile, Finding, LineKind, Severity};

/// The `source` of this tool's findings.
pub const SOURCE: &str = crate::shared::types::SECRET_SOURCE;

const REDACTED: &str = "[REDACTED]";

/// A token: `prefix` followed by at least `min` characters of its alphabet.
struct Token {
    kind: &'static str,
    prefix: &'static str,
    min: usize,
    extra: &'static str,
}

const TOKENS: [Token; 9] = [
    Token { kind: "an AWS access key id", prefix: "AKIA", min: 16, extra: "" },
    Token { kind: "a GitHub token", prefix: "ghp_", min: 30, extra: "" },
    Token { kind: "a GitHub token", prefix: "github_pat_", min: 30, extra: "_" },
    Token { kind: "a GitHub token", prefix: "gho_", min: 30, extra: "" },
    Token { kind: "a Slack token", prefix: "xoxb-", min: 20, extra: "-" },
    Token { kind: "a Slack token", prefix: "xoxp-", min: 20, extra: "-" },
    Token { kind: "an API key", prefix: "sk-", min: 24, extra: "-_" },
    Token { kind: "a Google API key", prefix: "AIza", min: 30, extra: "-_" },
    Token { kind: "a Stripe key", prefix: "sk_live_", min: 20, extra: "" },
];

/// Names that, assigned a literal, mean a secret.
const NAMES: [&str; 9] = ["password", "passwd", "secret", "api_key", "apikey", "api-key", "access_key", "auth_token", "private_key"];

/// A value that is plainly a placeholder, not a secret.
fn placeholder(value: &str) -> bool {
    let v = value.to_ascii_lowercase();
    ["example", "changeme", "change_me", "placeholder", "your_", "your-", "xxxx", "<", "${", "{{", "dummy", "test", "todo", "process.env", "os.environ", "env("]
        .iter()
        .any(|p| v.contains(p))
        || v.chars().all(|c| c == '*' || c == '.')
}

/// A page selector such as `#sign-in-name`: a `#` or `.` and then only
/// letters and hyphens. In `on ? "#sign-in-password" : "#sign-in-name"` it
/// stands where an assigned value would. One digit or any other sign and it
/// is treated as a secret again.
fn selector(value: &str) -> bool {
    value.strip_prefix(['#', '.']).is_some_and(|v| v.chars().all(|c| c.is_ascii_alphabetic() || c == '-'))
}

/// The first secret in a line: its kind and the byte range of its value.
fn find(line: &str) -> Option<(&'static str, usize, usize)> {
    if line.contains("-----BEGIN ") && line.contains("PRIVATE KEY-----") {
        let start = line.find("-----BEGIN ")?;
        return Some((PRIVATE_KEY, start, line.len()));
    }
    for t in &TOKENS {
        let mut from = 0;
        while let Some(at) = line[from..].find(t.prefix).map(|i| i + from) {
            let before_ok = at == 0 || !line.as_bytes()[at - 1].is_ascii_alphanumeric();
            let body = at + t.prefix.len();
            let len = line[body..].bytes().take_while(|b| b.is_ascii_alphanumeric() || t.extra.as_bytes().contains(b)).count();
            if before_ok && len >= t.min {
                return Some((t.kind, at, body + len));
            }
            from = body;
        }
    }
    let lower = line.to_ascii_lowercase();
    for name in NAMES {
        let Some(at) = lower.find(name) else { continue };
        let rest = &line[at + name.len()..];
        // name [closing quote] [spaces] (= | :) [spaces] quote value quote
        let after = rest.trim_start_matches(['"', '\'', ' ', '\t']);
        let Some(after) = after.strip_prefix('=').or_else(|| after.strip_prefix(':')) else { continue };
        let after = after.trim_start_matches(['>', ' ', '\t']);
        let Some(quote) = after.chars().next().filter(|c| *c == '"' || *c == '\'' || *c == '`') else { continue };
        let value_start = line.len() - after.len() + 1;
        let Some(len) = line[value_start..].find(quote) else { continue };
        let value = &line[value_start..value_start + len];
        if len >= 12 && !value.contains(' ') && !placeholder(value) && !selector(value) {
            return Some(("a password or secret written into the code", value_start, value_start + len));
        }
    }
    None
}

/// Replaces every value `find` reports in `line` with `[REDACTED]`, each
/// search starting after the last replacement, so a pattern that could
/// match the replacement itself can never loop; returns the kinds found.
fn redact_line(line: &mut String, find: impl Fn(&str) -> Option<(&'static str, usize, usize)>) -> Vec<&'static str> {
    let mut kinds = Vec::new();
    let mut from = 0;
    while from < line.len() {
        let Some((kind, start, end)) = find(&line[from..]) else { break };
        let (start, end) = (from + start, from + end);
        line.replace_range(start..end, REDACTED);
        kinds.push(kind);
        from = start + REDACTED.len();
    }
    kinds
}

const PRIVATE_KEY: &str = "a private key";

/// Whether a line can stand inside a private key block: base64, with the
/// quotes, joins and `\n` a string literal puts around it, an empty line, or
/// a header of an encrypted key.
fn key_body(line: &str) -> bool {
    let t = line.trim().trim_start_matches(['"', '\'', '`', '+', '#', '*', ' ']);
    let t = t.trim_end_matches(['"', '\'', '`', '+', ',', ';', ')', '\\', ' ']);
    let t = t.strip_suffix("\\r\\n").or_else(|| t.strip_suffix("\\n")).unwrap_or(t);
    t.starts_with("Proc-Type:") || t.starts_with("DEK-Info:") || t.bytes().all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b))
}

/// Blanks the lines between the BEGIN and END of a private key, from either
/// end, as a hunk may show only one of them; returns which lines it blanked.
/// It stops at the first line that cannot be part of a key.
fn redact_key_bodies(lines: &mut [&mut String]) -> Vec<usize> {
    let marks = |l: &str, word: &str| l.contains(word) && l.contains("PRIVATE KEY-----");
    let mut body = std::collections::BTreeSet::new();
    for (i, line) in lines.iter().enumerate() {
        if marks(line, "-----BEGIN ") && !line.contains("-----END ") {
            body.extend((i + 1..lines.len()).take_while(|&n| key_body(lines[n])));
        }
        if marks(line, "-----END ") && !line.contains("-----BEGIN ") {
            body.extend((0..i).rev().take_while(|&n| key_body(lines[n])));
        }
    }
    let body: Vec<usize> = body.into_iter().filter(|&n| !lines[n].trim().is_empty()).collect();
    for &n in &body {
        *lines[n] = REDACTED.to_string();
    }
    body
}

/// Redacts what looks like a secret in every line of every file (the ones
/// that will not be sent too), removed and unchanged lines and the hunk
/// headers included: a model is sent those as well. Only an added line is
/// reported, numbered from `first_id`. A line is scanned until it holds no
/// more secrets.
pub fn scan_and_redact(files: &mut [DiffFile], first_id: usize) -> Vec<Finding> {
    let mut findings = Vec::new();
    for file in files.iter_mut().filter(|f| !f.binary) {
        let path = file.path.clone();
        for hunk in &mut file.hunks {
            redact_line(&mut hunk.header, find);
            let body = redact_key_bodies(&mut hunk.lines.iter_mut().map(|l| &mut l.text).collect::<Vec<_>>());
            // A key whose BEGIN line is not itself added is reported once, at
            // its first added line.
            let mut in_key = false;
            for (i, line) in hunk.lines.iter_mut().enumerate() {
                let mut kinds: Vec<&'static str> = Vec::new();
                for kind in redact_line(&mut line.text, find) {
                    if !kinds.contains(&kind) {
                        kinds.push(kind);
                    }
                }
                if line.kind != LineKind::Added {
                    in_key &= body.contains(&i);
                    continue;
                }
                if body.contains(&i) {
                    if !in_key {
                        kinds.push(PRIVATE_KEY);
                    }
                    in_key = true;
                } else if !line.text.trim().is_empty() {
                    in_key = kinds.contains(&PRIVATE_KEY);
                }
                for kind in kinds {
                    findings.push(Finding {
                        id: format!("f-{}", first_id + findings.len()),
                        file: path.clone(),
                        line: line.new.unwrap_or(0),
                        severity: Severity::Critical,
                        title: format!("This line adds what looks like {kind}"),
                        comment: format!(
                            "The added line holds what looks like {kind}. If it is real, take it out of the code, load it from the environment or a secret store, and revoke and replace it: once committed it stays in the history. The value was redacted before the diff was sent for review."
                        ),
                        suggestion: None,
                        source: SOURCE.to_string(),
                        check: None,
                        // Hard-coded credentials: CWE-798 is in A07:2025, Authentication Failures.
                        owasp: Some(owasp_full_id(7)),
                        cwe: Some("CWE-798".to_string()),
                    });
                }
            }
        }
    }
    findings
}

/// Redacts what looks like a secret in plain lines (unchanged code read
/// as context), the same patterns and the same replacement as the diff
/// gets, and returns how many values were taken out. Nothing is reported:
/// these lines are not part of the change.
pub fn redact_lines(lines: &mut [String]) -> usize {
    let mut n = redact_key_bodies(&mut lines.iter_mut().collect::<Vec<_>>()).len();
    for line in lines.iter_mut() {
        n += redact_line(line, find).len();
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::types::{DiffLine, FileStatus, Hunk};

    /// A fake AWS key id, built from two pieces so that no line of this
    /// file holds a whole key-shaped literal (the reviewer reviews itself).
    fn fake_key() -> String {
        ["AKIA", "IOSFODNN7ABCDEFG"].concat()
    }

    fn file(lines: &[&str]) -> DiffFile {
        let lines = lines.iter().enumerate().map(|(i, t)| DiffLine { kind: LineKind::Added, old: None, new: Some(i as u32 + 1), text: t.to_string() }).collect();
        DiffFile { path: "config.ts".into(), old_path: None, status: FileStatus::Added, binary: false, hunks: vec![Hunk { old_start: 0, new_start: 1, header: String::new(), lines }] }
    }

    #[test]
    fn secrets_are_found_redacted_and_never_repeated() {
        let first = format!("const key = \"{}\";", fake_key());
        let mut files = [file(&[
            &first,
            "  password: 'hunter2hunter2hunter2',",
            "-----BEGIN RSA PRIVATE KEY-----",
            "headers[\"x\"] = \"sk-abcdefghijklmnopqrstuvwxyz012345\"",
            "API_KEY = \"9f8e7d6c5b4a39281706f5e4\"",
        ])];
        let found = scan_and_redact(&mut files, 1);
        assert_eq!(found.iter().map(|f| f.line).collect::<Vec<_>>(), [1, 2, 3, 4, 5]);
        assert_eq!(found[4].id, "f-5");
        let text: String = files[0].hunks[0].lines.iter().map(|l| l.text.clone()).collect::<Vec<_>>().join("\n");
        for secret in [fake_key().as_str(), "hunter2", "sk-abcdefghij", "9f8e7d6c", "BEGIN RSA"] {
            assert!(!text.contains(secret), "{secret} is still in the diff");
            assert!(found.iter().all(|f| !f.comment.contains(secret) && !f.title.contains(secret)));
        }
        assert_eq!(text.matches(REDACTED).count(), 5);
        // Hard-coded credentials: A07:2025 (Authentication Failures), CWE-798.
        assert!(found.iter().all(|f| f.owasp.as_deref() == Some("A07:2025") && f.cwe.as_deref() == Some("CWE-798")));
    }

    #[test]
    fn ordinary_code_and_placeholders_are_left_alone() {
        let lines = [
            "const password = process.env.DB_PASSWORD;",
            "password: \"<your password here>\",",
            "let secret = \"changeme-please-now\";",
            "const task = \"ask-the-user-for-their-name-first\";",
            "apiKey: \"short\",",
            "// the password field is required",
            "const token = getToken(\"primary-account-token\");",
            "f.querySelector(before ? \"#sign-in-password\" : \"#sign-in-name\").focus();",
        ];
        let mut files = [file(&lines)];
        assert!(scan_and_redact(&mut files, 1).is_empty());
        assert_eq!(files[0].hunks[0].lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(), lines);
    }

    #[test]
    fn only_a_plain_selector_is_let_through() {
        let lines = ["password: \"#sign-in-name1\",", "password: \"#Tr0ub4dor-and-3\",", "password: \"#correct_horse_battery\",", "password: \"correct-horse-battery\","];
        let mut files = [file(&lines)];
        assert_eq!(scan_and_redact(&mut files, 1).len(), lines.len());
    }

    #[test]
    fn plain_lines_are_redacted_alike() {
        let mut lines = vec![format!("const key = \"{}\"; const k2 = \"{}\";", fake_key(), fake_key()), "let x = 1;".to_string()];
        assert_eq!(redact_lines(&mut lines), 2);
        assert_eq!(lines, ["const key = \"[REDACTED]\"; const k2 = \"[REDACTED]\";", "let x = 1;"]);
    }

    #[test]
    fn a_pattern_that_matches_its_own_replacement_cannot_loop() {
        // A finder that matches the replacement itself, and anything else.
        let greedy = |s: &str| s.find('[').or_else(|| s.find('x')).map(|i| ("a secret", i, i + 1));
        let mut line = "x and x".to_string();
        let kinds = redact_line(&mut line, greedy);
        assert_eq!(line, "[REDACTED] and [REDACTED]");
        assert_eq!(kinds.len(), 2);
    }

    #[test]
    fn removed_and_unchanged_lines_are_redacted_and_not_reported() {
        let line = format!("key = \"{}\"", fake_key());
        for kind in [LineKind::Removed, LineKind::Context] {
            let mut files = [file(&[&line])];
            files[0].hunks[0].lines[0].kind = kind;
            files[0].hunks[0].header = line.clone();
            assert!(scan_and_redact(&mut files, 1).is_empty());
            assert_eq!(files[0].hunks[0].lines[0].text, "key = \"[REDACTED]\"");
            assert_eq!(files[0].hunks[0].header, "key = \"[REDACTED]\"");
        }
    }

    const BODY: [&str; 2] = ["MIIEpAIBAAKCAQEAfakefakefakefakefakefakefakefakefakefakefakefake", "c2hvcnQ="];

    #[test]
    fn a_whole_private_key_is_redacted_and_reported_once() {
        let mut files = [file(&["let before = 1;", "-----BEGIN RSA PRIVATE KEY-----", "Proc-Type: 4,ENCRYPTED", "", BODY[0], BODY[1], "-----END RSA PRIVATE KEY-----", "let after = 2;"])];
        assert_eq!(scan_and_redact(&mut files, 1).iter().map(|f| f.line).collect::<Vec<_>>(), [2]);
        let text: Vec<&str> = files[0].hunks[0].lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(text, ["let before = 1;", REDACTED, REDACTED, "", REDACTED, REDACTED, "-----END RSA PRIVATE KEY-----", "let after = 2;"]);

        // In a string literal, line by line.
        for end in ["\\n", "\\r\\n"] {
            let mut lines: Vec<String> = [format!("k = \"-----BEGIN PRIVATE KEY-----{end}\" +"), format!("  \"{}{end}\" +", BODY[0]), "  \"-----END PRIVATE KEY-----\";".into(), "run();".into()].to_vec();
            redact_lines(&mut lines);
            assert!(lines.iter().all(|l| !l.contains("MIIE")), "{lines:?}");
            assert_eq!(lines[3], "run();");
        }
    }

    #[test]
    fn a_key_replaced_between_unchanged_marks_is_redacted_on_both_sides() {
        let whole = ["-----BEGIN PRIVATE KEY-----", BODY[0], BODY[0], BODY[1], "-----END PRIVATE KEY-----"];
        // The whole block, then a hunk that starts after BEGIN, then one that ends before END.
        for part in [&whole[..], &whole[1..], &whole[..4]] {
            let mut files = [file(part)];
            let removed = part.iter().position(|l| *l == BODY[0]).unwrap();
            for (i, line) in files[0].hunks[0].lines.iter_mut().enumerate() {
                line.kind = if part[i].starts_with("-----") { LineKind::Context } else if i == removed { LineKind::Removed } else { LineKind::Added };
            }
            let found = scan_and_redact(&mut files, 1);
            assert_eq!(found.iter().map(|f| f.line as usize).collect::<Vec<_>>(), [removed + 2]);
            assert!(files[0].hunks[0].lines.iter().all(|l| !BODY.contains(&l.text.as_str())));
        }
    }
}
