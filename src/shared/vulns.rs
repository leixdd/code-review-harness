//! Known vulnerabilities in packages: the plain types, the `VulnSource`
//! trait, and two sources behind it, OSV.dev and CISA's catalogue of
//! vulnerabilities known to be exploited (KEV). Plain lookups: which
//! packages to look up and what to report is decided above. Tests use fake
//! sources; nothing here is called without a network.
//!
//! OSV.dev gathers the GitHub Advisory Database (GHSA), RustSec, the
//! Python Packaging Advisory Database (PyPA) and npm's advisories, so the
//! GitHub Advisory Database is covered through it. NVD is not a source:
//! it needs an API key to be usable and adds little over OSV for packages.

use anyhow::{anyhow, bail, Context, Result};
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::Duration;

/// OSV.dev's API, unless `REVIEWER_OSV_URL` says otherwise.
pub const DEFAULT_OSV_URL: &str = "https://api.osv.dev";
/// CISA's catalogue, unless `REVIEWER_KEV_URL` says otherwise.
pub const DEFAULT_KEV_URL: &str = "https://www.cisa.gov/sites/default/files/feeds/known_exploited_vulnerabilities.json";

/// The ecosystems' names, as OSV spells them.
pub const CRATES_IO: &str = "crates.io";
pub const NPM: &str = "npm";
pub const PYPI: &str = "PyPI";

/// A package at one version in one ecosystem (`crates.io`, `npm`, `PyPI`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Package {
    pub ecosystem: String,
    pub name: String,
    pub version: String,
}

/// A known vulnerability, as a source describes it. Its text comes from
/// outside and is untrusted, like a diff.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Vulnerability {
    /// The source's id: an OSV or GHSA id, `RUSTSEC-…`, `PYSEC-…`.
    pub id: String,
    /// Its other ids; the CVE ids among them first.
    pub aliases: Vec<String>,
    pub summary: String,
    /// The CVSS base score, when the source gives one (or a score standing
    /// for the source's own rating; see `rating`).
    pub severity: Option<f64>,
    /// Where `severity` came from, in words: `CVSS 3.1 base score 9.8`, or
    /// `rated HIGH by the advisory`.
    #[serde(default)]
    pub rating: Option<String>,
    /// The versions it is fixed in, as the source lists them.
    pub fixed_in: Vec<String>,
    /// Listed by CISA as exploited in the wild.
    pub known_exploited: bool,
    /// The source that found it (`osv`).
    pub source: String,
}

impl Vulnerability {
    /// The CVE ids it has (its own id when that is one, then its aliases).
    pub fn cves(&self) -> Vec<&str> {
        std::iter::once(self.id.as_str()).chain(self.aliases.iter().map(String::as_str)).filter(|a| a.starts_with("CVE-")).collect()
    }

    /// The id to name it by: its first CVE id, else its own.
    pub fn display_id(&self) -> &str {
        self.cves().first().copied().unwrap_or(&self.id)
    }
}

/// A source's answer for the packages it was asked about. Packages are
/// named by their index in the request, so a source that spells a name its
/// own way (case, `_` for `-`) cannot lose its answer.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Answer {
    /// Each package (by index) it knows vulnerabilities for, with them.
    pub found: Vec<(usize, Vec<Vulnerability>)>,
    /// Packages (by index) it could not check in full, and why, as a
    /// phrase: `2 of its advisories could not be read (no connection)`.
    /// What it did find for them is in `found`.
    pub unchecked: Vec<(usize, String)>,
}

/// A source of known vulnerabilities.
pub trait VulnSource: Sync {
    /// Its id in the settings: `osv`, `kev`.
    fn id(&self) -> &'static str;
    /// Its name in a sentence: `OSV.dev`.
    fn name(&self) -> &'static str;
    /// The vulnerabilities known for the packages, by their index. An error
    /// means the source could not be used at all. A source that does not
    /// find vulnerabilities by package (KEV) answers none.
    fn lookup(&self, packages: &[Package]) -> Result<Answer>;
    /// Marks what other sources found (KEV: `known_exploited`). Most
    /// sources change nothing.
    fn mark(&self, _found: &mut [Vulnerability]) -> Result<()> {
        Ok(())
    }
}

