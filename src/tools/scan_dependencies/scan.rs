use super::extract::Found;
use crate::shared::types::{owasp_full_id, Finding, Severity};
use crate::shared::unseen::cleared;
use crate::shared::vulns::{Package, Vulnerability, VulnSource};

/// The `source` of this tool's findings.
pub const SOURCE: &str = crate::shared::types::DEPENDENCY_SOURCE;

/// Findings reported at most; the last one says how many more there are.
pub const MAX_FINDINGS: usize = 50;

/// An advisory's summary is cut to this many characters.
const MAX_SUMMARY: usize = 500;

/// What the scan found, and the sources it could not use.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Scan {
    pub findings: Vec<Finding>,
    /// Each source that could not be used, as a sentence: `OSV.dev could
    /// not be reached (…)`. The caller must not read the scan as clean.
    pub unreachable: Vec<String>,
    /// What a source answered for only in part: `(file, reason)`, one per
    /// dependency file and reason, the reason a sentence with the count and
    /// the packages (`known vulnerabilities could not be checked in full for
    /// 2 packages (a 1.0.0, b 2.0.0): OSV.dev: 1 of its advisories could not
    /// be read (…)`). The caller must not read these files as clean.
    pub unchecked: Vec<(String, String)>,
    /// Vulnerabilities found past `MAX_FINDINGS`, not reported one by one.
    pub more: usize,
}

/// A finding's severity from a vulnerability's score: 9.0 or more, or known
/// to be exploited, is critical; 7.0 major; 4.0 minor; below, trivial; no
/// score, minor.
pub fn severity_for(score: Option<f64>, known_exploited: bool) -> Severity {
    match score {
        _ if known_exploited => Severity::Critical,
        None => Severity::Minor,
        Some(s) if s >= 9.0 => Severity::Critical,
        Some(s) if s >= 7.0 => Severity::Major,
        Some(s) if s >= 4.0 => Severity::Minor,
        Some(_) => Severity::Trivial,
    }
}

/// A vulnerability's ids: its own and its aliases.
fn ids_of(v: &Vulnerability) -> impl Iterator<Item = &str> {
    std::iter::once(v.id.as_str()).chain(v.aliases.iter().map(String::as_str))
}

/// Folds `v` into `kept`: the first is kept; the higher score (so one
/// vulnerability is never shown less serious than an advisory rates it), a
/// summary it lacks, fixed versions and ids it does not list are taken
/// from the other.
fn fold(kept: &mut Vulnerability, v: Vulnerability) {
    if v.severity.is_some() && (kept.severity.is_none() || v.severity > kept.severity) {
        (kept.severity, kept.rating) = (v.severity, v.rating);
    }
    if kept.summary.trim().is_empty() {
        kept.summary = v.summary;
    }
    for f in v.fixed_in {
        if !kept.fixed_in.contains(&f) {
            kept.fixed_in.push(f);
        }
    }
    for a in std::iter::once(v.id).chain(v.aliases) {
        if a != kept.id && !kept.aliases.contains(&a) {
            kept.aliases.push(a);
        }
    }
    kept.aliases.sort_by_key(|a| !a.starts_with("CVE-"));
    kept.known_exploited |= v.known_exploited;
}

/// The advisories of one package, those that are the same vulnerability
/// merged: two are the same when they share an id, and sameness carries
/// over (A and C are the same when A shares an id with B and B with C),
/// so the groups are the connected components (union-find). Each group is
/// its first advisory with the others folded in; groups keep the order of
/// their first advisory.
fn merged(vulns: Vec<Vulnerability>) -> Vec<Vulnerability> {
    let n = vulns.len();
    let mut parent: Vec<usize> = (0..n).collect();
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    let mut first_with: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for (i, v) in vulns.iter().enumerate() {
        for id in ids_of(v) {
            match first_with.get(id) {
                Some(&j) => {
                    let (a, b) = (root(&mut parent, i), root(&mut parent, j));
                    if a != b {
                        // The earlier one stays the root.
                        parent[a.max(b)] = a.min(b);
                    }
                }
                None => {
                    first_with.insert(id, i);
                }
            }
        }
    }
    let roots: Vec<usize> = (0..n).map(|i| root(&mut parent, i)).collect();
    let mut groups: Vec<(usize, Vulnerability)> = Vec::new();
    for (i, v) in vulns.into_iter().enumerate() {
        match groups.iter_mut().find(|(r, _)| *r == roots[i]) {
            Some((_, kept)) => fold(kept, v),
            None => groups.push((roots[i], v)),
        }
    }
    groups.into_iter().map(|(_, v)| v).collect()
}