/// A source this build knows, as the settings page and the API list it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct SourceInfo {
    pub id: &'static str,
    pub name: &'static str,
    /// What it is, in one line.
    pub about: &'static str,
    /// What it covers.
    pub covers: &'static str,
}

/// The sources this build knows, in the order they are used. Both are on
/// by default.
pub const KNOWN_SOURCES: [SourceInfo; 2] = [
    SourceInfo {
        id: "osv",
        name: "OSV.dev",
        about: "OSV.dev: gathers the GitHub Advisory Database, RustSec, PyPA and npm advisories",
        covers: "crates.io, npm and PyPI packages: known vulnerabilities with their CVE ids, severities and fixed versions",
    },
    SourceInfo {
        id: "kev",
        name: "CISA KEV",
        about: "CISA KEV: marks vulnerabilities known to be exploited",
        covers: "marks a vulnerability another source found as exploited in the wild, which makes it critical; finds nothing on its own",
    },
];

/// The default list: every known source.
pub fn default_sources() -> Vec<String> {
    KNOWN_SOURCES.iter().map(|s| s.id.to_string()).collect()
}

fn known_list() -> String {
    KNOWN_SOURCES.iter().map(|s| s.id).collect::<Vec<_>>().join(", ")
}

/// Checks a list of source ids: each must be known; duplicates go; the
/// order is the known order. Each error is a sentence.
pub fn check_sources<S: AsRef<str>>(ids: &[S]) -> Result<Vec<String>, String> {
    let mut wanted = Vec::new();
    for id in ids {
        let id = id.as_ref().trim().to_ascii_lowercase();
        if !KNOWN_SOURCES.iter().any(|s| s.id == id) {
            return Err(format!("\"{id}\" is not a known vulnerability source; the known ones are {}.", known_list()));
        }
        wanted.push(id);
    }
    Ok(KNOWN_SOURCES.iter().filter(|s| wanted.iter().any(|w| w == s.id)).map(|s| s.id.to_string()).collect())
}

/// A comma list as given on the command line: `osv,kev`; `none` (or
/// nothing) turns the check off.
pub fn parse_sources(text: &str) -> Result<Vec<String>, String> {
    let t = text.trim();
    if t.is_empty() || t.eq_ignore_ascii_case("none") {
        return Ok(Vec::new());
    }
    let ids: Vec<&str> = t.split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
    check_sources(&ids)
}

// ---------------------------------------------------------------- CVSS

/// The base score of a CVSS v3.0 or v3.1 vector
/// (`CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H` is 9.8), by the
/// specification's formulas; `None` when the vector is not a complete v3
/// base vector.
pub fn cvss3_base_score(vector: &str) -> Option<f64> {
    let mut parts = vector.trim().split('/');
    let version = parts.next()?;
    if version != "CVSS:3.1" && version != "CVSS:3.0" {
        return None;
    }
    let metrics: HashMap<&str, &str> = parts.filter_map(|p| p.split_once(':')).collect();
    let m = |k: &str| metrics.get(k).copied();
    let changed = match m("S")? {
        "U" => false,
        "C" => true,
        _ => return None,
    };
    let av = match m("AV")? {
        "N" => 0.85,
        "A" => 0.62,
        "L" => 0.55,
        "P" => 0.2,
        _ => return None,
    };
    let ac = match m("AC")? {
        "L" => 0.77,
        "H" => 0.44,
        _ => return None,
    };
    let pr = match (m("PR")?, changed) {
        ("N", _) => 0.85,
        ("L", false) => 0.62,
        ("L", true) => 0.68,
        ("H", false) => 0.27,
        ("H", true) => 0.5,
        _ => return None,
    };
    let ui = match m("UI")? {
        "N" => 0.85,
        "R" => 0.62,
        _ => return None,
    };
    let cia = |k: &str| match m(k) {
        Some("H") => Some(0.56),
        Some("L") => Some(0.22),
        Some("N") => Some(0.0),
        _ => None,
    };
    let (c, i, a) = (cia("C")?, cia("I")?, cia("A")?);
    let iss = 1.0 - (1.0 - c) * (1.0 - i) * (1.0 - a);
    let impact = if changed { 7.52 * (iss - 0.029) - 3.25 * (iss - 0.02f64).powi(15) } else { 6.42 * iss };
    let exploitability = 8.22 * av * ac * pr * ui;
    if impact <= 0.0 {
        return Some(0.0);
    }
    let raw = if changed { (1.08 * (impact + exploitability)).min(10.0) } else { (impact + exploitability).min(10.0) };
    Some(round_up(raw))
}

/// CVSS v3.1's Roundup: the smallest number with one decimal that is not
/// below the input, without floating point surprises.
fn round_up(x: f64) -> f64 {
    let int_input = (x * 100_000.0).round() as i64;
    if int_input % 10_000 == 0 {
        int_input as f64 / 100_000.0
    } else {
        ((int_input / 10_000) + 1) as f64 / 10.0
    }
}

/// A score standing for an advisory's own rating word, used only when it
/// gives no CVSS vector: the bottom of the CVSS band the word names.
pub fn rating_score(word: &str) -> Option<f64> {
    match word.trim().to_ascii_uppercase().as_str() {
        "CRITICAL" => Some(9.0),
        "HIGH" => Some(7.0),
        "MODERATE" | "MEDIUM" => Some(4.0),
        "LOW" => Some(0.1),
        _ => None,
    }
}

// ---------------------------------------------------------------- HTTP

fn client() -> Result<Client> {
    Ok(Client::builder().timeout(Duration::from_secs(30)).user_agent(concat!("reviewer/", env!("CARGO_PKG_VERSION"))).build()?)
}

/// A request's failure as a short sentence (no body echoed).
fn failure(what: &str, e: impl std::fmt::Display) -> anyhow::Error {
    anyhow!("{what}: {e}")
}

fn json_of(resp: reqwest::Result<reqwest::blocking::Response>, what: &str) -> Result<Value> {
    let resp = resp.map_err(|e| failure(what, if e.is_timeout() { "no answer in time" } else { "no connection" }))?;
    let status = resp.status();
    if !status.is_success() {
        bail!("{what}: it answered HTTP {}", status.as_u16());
    }
    resp.json::<Value>().map_err(|_| failure(what, "its answer was not the JSON expected"))
}

// ---------------------------------------------------------------- OSV

/// Queries in one `querybatch` request (OSV takes at most 1,000).
const OSV_BATCH: usize = 1_000;
/// Rounds of `next_page_token` followed at most; a package with still more
/// pages is reported as not checked in full.
const OSV_MAX_PAGES: usize = 10;
/// Advisories read in full at most per run; past this, an advisory is
/// reported by its id alone.
const OSV_MAX_DETAILS: usize = 300;
/// Advisories read at once.
const OSV_AT_ONCE: usize = 8;

/// OSV.dev's two calls, behind a trait so the tests answer for it.
pub trait OsvApi: Sync {
    /// `POST /v1/querybatch` with `{"queries": [...]}`.
    fn querybatch(&self, body: &Value) -> Result<Value>;
    /// `GET /v1/vulns/{id}`.
    fn vuln(&self, id: &str) -> Result<Value>;
}

/// OSV.dev over HTTPS.
pub struct OsvHttp {
    pub base_url: String,
    client: Client,
}

impl OsvApi for OsvHttp {
    fn querybatch(&self, body: &Value) -> Result<Value> {
        json_of(self.client.post(format!("{}/v1/querybatch", self.base_url)).json(body).send(), "OSV.dev")
    }
    fn vuln(&self, id: &str) -> Result<Value> {
        json_of(self.client.get(format!("{}/v1/vulns/{id}", self.base_url)).send(), "OSV.dev")
    }
}

struct OsvState {
    cache: HashMap<String, Value>,
    /// Advisories read or being read: checked and taken in one step.
    reserved: usize,
}

/// OSV.dev (`POST /v1/querybatch`, following `next_page_token`, then
/// `GET /v1/vulns/{id}` for each id found, each read once per run).
pub struct Osv {
    api: Box<dyn OsvApi>,
    state: Mutex<OsvState>,
}

impl Osv {
    pub fn new(base_url: &str) -> Result<Osv> {
        Ok(Osv::with_api(Box::new(OsvHttp { base_url: base_url.trim_end_matches('/').to_string(), client: client()? })))
    }

    /// OSV with its calls answered by `api` (the tests' seam).
    pub fn with_api(api: Box<dyn OsvApi>) -> Osv {
        Osv { api, state: Mutex::new(OsvState { cache: HashMap::new(), reserved: 0 }) }
    }