/// Text from a source, as a finding holds it: no control characters, at
/// most `max` characters (then `…`).
fn clean(s: &str, max: usize) -> String {
    let s: String = cleared(s).trim().chars().map(|c| if c.is_control() && c != '\n' { ' ' } else { c }).collect();
    if s.chars().count() > max {
        s.chars().take(max).collect::<String>().trim_end().to_string() + "…"
    } else {
        s
    }
}

/// The source's ids, as text: short, plain characters only.
fn id_ok(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || "-_.:".contains(c))
}

fn finding(found: &Found, v: &Vulnerability) -> Finding {
    let p = &found.package;
    let mut comment = clean(&v.summary, MAX_SUMMARY);
    if comment.is_empty() {
        comment = "The advisory gives no summary.".into();
    }
    if !comment.ends_with(['.', '!', '?', '…']) {
        comment.push('.');
    }
    if let Some(rating) = &v.rating {
        comment.push_str(&format!(" Severity: {rating}."));
    }
    let fixed: Vec<String> = v.fixed_in.iter().map(|f| clean(f, 64)).collect();
    if !fixed.is_empty() {
        comment.push_str(&format!(" Fixed in: {}.", fixed.join(", ")));
    }
    if v.known_exploited {
        comment.push_str(" Listed by CISA as exploited in the wild.");
    }
    // Each id once, in order (an id repeated anywhere is not shown twice).
    let mut ids: Vec<&str> = Vec::new();
    for i in ids_of(v).filter(|i| id_ok(i)) {
        if !ids.contains(&i) {
            ids.push(i);
        }
    }
    if !ids.is_empty() {
        comment.push_str(&format!(" Advisory: {}.", ids.join(", ")));
    }
    let shown = Some(v.display_id()).filter(|i| id_ok(i)).unwrap_or("an advisory");
    Finding {
        id: String::new(),
        file: found.file.clone(),
        line: found.line,
        severity: severity_for(v.severity, v.known_exploited),
        title: format!("`{}` `{}` has a known vulnerability ({shown})", p.name, p.version),
        comment,
        suggestion: None,
        source: SOURCE.to_string(),
        check: None,
        // Dependency on a vulnerable third-party component: CWE-1395 is in
        // A03:2025, Software Supply Chain Failures.
        owasp: Some(owasp_full_id(3)),
        cwe: Some("CWE-1395".into()),
    }
}

/// A source's failure as a sentence: `OSV.dev could not be reached (no
/// connection)`.
fn unreachable(source: &dyn VulnSource, e: &anyhow::Error) -> String {
    let text = format!("{e:#}");
    let why = text.strip_prefix(&format!("{}: ", source.name())).unwrap_or(&text);
    format!("{} could not be reached ({})", source.name(), clean(why, 160))
}