    /// One advisory: from the cache, or read now; `None` past the cap or
    /// for an id that is not one.
    fn details(&self, id: &str) -> Result<Option<Value>> {
        // An id is letters, digits, `-`, `_`, `.` and `:`; anything else is
        // not asked for.
        if id.is_empty() || id.len() > 100 || !id.chars().all(|c| c.is_ascii_alphanumeric() || "-_.:".contains(c)) {
            return Ok(None);
        }
        {
            let mut st = self.state.lock().expect("the OSV lock");
            if let Some(v) = st.cache.get(id) {
                return Ok(Some(v.clone()));
            }
            if st.reserved >= OSV_MAX_DETAILS {
                return Ok(None);
            }
            st.reserved += 1;
        }
        match self.api.vuln(id) {
            Ok(v) => {
                self.state.lock().expect("the OSV lock").cache.insert(id.to_string(), v.clone());
                Ok(Some(v))
            }
            Err(e) => {
                self.state.lock().expect("the OSV lock").reserved -= 1;
                Err(e)
            }
        }
    }

    /// The advisory ids for each package (by index), following pages; and
    /// the packages that still had pages left at the cap.
    fn ids(&self, packages: &[Package]) -> Result<(Vec<Vec<String>>, Vec<usize>)> {
        let mut ids: Vec<Vec<String>> = vec![Vec::new(); packages.len()];
        let mut pending: Vec<(usize, Option<String>)> = (0..packages.len()).map(|i| (i, None)).collect();
        for _ in 0..OSV_MAX_PAGES {
            if pending.is_empty() {
                break;
            }
            let mut next = Vec::new();
            for chunk in pending.chunks(OSV_BATCH) {
                let queries: Vec<Value> = chunk
                    .iter()
                    .map(|(i, token)| {
                        let p = &packages[*i];
                        let mut q = json!({"package": {"ecosystem": p.ecosystem, "name": p.name}, "version": p.version});
                        if let Some(t) = token {
                            q["page_token"] = json!(t);
                        }
                        q
                    })
                    .collect();
                let answer = self.api.querybatch(&json!({ "queries": queries }))?;
                let results = answer["results"].as_array().context("OSV.dev: its answer has no results")?;
                if results.len() != chunk.len() {
                    bail!("OSV.dev: it answered {} results for {} packages", results.len(), chunk.len());
                }
                for ((i, _), result) in chunk.iter().zip(results) {
                    for id in result["vulns"].as_array().into_iter().flatten().filter_map(|v| v["id"].as_str()) {
                        if !ids[*i].iter().any(|x| x == id) {
                            ids[*i].push(id.to_string());
                        }
                    }
                    if let Some(token) = result["next_page_token"].as_str().filter(|t| !t.is_empty()) {
                        next.push((*i, Some(token.to_string())));
                    }
                }
            }
            pending = next;
        }
        Ok((ids, pending.into_iter().map(|(i, _)| i).collect()))
    }
}

/// An OSV record as a `Vulnerability` for `package`.
pub fn from_osv(record: &Value, package: &Package) -> Vulnerability {
    let s = |v: &Value| v.as_str().unwrap_or("").to_string();
    let mut aliases: Vec<String> = record["aliases"].as_array().map(|a| a.iter().map(s).filter(|x| !x.is_empty()).collect()).unwrap_or_default();
    aliases.sort_by_key(|a| !a.starts_with("CVE-"));
    let summary = Some(s(&record["summary"])).filter(|t| !t.trim().is_empty()).unwrap_or_else(|| s(&record["details"]));
    // The CVSS v3 vector first; else the advisory's own word.
    let mut severity = None;
    let mut rating = None;
    for entry in record["severity"].as_array().into_iter().flatten() {
        if let Some(score) = entry["score"].as_str().and_then(cvss3_base_score) {
            let version = if entry["score"].as_str().unwrap_or("").starts_with("CVSS:3.0") { "3.0" } else { "3.1" };
            severity = Some(score);
            rating = Some(format!("CVSS {version} base score {score:.1}"));
            break;
        }
    }
    if severity.is_none() {
        let words = std::iter::once(&record["database_specific"]["severity"])
            .chain(record["affected"].as_array().into_iter().flatten().map(|a| &a["database_specific"]["severity"]));
        for w in words.filter_map(Value::as_str) {
            if let Some(score) = rating_score(w) {
                severity = Some(score);
                rating = Some(format!("rated {} by the advisory", w.trim().to_ascii_uppercase()));
                break;
            }
        }
    }
    let same = |a: &Value| {
        let p = &a["package"];
        p["name"].as_str().is_none_or(|n| n.eq_ignore_ascii_case(&package.name)) && p["ecosystem"].as_str().is_none_or(|e| e.eq_ignore_ascii_case(&package.ecosystem))
    };
    let mut fixed_in: Vec<String> = Vec::new();
    for a in record["affected"].as_array().into_iter().flatten().filter(|a| same(a)) {
        for r in a["ranges"].as_array().into_iter().flatten() {
            for e in r["events"].as_array().into_iter().flatten() {
                if let Some(f) = e["fixed"].as_str().filter(|f| !f.is_empty() && f.len() <= 64) {
                    if !fixed_in.iter().any(|x| x == f) {
                        fixed_in.push(f.to_string());
                    }
                }
            }
        }
    }
    Vulnerability { id: s(&record["id"]), aliases, summary, severity, rating, fixed_in, known_exploited: false, source: "osv".into() }
}