/// Looks the packages up in every source, lets each source mark what was
/// found (KEV), and makes a finding per package and vulnerability, most
/// serious first, at most `MAX_FINDINGS`. A source that fails is named in
/// `unreachable` and the rest go on.
pub fn scan(found: &[Found], sources: &[&dyn VulnSource]) -> Scan {
    let mut out = Scan::default();
    if found.is_empty() || sources.is_empty() {
        return out;
    }
    let packages: Vec<Package> = found.iter().map(|f| f.package.clone()).collect();
    // By the package's index in the request: a source's answer is matched
    // by index, never by how it spells the package.
    let mut per_package: Vec<Vec<Vulnerability>> = vec![Vec::new(); packages.len()];
    let mut partial: Vec<(usize, String)> = Vec::new();
    for source in sources {
        match source.lookup(&packages) {
            Ok(answer) => {
                for (i, vulns) in answer.found {
                    if let Some(list) = per_package.get_mut(i) {
                        list.extend(vulns);
                    }
                }
                partial.extend(answer.unchecked.into_iter().filter(|(i, _)| *i < packages.len()).map(|(i, why)| (i, format!("{}: {}", source.name(), clean(&why, 160)))));
            }
            Err(e) => out.unreachable.push(unreachable(*source, &e)),
        }
    }
    for list in per_package.iter_mut() {
        *list = merged(std::mem::take(list));
    }
    for source in sources {
        let mut all: Vec<Vulnerability> = per_package.iter().flatten().cloned().collect();
        if all.is_empty() {
            break;
        }
        match source.mark(&mut all) {
            Ok(()) => {
                let mut marked = all.into_iter();
                for v in per_package.iter_mut().flatten() {
                    *v = marked.next().expect("as many as were taken");
                }
            }
            Err(e) => out.unreachable.push(unreachable(*source, &e)),
        }
    }
    // What was answered in part, one sentence per file and reason.
    let mut groups: Vec<(String, String, Vec<usize>)> = Vec::new();
    for (i, why) in partial {
        let file = found[i].file.clone();
        match groups.iter_mut().find(|(f, w, _)| *f == file && *w == why) {
            Some((_, _, list)) => list.push(i),
            None => groups.push((file, why, vec![i])),
        }
    }
    for (file, why, list) in groups {
        let names: Vec<String> = list.iter().take(5).map(|&i| format!("{} {}", packages[i].name, packages[i].version)).collect();
        let more = if list.len() > 5 { format!(" and {} more", list.len() - 5) } else { String::new() };
        let count = if list.len() == 1 { "1 package".to_string() } else { format!("{} packages", list.len()) };
        out.unchecked.push((file, format!("known vulnerabilities could not be checked in full for {count} ({}{more}): {why}", names.join(", "))));
    }
    let mut all: Vec<Finding> = Vec::new();
    for (f, vulns) in found.iter().zip(&per_package) {
        all.extend(vulns.iter().map(|v| finding(f, v)));
    }
    // Stable: within a severity, the order of the files and lines.
    all.sort_by_key(|f| f.severity);
    out.more = all.len().saturating_sub(MAX_FINDINGS);
    all.truncate(MAX_FINDINGS);
    if out.more > 0 {
        if let Some(last) = all.last_mut() {
            last.comment.push_str(&format!(
                " This change's dependencies have {} more known {} not listed here (at most {MAX_FINDINGS} are).",
                out.more,
                if out.more == 1 { "vulnerability" } else { "vulnerabilities" }
            ));
        }
    }
    out.findings = all;
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::vulns::Answer;
    use anyhow::{bail, Result};
    use std::sync::Mutex;

    fn found(name: &str, version: &str, line: u32) -> Found {
        Found { file: "package-lock.json".into(), line, package: Package { ecosystem: "npm".into(), name: name.into(), version: version.into() } }
    }

    fn vuln(id: &str, aliases: &[&str], score: Option<f64>) -> Vulnerability {
        Vulnerability {
            id: id.into(),
            aliases: aliases.iter().map(|a| a.to_string()).collect(),
            summary: "Prototype pollution in minimist".into(),
            severity: score,
            rating: score.map(|s| format!("CVSS 3.1 base score {s:.1}")),
            fixed_in: vec!["0.2.4".into(), "1.2.6".into()],
            known_exploited: false,
            source: "osv".into(),
        }
    }

    /// Answers from a fixed table; records what it was asked.
    struct Table {
        answers: Vec<(Package, Vec<Vulnerability>)>,
        asked: Mutex<Vec<Package>>,
    }
    impl VulnSource for Table {
        fn id(&self) -> &'static str {
            "osv"
        }
        fn name(&self) -> &'static str {
            "OSV.dev"
        }
        fn lookup(&self, packages: &[Package]) -> Result<Answer> {
            self.asked.lock().unwrap().extend(packages.iter().cloned());
            let found = packages.iter().enumerate().filter_map(|(i, p)| self.answers.iter().find(|(q, _)| q == p).map(|(_, v)| (i, v.clone()))).collect();
            Ok(Answer { found, unchecked: vec![] })
        }
    }

    /// Marks CVE-2021-44906 as exploited.
    struct Exploited;
    impl VulnSource for Exploited {
        fn id(&self) -> &'static str {
            "kev"
        }
        fn name(&self) -> &'static str {
            "CISA KEV"
        }
        fn lookup(&self, _: &[Package]) -> Result<Answer> {
            Ok(Answer::default())
        }
        fn mark(&self, found: &mut [Vulnerability]) -> Result<()> {
            for v in found {
                v.known_exploited |= v.cves().contains(&"CVE-2021-44906");
            }
            Ok(())
        }
    }

    struct Down;
    impl VulnSource for Down {
        fn id(&self) -> &'static str {
            "kev"
        }
        fn name(&self) -> &'static str {
            "CISA KEV"
        }
        fn lookup(&self, _: &[Package]) -> Result<Answer> {
            Ok(Answer::default())
        }
        fn mark(&self, _: &mut [Vulnerability]) -> Result<()> {
            bail!("CISA KEV: no answer in time")
        }
    }

    #[test]
    fn severity_follows_the_score_at_each_edge_and_exploited_is_critical() {
        for (score, want) in [
            (Some(10.0), Severity::Critical),
            (Some(9.0), Severity::Critical),
            (Some(8.99), Severity::Major),
            (Some(7.0), Severity::Major),
            (Some(6.99), Severity::Minor),
            (Some(4.0), Severity::Minor),
            (Some(3.99), Severity::Trivial),
            (Some(0.0), Severity::Trivial),
            (None, Severity::Minor),
        ] {
            assert_eq!(severity_for(score, false), want, "{score:?}");
        }
        assert_eq!(severity_for(Some(3.0), true), Severity::Critical);
        assert_eq!(severity_for(None, true), Severity::Critical);
    }

    #[test]
    fn a_finding_names_the_package_the_cve_the_fix_and_carries_its_tags() {
        let minimist = found("minimist", "0.0.8", 19);
        let table = Table { answers: vec![(minimist.package.clone(), vec![vuln("GHSA-xvch-5gv4-984h", &["CVE-2021-44906"], Some(9.8))])], asked: Mutex::new(vec![]) };
        let s = scan(&[minimist.clone(), found("left-pad", "1.3.0", 30)], &[&table]);
        assert_eq!((s.unreachable.len(), s.more, s.findings.len()), (0, 0, 1));
        assert_eq!(table.asked.lock().unwrap().len(), 2);
        let f = &s.findings[0];
        assert_eq!((f.file.as_str(), f.line, f.severity, f.source.as_str()), ("package-lock.json", 19, Severity::Critical, SOURCE));
        assert_eq!(f.title, "`minimist` `0.0.8` has a known vulnerability (CVE-2021-44906)");
        assert_eq!(
            f.comment,
            "Prototype pollution in minimist. Severity: CVSS 3.1 base score 9.8. Fixed in: 0.2.4, 1.2.6. Advisory: GHSA-xvch-5gv4-984h, CVE-2021-44906."
        );
        assert_eq!((f.owasp.as_deref(), f.cwe.as_deref(), f.check.is_none()), (Some("A03:2025"), Some("CWE-1395"), true));
        // No CVE: named by its own id; a long summary is cut.
        let mut long = vuln("RUSTSEC-2020-0001", &[], None);
        long.summary = "x".repeat(900);
        long.fixed_in.clear();
        let table = Table { answers: vec![(minimist.package.clone(), vec![long])], asked: Mutex::new(vec![]) };
        let f = &scan(std::slice::from_ref(&minimist), &[&table]).findings[0];
        assert!(f.title.ends_with("(RUSTSEC-2020-0001)") && f.severity == Severity::Minor);
        assert!(f.comment.starts_with(&format!("{}… Advisory: RUSTSEC-2020-0001.", "x".repeat(500))) && !f.comment.contains("Fixed in"), "{}", f.comment);
    }

    #[test]
    fn kev_raises_an_exploited_vulnerability_to_critical_and_says_so() {
        let minimist = found("minimist", "0.0.8", 19);
        let table = Table { answers: vec![(minimist.package.clone(), vec![vuln("GHSA-a", &["CVE-2021-44906"], Some(5.6)), vuln("GHSA-b", &["CVE-2020-7598"], Some(5.6))])], asked: Mutex::new(vec![]) };
        let s = scan(&[minimist], &[&table, &Exploited]);
        let got: Vec<(&str, Severity, bool)> = s.findings.iter().map(|f| (f.title.as_str(), f.severity, f.comment.contains("Listed by CISA as exploited in the wild."))).collect();
        assert_eq!(
            got,
            [
                ("`minimist` `0.0.8` has a known vulnerability (CVE-2021-44906)", Severity::Critical, true),
                ("`minimist` `0.0.8` has a known vulnerability (CVE-2020-7598)", Severity::Minor, false)
            ]
        );
    }

    #[test]
    fn the_same_cve_under_two_advisories_is_one_finding() {
        let minimist = found("minimist", "0.0.8", 19);
        let ghsa = vuln("GHSA-a", &["CVE-2021-44906", "PYSEC-1"], None);
        let mut pysec = vuln("PYSEC-1", &["CVE-2021-44906", "GHSA-a"], Some(9.8));
        pysec.fixed_in = vec!["1.2.6".into(), "9.9.9".into()];
        let table = Table { answers: vec![(minimist.package.clone(), vec![ghsa, pysec, vuln("GHSA-b", &["CVE-2020-7598"], Some(5.6))])], asked: Mutex::new(vec![]) };
        let s = scan(&[minimist], &[&table]);
        assert_eq!(s.findings.len(), 2);
        let f = &s.findings[0];
        assert_eq!(f.severity, Severity::Critical);
        assert!(f.comment.contains("Fixed in: 0.2.4, 1.2.6, 9.9.9.") && f.comment.ends_with("Advisory: GHSA-a, CVE-2021-44906, PYSEC-1."), "{}", f.comment);
    }

    #[test]
    fn a_source_that_fails_is_named_and_the_others_still_report() {
        let minimist = found("minimist", "0.0.8", 19);
        let table = Table { answers: vec![(minimist.package.clone(), vec![vuln("GHSA-a", &["CVE-2021-44906"], Some(9.8))])], asked: Mutex::new(vec![]) };
        let s = scan(&[minimist], &[&table, &Down]);
        assert_eq!(s.findings.len(), 1);
        assert_eq!(s.unreachable, ["CISA KEV could not be reached (no answer in time)"]);
        // Nothing to look up, or no source: nothing is asked.
        assert_eq!(scan(&[], &[&table]), Scan::default());
        assert_eq!(scan(&[found("x", "1", 1)], &[]), Scan::default());
    }

    #[test]
    fn at_most_fifty_findings_most_serious_first_and_the_rest_counted() {
        let pkgs: Vec<Found> = (0..30).map(|n| found(&format!("p{n}"), "1.0.0", n + 1)).collect();
        let answers = pkgs.iter().map(|f| (f.package.clone(), vec![vuln("GHSA-low", &[], Some(5.0)), vuln("GHSA-high", &[], Some(9.1))])).collect();
        let table = Table { answers, asked: Mutex::new(vec![]) };
        let s = scan(&pkgs, &[&table]);
        assert_eq!((s.findings.len(), s.more), (MAX_FINDINGS, 10));
        assert!(s.findings[..30].iter().all(|f| f.severity == Severity::Critical));
        assert!(s.findings.last().unwrap().comment.ends_with("This change's dependencies have 10 more known vulnerabilities not listed here (at most 50 are)."));
    }

    /// A source that spells names its own way (lower case, `-` for `_`)
    /// and could read only part of what it knows for some packages.
    struct OwnSpelling;
    impl VulnSource for OwnSpelling {
        fn id(&self) -> &'static str {
            "osv"
        }
        fn name(&self) -> &'static str {
            "OSV.dev"
        }
        fn lookup(&self, packages: &[Package]) -> Result<Answer> {
            let mut a = Answer::default();
            for (i, p) in packages.iter().enumerate() {
                if p.name.to_lowercase().replace('_', "-") == "pyyaml-x" {
                    a.found.push((i, vec![vuln("PYSEC-1", &["CVE-2020-1747"], Some(9.8))]));
                }
                if p.name.starts_with("part") {
                    a.unchecked.push((i, "1 of its advisories could not be read (it answered HTTP 503)".into()));
                }
            }
            Ok(a)
        }
    }

    #[test]
    fn answers_are_matched_by_index_and_partial_answers_are_reported_per_file() {
        let pkgs = [found("PyYAML_x", "5.3", 4), found("part-a", "1.0.0", 8), found("part-b", "2.0.0", 9)];
        let s = scan(&pkgs, &[&OwnSpelling]);
        assert_eq!(s.findings.len(), 1);
        assert_eq!((s.findings[0].line, s.findings[0].title.as_str()), (4, "`PyYAML_x` `5.3` has a known vulnerability (CVE-2020-1747)"));
        assert_eq!(
            s.unchecked,
            [(
                "package-lock.json".to_string(),
                "known vulnerabilities could not be checked in full for 2 packages (part-a 1.0.0, part-b 2.0.0): OSV.dev: 1 of its advisories could not be read (it answered HTTP 503)".to_string()
            )]
        );
    }

    #[test]
    fn sameness_carries_over_and_an_id_is_never_listed_twice() {
        let minimist = found("minimist", "0.0.8", 19);
        // A~B (CVE-1), B~C (PYSEC-1), A and C share nothing: one finding.
        let a = vuln("GHSA-a", &["CVE-1", "GHSA-a", "CVE-1"], None);
        let b = vuln("GHSA-b", &["CVE-1", "PYSEC-1"], Some(9.8));
        let c = vuln("BIT-c", &["PYSEC-1"], Some(5.0));
        let other = vuln("GHSA-z", &["CVE-9"], Some(5.0));
        let table = Table { answers: vec![(minimist.package.clone(), vec![a, c, other, b])], asked: Mutex::new(vec![]) };
        let s = scan(&[minimist], &[&table]);
        assert_eq!(s.findings.len(), 2);
        let f = &s.findings[0];
        assert_eq!(f.severity, Severity::Critical);
        assert!(f.comment.ends_with("Advisory: GHSA-a, CVE-1, BIT-c, PYSEC-1, GHSA-b."), "{}", f.comment);
        assert!(s.findings[1].title.ends_with("(CVE-9)"));
    }
}