impl VulnSource for Osv {
    fn id(&self) -> &'static str {
        "osv"
    }
    fn name(&self) -> &'static str {
        "OSV.dev"
    }
    fn lookup(&self, packages: &[Package]) -> Result<Answer> {
        let (ids, paged_out) = self.ids(packages)?;
        let mut answer = Answer::default();
        for i in paged_out {
            answer.unchecked.push((i, format!("it lists more advisories than this check reads ({OSV_MAX_PAGES} pages)")));
        }
        // Each advisory read once, a few at a time; one that fails is
        // counted against its packages, and the rest are kept.
        let mut wanted: Vec<&str> = Vec::new();
        for id in ids.iter().flatten() {
            if !wanted.contains(&id.as_str()) {
                wanted.push(id);
            }
        }
        let mut read: HashMap<&str, Result<Option<Value>, String>> = HashMap::new();
        for group in wanted.chunks(OSV_AT_ONCE) {
            let results: Vec<Result<Option<Value>>> = std::thread::scope(|s| {
                let handles: Vec<_> = group.iter().map(|id| s.spawn(|| self.details(id))).collect();
                handles.into_iter().map(|h| h.join().unwrap_or_else(|_| Err(anyhow!("OSV.dev: reading an advisory failed")))).collect()
            });
            for (id, r) in group.iter().zip(results) {
                read.insert(id, r.map_err(|e| format!("{e:#}").trim_start_matches("OSV.dev: ").to_string()));
            }
        }
        for (i, package_ids) in ids.iter().enumerate() {
            let mut vulns = Vec::new();
            let mut failed: Vec<&str> = Vec::new();
            for id in package_ids {
                match read.get(id.as_str()) {
                    Some(Ok(Some(record))) => vulns.push(from_osv(record, &packages[i])),
                    Some(Err(why)) => failed.push(why),
                    // Past the cap: known by its id only.
                    _ => vulns.push(Vulnerability {
                        id: id.clone(),
                        aliases: vec![],
                        summary: String::new(),
                        severity: None,
                        rating: None,
                        fixed_in: vec![],
                        known_exploited: false,
                        source: "osv".into(),
                    }),
                }
            }
            if !failed.is_empty() {
                let n = failed.len();
                answer.unchecked.push((i, format!("{n} of its advisories could not be read ({})", failed[0])));
            }
            if !vulns.is_empty() {
                answer.found.push((i, vulns));
            }
        }
        Ok(answer)
    }
}

// ---------------------------------------------------------------- KEV

/// CISA's Known Exploited Vulnerabilities catalogue: read once per run,
/// used only to mark a vulnerability whose CVE id is in it.
pub struct Kev {
    pub url: String,
    listed: Mutex<Option<HashSet<String>>>,
}

impl Kev {
    pub fn new(url: &str) -> Kev {
        Kev { url: url.to_string(), listed: Mutex::new(None) }
    }

    /// The CVE ids in a catalogue's JSON.
    pub fn read(catalogue: &Value) -> Result<HashSet<String>> {
        let list = catalogue["vulnerabilities"].as_array().context("CISA KEV: the catalogue has no list of vulnerabilities")?;
        Ok(list.iter().filter_map(|v| v["cveID"].as_str()).map(|s| s.trim().to_ascii_uppercase()).collect())
    }

    fn listed(&self) -> Result<HashSet<String>> {
        let mut cached = self.listed.lock().expect("the KEV lock");
        if let Some(set) = cached.as_ref() {
            return Ok(set.clone());
        }
        let set = Kev::read(&json_of(client()?.get(&self.url).send(), "CISA KEV")?)?;
        *cached = Some(set.clone());
        Ok(set)
    }
}

/// Marks each vulnerability with a CVE id in `listed` as known exploited.
pub fn mark_listed(found: &mut [Vulnerability], listed: &HashSet<String>) {
    for v in found {
        if v.cves().iter().any(|c| listed.contains(&c.to_ascii_uppercase())) {
            v.known_exploited = true;
        }
    }
}

impl VulnSource for Kev {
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
        if found.iter().all(|v| v.cves().is_empty()) {
            return Ok(());
        }
        mark_listed(found, &self.listed()?);
        Ok(())
    }
}

/// The sources named, built against these URLs; an unknown id is an error
/// naming the known ones.
pub fn build_sources(ids: &[String], osv_url: &str, kev_url: &str) -> Result<Vec<Box<dyn VulnSource>>> {
    check_sources(ids).map_err(|e| anyhow!(e))?
        .iter()
        .map(|id| -> Result<Box<dyn VulnSource>> {
            match id.as_str() {
                "osv" => Ok(Box::new(Osv::new(osv_url)?)),
                "kev" => Ok(Box::new(Kev::new(kev_url))),
                other => bail!("\"{other}\" is not a known vulnerability source"),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cvss_calculator_gives_the_published_base_scores() {
        for (vector, score) in [
            ("CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H", 9.8),
            ("CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:C/C:H/I:H/A:H", 10.0),
            ("CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:C/C:L/I:L/A:N", 6.1),
            ("CVSS:3.1/AV:L/AC:L/PR:L/UI:N/S:U/C:H/I:H/A:H", 7.8),
            ("CVSS:3.1/AV:N/AC:H/PR:N/UI:N/S:U/C:H/I:N/A:N", 5.9),
            ("CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:N/I:N/A:H", 7.5),
            ("CVSS:3.0/AV:N/AC:L/PR:L/UI:N/S:U/C:H/I:H/A:H", 8.8),
            ("CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:N/I:N/A:N", 0.0),
        ] {
            assert_eq!(cvss3_base_score(vector), Some(score), "{vector}");
        }
        for bad in ["", "CVSS:2.0/AV:N/AC:L/Au:N/C:P/I:P/A:P", "CVSS:4.0/AV:N/AC:L/AT:N/PR:N/UI:N/VC:H/VI:H/VA:H/SC:N/SI:N/SA:N", "CVSS:3.1/AV:N/AC:L", "CVSS:3.1/AV:X/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H"] {
            assert_eq!(cvss3_base_score(bad), None, "{bad}");
        }
        assert_eq!((rating_score("high"), rating_score("MODERATE"), rating_score("unknown")), (Some(7.0), Some(4.0), None));
    }

    #[test]
    fn an_osv_record_gives_its_cve_its_score_and_its_fixed_versions() {
        let p = Package { ecosystem: NPM.into(), name: "lodash".into(), version: "4.17.15".into() };
        let record = json!({
            "id": "GHSA-35jh-r3h4-6jhm",
            "aliases": ["GHSA-x", "CVE-2021-23337"],
            "summary": "Command Injection in lodash",
            "severity": [{"type": "CVSS_V3", "score": "CVSS:3.1/AV:N/AC:L/PR:H/UI:N/S:U/C:H/I:H/A:H"}],
            "affected": [
                {"package": {"ecosystem": "npm", "name": "lodash"}, "ranges": [{"type": "SEMVER", "events": [{"introduced": "0"}, {"fixed": "4.17.21"}]}]},
                {"package": {"ecosystem": "npm", "name": "lodash-es"}, "ranges": [{"type": "SEMVER", "events": [{"introduced": "0"}, {"fixed": "4.17.99"}]}]}
            ]
        });
        let v = from_osv(&record, &p);
        assert_eq!((v.display_id(), v.severity, v.fixed_in.clone()), ("CVE-2021-23337", Some(7.2), vec!["4.17.21".to_string()]));
        assert_eq!(v.aliases[0], "CVE-2021-23337");
        assert_eq!(v.rating.as_deref(), Some("CVSS 3.1 base score 7.2"));
        // No vector: the advisory's word; no CVE: its own id.
        let words = json!({"id": "RUSTSEC-2020-0001", "details": "Long text.", "database_specific": {"severity": "HIGH"}, "affected": []});
        let v = from_osv(&words, &p);
        assert_eq!((v.display_id(), v.severity, v.summary.as_str(), v.rating.as_deref()), ("RUSTSEC-2020-0001", Some(7.0), "Long text.", Some("rated HIGH by the advisory")));
    }

    #[test]
    fn kev_marks_only_the_cves_it_lists() {
        let listed = Kev::read(&json!({"vulnerabilities": [{"cveID": "CVE-2021-44228"}, {"cveID": "cve-2017-5638"}]})).unwrap();
        let v = |id: &str, aliases: &[&str]| Vulnerability { id: id.into(), aliases: aliases.iter().map(|a| a.to_string()).collect(), summary: String::new(), severity: None, rating: None, fixed_in: vec![], known_exploited: false, source: "osv".into() };
        let mut found = vec![v("GHSA-jfh8", &["CVE-2021-44228"]), v("CVE-2017-5638", &[]), v("GHSA-other", &["CVE-2020-1"])];
        mark_listed(&mut found, &listed);
        assert_eq!(found.iter().map(|v| v.known_exploited).collect::<Vec<_>>(), [true, true, false]);
        assert!(Kev::read(&json!({"title": "x"})).is_err());
    }

    #[test]
    fn sources_are_checked_against_the_known_ones() {
        assert_eq!(parse_sources("osv,kev").unwrap(), ["osv", "kev"]);
        assert_eq!(parse_sources(" KEV , osv ,osv").unwrap(), ["osv", "kev"]);
        assert!(parse_sources("none").unwrap().is_empty() && parse_sources("").unwrap().is_empty());
        assert_eq!(parse_sources("osv,nvd").unwrap_err(), "\"nvd\" is not a known vulnerability source; the known ones are osv, kev.");
        assert_eq!(default_sources(), ["osv", "kev"]);
        let built = build_sources(&default_sources(), "http://127.0.0.1:9", "http://127.0.0.1:9/kev.json").unwrap();
        assert_eq!(built.iter().map(|s| (s.id(), s.name())).collect::<Vec<_>>(), [("osv", "OSV.dev"), ("kev", "CISA KEV")]);
    }

    #[test]
    fn an_unreachable_source_fails_with_a_sentence() {
        let osv = Osv::new("http://127.0.0.1:9/").unwrap();
        let e = osv.lookup(&[Package { ecosystem: NPM.into(), name: "x".into(), version: "1.0.0".into() }]).unwrap_err().to_string();
        // No connection, or (behind a proxy) the proxy's refusal.
        assert!(e == "OSV.dev: no connection" || e.starts_with("OSV.dev: it answered HTTP "), "{e}");
    }

    /// OSV answered from tables: per package name, pages of ids; per id, a
    /// record (or a failure). Records every query body.
    struct FakeOsv {
        pages: HashMap<String, Vec<Vec<&'static str>>>,
        failing: Vec<&'static str>,
        short: bool,
        asked: Mutex<Vec<Value>>,
        reads: Mutex<usize>,
    }
    impl FakeOsv {
        fn new(pages: &[(&str, Vec<Vec<&'static str>>)]) -> FakeOsv {
            FakeOsv { pages: pages.iter().map(|(n, p)| (n.to_string(), p.clone())).collect(), failing: vec![], short: false, asked: Mutex::new(vec![]), reads: Mutex::new(0) }
        }
    }
    impl OsvApi for FakeOsv {
        fn querybatch(&self, body: &Value) -> Result<Value> {
            self.asked.lock().unwrap().push(body.clone());
            let mut results: Vec<Value> = body["queries"]
                .as_array()
                .unwrap()
                .iter()
                .map(|q| {
                    let pages = self.pages.get(q["package"]["name"].as_str().unwrap()).cloned().unwrap_or_default();
                    let page: usize = q["page_token"].as_str().map(|t| t.parse().unwrap()).unwrap_or(0);
                    let ids = pages.get(page).cloned().unwrap_or_default();
                    let mut r = json!({"vulns": ids.iter().map(|id| json!({"id": id})).collect::<Vec<_>>()});
                    if page + 1 < pages.len() {
                        r["next_page_token"] = json!((page + 1).to_string());
                    }
                    r
                })
                .collect();
            if self.short {
                results.pop();
            }
            Ok(json!({ "results": results }))
        }
        fn vuln(&self, id: &str) -> Result<Value> {
            *self.reads.lock().unwrap() += 1;
            if self.failing.contains(&id) {
                bail!("OSV.dev: it answered HTTP 503");
            }
            Ok(json!({"id": id, "summary": format!("about {id}"), "aliases": [], "affected": []}))
        }
    }

    fn npm(name: &str) -> Package {
        Package { ecosystem: NPM.into(), name: name.into(), version: "1.0.0".into() }
    }

    #[test]
    fn osv_answers_by_index_and_follows_pages_to_the_cap() {
        let mut many: Vec<Vec<&'static str>> = (0..12).map(|_| vec![]).collect();
        many[0] = vec!["GHSA-first"];
        let fake = FakeOsv::new(&[("Left_Pad", vec![vec!["GHSA-a"], vec!["GHSA-b"]]), ("endless", many), ("clean", vec![])]);
        let osv = Osv::with_api(Box::new(fake));
        let a = osv.lookup(&[npm("clean"), npm("Left_Pad"), npm("endless")]).unwrap();
        let found: Vec<(usize, Vec<&str>)> = a.found.iter().map(|(i, v)| (*i, v.iter().map(|v| v.id.as_str()).collect())).collect();
        assert_eq!(found, [(1, vec!["GHSA-a", "GHSA-b"]), (2, vec!["GHSA-first"])]);
        assert_eq!(a.unchecked, [(2, "it lists more advisories than this check reads (10 pages)".to_string())]);
    }

    #[test]
    fn osv_with_too_few_results_is_an_error_not_a_silent_skip() {
        let mut fake = FakeOsv::new(&[("a", vec![vec!["GHSA-a"]])]);
        fake.short = true;
        let e = Osv::with_api(Box::new(fake)).lookup(&[npm("a"), npm("b")]).unwrap_err().to_string();
        assert_eq!(e, "OSV.dev: it answered 1 results for 2 packages");
    }

    #[test]
    fn an_advisory_that_cannot_be_read_is_counted_and_the_rest_are_kept() {
        let mut fake = FakeOsv::new(&[("a", vec![vec!["GHSA-ok", "GHSA-down", "GHSA-down2"]]), ("b", vec![vec!["GHSA-ok"]])]);
        fake.failing = vec!["GHSA-down", "GHSA-down2"];
        let a = Osv::with_api(Box::new(fake)).lookup(&[npm("a"), npm("b")]).unwrap();
        assert_eq!(a.found.iter().map(|(i, v)| (*i, v.len())).collect::<Vec<_>>(), [(0, 1), (1, 1)]);
        assert_eq!(a.found[0].1[0].summary, "about GHSA-ok");
        assert_eq!(a.unchecked, [(0, "2 of its advisories could not be read (it answered HTTP 503)".to_string())]);
    }

    #[test]
    fn past_the_cap_an_advisory_is_known_by_its_id_and_each_is_read_once() {
        let ids: Vec<&'static str> = (0..OSV_MAX_DETAILS + 5).map(|n| &*Box::leak(format!("GHSA-{n}").into_boxed_str())).collect();
        let fake = FakeOsv::new(&[("a", vec![ids.clone()]), ("b", vec![ids[..3].to_vec()])]);
        let osv = Osv::with_api(Box::new(fake));
        let a = osv.lookup(&[npm("a"), npm("b")]).unwrap();
        let vulns = &a.found[0].1;
        assert_eq!(vulns.len(), OSV_MAX_DETAILS + 5);
        assert_eq!(vulns.iter().filter(|v| v.summary.is_empty()).count(), 5);
        let st = osv.state.lock().unwrap();
        assert_eq!((st.reserved, st.cache.len()), (OSV_MAX_DETAILS, OSV_MAX_DETAILS));
    }
}
