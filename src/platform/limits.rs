//! What a command-line agent says about its subscription's limits, read
//! from the output of a call that ran anyway. Claude Code's `stream-json`
//! output has lines of type `rate_limit_event`; the Agent SDK documents
//! the event, not the `unifiedWindows` in it nor that `claude -p` always
//! sends one. So every field is optional, a value that makes no sense is
//! left out, and a shape not known here is no reading. Only the windows,
//! their status, whether extra usage is in use and the time are kept:
//! never an id, never the event itself (decision 0039).

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::Arc;

/// In order of how bad it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LimitStatus {
    Allowed,
    AllowedWarning,
    Rejected,
}

impl LimitStatus {
    fn read(v: &Value) -> Option<LimitStatus> {
        match v.as_str()? {
            "allowed" => Some(LimitStatus::Allowed),
            "allowed_warning" => Some(LimitStatus::AllowedWarning),
            "rejected" => Some(LimitStatus::Rejected),
            _ => None,
        }
    }
}

/// One window of the subscription (`five_hour`, `seven_day`, ...).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Window {
    /// The share used, 1.0 being all of it; `None`: not reported.
    pub used: Option<f64>,
    pub resets_at: Option<DateTime<Utc>>,
    pub status: Option<LimitStatus>,
    pub read_at: DateTime<Utc>,
}

/// The agent refused calls because a limit is reached, until `until`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Reached {
    /// The window, when the answer named one.
    pub window: Option<String>,
    pub until: DateTime<Utc>,
    pub read_at: DateTime<Utc>,
}

/// The newest that is known of a subscription's limits.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Reading {
    pub status: Option<LimitStatus>,
    /// Whether calls run on extra usage, past the subscription's limits.
    pub overage: Option<bool>,
    pub windows: BTreeMap<String, Window>,
    /// The limits that are reached, one per window.
    pub reached: Vec<Reached>,
    pub read_at: DateTime<Utc>,
}

impl Reading {
    /// The call was refused for a limit (not let through on extra usage).
    pub fn refused(&self) -> bool {
        self.status == Some(LimitStatus::Rejected) && self.overage != Some(true)
    }

    /// The windows this answer calls used up.
    fn rejected(&self) -> Vec<&str> {
        self.windows.iter().filter(|(_, w)| w.status == Some(LimitStatus::Rejected)).map(|(name, _)| name.as_str()).collect()
    }

    /// The limit this answer says is reached: of several, the one that ends
    /// last. Only of one that was `refused`.
    pub fn met(&self) -> LimitReached {
        match self.reached.iter().max_by_key(|r| r.until) {
            Some(r) => LimitReached { window: r.window.clone(), until: Some(r.until) },
            None => LimitReached { window: self.rejected().first().map(|w| w.to_string()), until: None },
        }
    }

    /// This answer when the call it came with was answered by `model`. One
    /// that names a limit as reached all the same went through past it, which
    /// is what extra usage is: nothing is reached for that model.
    pub fn answered(mut self, model: &str) -> Reading {
        let other = |w: &str| !applies_to(w, model);
        let named: Vec<&str> = self.reached.iter().filter_map(|r| r.window.as_deref()).chain(self.rejected()).collect();
        if self.refused() && (named.is_empty() || !named.into_iter().all(other)) {
            self.overage = Some(true);
            self.reached.clear();
        }
        self
    }

    /// The limit `model` has reached, as read at `since` or later: what
    /// stops a run that started then. An older reading stops nothing.
    pub fn stops(&self, model: &str, since: DateTime<Utc>, now: DateTime<Utc>) -> Option<LimitReached> {
        let counts = |w: Option<&str>| w.is_none_or(|w| applies_to(w, model));
        if let Some(r) = self.reached.iter().filter(|r| r.read_at >= since && r.until > now && counts(r.window.as_deref())).max_by_key(|r| r.until) {
            return Some(LimitReached { window: r.window.clone(), until: Some(r.until) });
        }
        // Refused with no time to wait for.
        let open_ended = self.refused() && self.reached.is_empty() && self.read_at >= since;
        let window = self.rejected().into_iter().find(|w| self.windows[*w].resets_at.is_none());
        (open_ended && counts(window)).then(|| LimitReached { window: window.map(str::to_owned), until: None })
    }

    /// Whether this answer plainly says that `window` is open: by its own
    /// status, or, for a limit that counts for every model, because the
    /// call went through.
    fn opens(&self, window: Option<&str>) -> bool {
        let extra = self.overage == Some(true);
        let through = extra || self.status.is_some_and(|s| s != LimitStatus::Rejected);
        match window.and_then(|w| self.windows.get(w)?.status) {
            Some(LimitStatus::Rejected) => extra,
            Some(_) => true,
            None => through && window.and_then(known).is_none_or(|(_, family)| family.is_none()),
        }
    }
}

/// The subscription's limit a call met, as its output said.
#[derive(Debug, Clone, PartialEq)]
pub struct LimitReached {
    pub window: Option<String>,
    pub until: Option<DateTime<Utc>>,
}

impl LimitReached {
    /// Whether it stops calls on `model` too, when one on `on` met it.
    pub fn stops(&self, on: &str, model: &str) -> bool {
        on == model || self.window.as_deref().is_none_or(|w| applies_to(w, model))
    }
}

/// "the Claude subscription's 5-hour limit".
pub fn the_limit(window: Option<&str>) -> String {
    format!("the Claude subscription's {}", window.map_or_else(|| "usage limit".to_string(), label))
}

/// A window in words: "5-hour limit", "7-day limit (opus)"; one of a kind
/// not known here by the name Claude Code gave it: "monthly limit".
pub fn label(window: &str) -> String {
    let Some((base, family)) = known(window) else { return format!("{window} limit") };
    let words = if base == "five_hour" { "5-hour limit" } else { "7-day limit" };
    family.map_or_else(|| words.to_string(), |f| format!("{words} ({f})"))
}

/// A window of a kind known here: `five_hour` or `seven_day`, and the
/// family of models it is for (`opus` in `seven_day_opus`), if it is.
pub fn known(window: &str) -> Option<(&'static str, Option<&str>)> {
    ["five_hour", "seven_day"].into_iter().find_map(|base| match window.strip_prefix(base)? {
        "" => Some((base, None)),
        rest => rest.strip_prefix('_').filter(|family| !family.is_empty() && !family.contains('_')).map(|family| (base, Some(family))),
    })
}

/// How long a window of a known kind lasts at most.
fn length(window: &str) -> Option<Duration> {
    known(window).map(|(base, _)| if base == "five_hour" { Duration::hours(5) } else { Duration::days(7) })
}

/// Whether a name can be a window's: a few lower-case words (`five_hour`,
/// `seven_day_opus`, or a kind not known here, kept under its own name).
/// Anything else, which could be an id, is not kept.
fn is_window(name: &str) -> bool {
    name.len() <= 40 && name.split('_').all(|w| (1..=20).contains(&w.len()) && w.bytes().all(|b| b.is_ascii_lowercase()))
}

/// A share as reported: a fraction. More than twice the limit is no share.
fn share(v: &Value) -> Option<f64> {
    v.as_f64().filter(|u| (0.0..=2.0).contains(u))
}

/// A reset time in seconds since 1970, within what a subscription's
/// window can be (a month and some); anything else is not a time.
fn time(v: &Value, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let at = DateTime::from_timestamp(v.as_i64().or_else(|| v.as_f64().map(|f| f as i64))?, 0)?;
    (at > now - Duration::days(35) && at < now + Duration::days(35)).then_some(at)
}

/// One `rate_limit_info`; `None` when it says nothing known here.
fn read_info(info: &Value, now: DateTime<Utc>) -> Option<Reading> {
    let mut r = Reading { status: LimitStatus::read(&info["status"]), overage: info["isUsingOverage"].as_bool(), windows: BTreeMap::new(), reached: Vec::new(), read_at: now };
    let window = |v: &Value| Window { used: share(&v["utilization"]), resets_at: time(&v["resetsAt"], now), status: LimitStatus::read(&v["status"]), read_at: now };
    let says = |w: &Window| w.used.is_some() || w.resets_at.is_some() || w.status.is_some();
    for (name, v) in info["unifiedWindows"].as_object().into_iter().flatten() {
        if is_window(name) && says(&window(v)) {
            r.windows.insert(name.clone(), window(v));
        }
    }
    // The documented form: the event is about one window.
    let about = info["rateLimitType"].as_str().filter(|n| is_window(n));
    if let Some(name) = about {
        let own = window(info);
        if says(&own) {
            let w = r.windows.entry(name.to_string()).or_insert_with(|| own.clone());
            w.used = w.used.or(own.used);
            w.resets_at = w.resets_at.or(own.resets_at);
            w.status = w.status.or(own.status);
        }
    }
    if r.refused() {
        let until = time(&info["resetsAt"], now).or_else(|| r.windows.get(about?)?.resets_at).filter(|t| *t > now);
        r.reached = until.map(|until| Reached { window: about.map(str::to_owned), until, read_at: now }).into_iter().collect();
    }
    (r.status.is_some() || !r.windows.is_empty()).then_some(r)
}

/// The limits in one call's output (Claude Code's `stream-json` lines),
/// read at `now`; `None` when it reports none. Never fails.
pub fn read_events(stdout: &str, now: DateTime<Utc>) -> Option<Reading> {
    let mut latest: Option<Reading> = None;
    for line in stdout.lines().filter(|l| l.contains("rate_limit_event")) {
        let Ok(event) = serde_json::from_str::<Value>(line.trim()) else { continue };
        if event["type"] != "rate_limit_event" {
            continue;
        }
        if let Some(r) = read_info(&event["rate_limit_info"], now) {
            latest = Some(match latest {
                Some(old) => merge(old, r, now),
                None => r,
            });
        }
    }
    latest
}

/// Whether a limit counts for `model`: one for a family of models
/// (`seven_day_opus`) only when the model's name has it.
pub fn applies_to(window: &str, model: &str) -> bool {
    match known(window) {
        Some((_, Some(family))) => model.to_ascii_lowercase().contains(family),
        _ => true,
    }
}

/// `new`, from a call started at `asked`, put on top of what was known.
/// What is known and still current is never lost to an answer that says
/// less: windows it does not mention, and a share or a reset time it
/// leaves out, are kept. Calls overlap, so one started before the last
/// reading may report an older state: it adds, but never lowers a share or
/// a status in the same window. A reached limit stays reached until its
/// reset, unless an answer that ran after it plainly says it is open again.
pub fn merge(old: Reading, new: Reading, asked: DateTime<Utc>) -> Reading {
    let (now, older_call) = (new.read_at, asked < old.read_at);
    // The overall words are about the windows of that time: kept only
    // while none of them has reset.
    let current = !old.windows.values().any(|w| w.resets_at.is_some_and(|t| t <= now));
    let (old_status, old_overage) = if current { (old.status, old.overage) } else { (None, None) };
    let (status, overage) = if older_call { (old_status.max(new.status), old_overage.or(new.overage)) } else { (new.status.or(old_status), new.overage.or(old_overage)) };

    let mut windows = old.windows;
    for (name, w) in &new.windows {
        let merged = windows.get(name).map_or_else(|| w.clone(), |o| merge_window(name, o, w, older_call, now));
        windows.insert(name.clone(), merged);
    }

    let mut hits = new.reached.clone();
    if new.refused() && hits.is_empty() {
        // Refused with no reset time: the one known for that window.
        let of = |(name, w): (&String, &Window)| {
            let until = windows[name].resets_at.filter(|t| w.status == Some(LimitStatus::Rejected) && *t > now)?;
            Some(Reached { window: Some(name.clone()), until, read_at: now })
        };
        hits = new.windows.iter().filter_map(of).collect();
    }
    let mut reached: Vec<Reached> = old.reached.into_iter().filter(|o| o.until > now && (asked < o.read_at || !new.opens(o.window.as_deref()))).collect();
    for mut hit in hits {
        if let Some(i) = reached.iter().position(|o| o.window == hit.window) {
            let o = reached.remove(i);
            if older_call {
                hit.until = hit.until.max(o.until);
            }
        }
        reached.push(hit);
    }
    Reading { status, overage, windows, reached, read_at: old.read_at.max(now) }
}

/// One window: `w`, of the new answer, on top of `o`.
fn merge_window(name: &str, o: &Window, w: &Window, older_call: bool, now: DateTime<Utc>) -> Window {
    // The same window still, as far as the times given can tell: without
    // one, from how long a window lasts.
    let same = match (o.resets_at, w.resets_at) {
        (Some(a), Some(b)) => a == b,
        (Some(a), None) => a > now,
        (None, Some(b)) => length(name).is_none_or(|l| o.read_at >= b - l),
        (None, None) => length(name).is_none_or(|l| o.read_at + l > now),
    };
    if !same {
        let earlier = o.resets_at.is_some_and(|a| w.resets_at.is_none_or(|b| b < a));
        return if older_call && earlier { o.clone() } else { w.clone() };
    }
    // The share left out, or lower from an older call: the known one
    // stands, with its own time.
    let keep = o.used.is_some() && (w.used.is_none() || (older_call && o.used > w.used));
    let (used, read_at) = if keep { (o.used, o.read_at) } else { (w.used, w.read_at) };
    Window { used, read_at, resets_at: w.resets_at.or(o.resets_at), status: if older_call { o.status.max(w.status) } else { w.status.or(o.status) } }
}

type Take = dyn Fn(Reading, DateTime<Utc>, Option<&str>) + Send + Sync;

/// Where a command-line agent's readings go: called with each reading,
/// when its call started and the model asked, before the call returns.
#[derive(Clone)]
pub struct LimitsSink(pub Arc<Take>);

impl std::fmt::Debug for LimitsSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LimitsSink")
    }
}

impl PartialEq for LimitsSink {
    fn eq(&self, other: &LimitsSink) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

type Last = dyn Fn() -> Option<Reading> + Send + Sync;

/// Where the newest reading is asked for before a call starts, also one a
/// run beside this one brought. `None` when there is none or it cannot be
/// read in time: then nothing is stopped for it.
#[derive(Clone)]
pub struct LimitsKnown(pub Arc<Last>);

impl std::fmt::Debug for LimitsKnown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LimitsKnown")
    }
}

impl PartialEq for LimitsKnown {
    fn eq(&self, other: &LimitsKnown) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn at(secs: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(secs, 0).unwrap()
    }

    const NOW: i64 = 1_797_923_091;

    /// A real line of Claude Code 2.1.354, its ids replaced.
    pub const RECORDED: &str = r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed","resetsAt":1797931800,"rateLimitType":"five_hour","overageStatus":"allowed","overageResetsAt":1798761600,"isUsingOverage":false,"unifiedWindows":{"five_hour":{"utilization":0.24,"resetsAt":1797931800,"status":"allowed"},"seven_day":{"utilization":0.34,"resetsAt":1798430400,"status":"allowed"}},"usageScopes":{"others":{"SCOPE-ID":{"utilization":0.33,"resets_at":1798430400,"at_limit":false}}}},"uuid":"UUID","session_id":"SESSION"}"#;

    fn event(info: Value) -> String {
        json!({ "type": "rate_limit_event", "rate_limit_info": info }).to_string()
    }

    #[test]
    fn a_recorded_event_gives_its_windows_and_no_id_is_kept() {
        let r = read_events(&format!("{{\"type\":\"system\"}}\n{RECORDED}\n{{\"type\":\"result\"}}"), at(NOW)).unwrap();
        assert_eq!((r.status, r.overage, r.reached.is_empty()), (Some(LimitStatus::Allowed), Some(false), true));
        assert_eq!(r.windows.len(), 2);
        assert_eq!(r.windows["five_hour"], Window { used: Some(0.24), resets_at: Some(at(1_797_931_800)), status: Some(LimitStatus::Allowed), read_at: at(NOW) });
        assert_eq!(r.windows["seven_day"].used, Some(0.34));
        let kept = serde_json::to_string(&r).unwrap();
        assert!(!["UUID", "SESSION", "SCOPE", "others"].iter().any(|x| kept.contains(x)), "{kept}");
        assert_eq!(serde_json::from_str::<Reading>(&kept).unwrap(), r);
    }

    #[test]
    fn every_field_is_optional_and_an_unknown_shape_is_no_reading() {
        for none in [
            "", "not json rate_limit_event", r#"{"type":"assistant","text":"rate_limit_event"}"#, r#"{"type":"rate_limit_event"}"#,
            &event(json!(null)), &event(json!([1])), &event(json!({"status": "brand_new"})), &event(json!({"unifiedWindows": "odd"})),
            &event(json!({"unifiedWindows": {"264d05e766ec": {"utilization": 0.5}, "seven_day_264d05": {"utilization": 0.5}}})),
            &event(json!({"unifiedWindows": {"five_hour": {"utilization": "24%"}}})),
        ] {
            assert_eq!(read_events(none, at(NOW)), None, "{none}");
        }
        // The documented form, one window; no share is not 0%.
        let r = read_events(&event(json!({"status": "allowed_warning", "rateLimitType": "seven_day_opus", "utilization": 0.91, "resetsAt": NOW + 100})), at(NOW)).unwrap();
        assert_eq!((r.windows["seven_day_opus"].used, r.windows["seven_day_opus"].status), (Some(0.91), Some(LimitStatus::AllowedWarning)));
        let r = read_events(&event(json!({"status": "allowed", "rateLimitType": "five_hour", "resetsAt": NOW + 100})), at(NOW)).unwrap();
        assert_eq!(r.windows["five_hour"].used, None);
        assert_eq!(read_events(&event(json!({"status": "allowed"})), at(NOW)).unwrap().windows.len(), 0);
        // Values that make no sense: left out.
        let r = read_events(&event(json!({"unifiedWindows": {"five_hour": {"utilization": 24, "resetsAt": NOW * 1000, "status": "allowed"}, "seven_day": {"utilization": -1, "resetsAt": NOW + 5}}})), at(NOW)).unwrap();
        assert_eq!((r.windows["five_hour"].used, r.windows["five_hour"].resets_at, r.windows["seven_day"].used), (None, None, None));
    }

    #[test]
    fn a_limit_is_reached_only_when_refused_with_a_reset_time_and_no_extra_usage() {
        let refused = |more: Value| {
            let mut info = json!({"status": "rejected", "rateLimitType": "five_hour", "resetsAt": NOW + 60});
            info.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            read_events(&event(info), at(NOW)).unwrap().reached.pop()
        };
        assert_eq!(refused(json!({})), Some(Reached { window: Some("five_hour".into()), until: at(NOW + 60), read_at: at(NOW) }));
        assert_eq!(refused(json!({"isUsingOverage": true})), None);
        assert_eq!(refused(json!({"resetsAt": null})), None);
        assert_eq!(refused(json!({"resetsAt": null, "unifiedWindows": {"five_hour": {"resetsAt": NOW + 70}}})).unwrap().until, at(NOW + 70));
        assert_eq!(refused(json!({"rateLimitType": "some-id-1"})).unwrap().window, None);
    }

    #[test]
    fn readings_are_merged_and_an_overlapping_older_call_takes_nothing_back() {
        let r = |now: i64, info: Value| read_events(&event(info), at(now)).unwrap();
        let first = read_events(RECORDED, at(NOW)).unwrap();
        // One window, no share: the last share stands, with its time; the other window is kept.
        let m = merge(first.clone(), r(NOW + 50, json!({"status": "allowed_warning", "rateLimitType": "five_hour", "resetsAt": 1_797_931_800})), at(NOW + 40));
        assert_eq!((m.windows["five_hour"].used, m.windows["five_hour"].read_at, m.windows["seven_day"].used), (Some(0.24), at(NOW), Some(0.34)));
        assert_eq!((m.status, m.read_at), (Some(LimitStatus::AllowedWarning), at(NOW + 50)));
        // The next window: the old share is gone.
        let next = json!({"status": "allowed", "rateLimitType": "five_hour", "resetsAt": 1_797_931_800 + 18_000});
        assert_eq!(merge(first.clone(), r(NOW + 50, next), at(NOW + 40)).windows["five_hour"].used, None);
        // Reached; an "allowed" of a call started before it changes nothing, one after it does.
        let hit = merge(first, r(NOW + 100, json!({"status": "rejected", "rateLimitType": "five_hour", "resetsAt": 1_797_931_800, "utilization": 1.0})), at(NOW + 90));
        let late = r(NOW + 101, json!({"status": "allowed", "rateLimitType": "five_hour", "resetsAt": 1_797_931_800, "utilization": 0.98}));
        let m = merge(hit.clone(), late.clone(), at(NOW + 80));
        assert_eq!((!m.reached.is_empty(), m.windows["five_hour"].used), (true, Some(1.0)));
        let m = merge(hit, late, at(NOW + 100));
        assert_eq!((!m.reached.is_empty(), m.windows["five_hour"].used), (false, Some(0.98)));
        // One family's limit is not taken back by an answer about another window.
        let opus = r(NOW, json!({"status": "rejected", "rateLimitType": "seven_day_opus", "resetsAt": NOW + 9_000}));
        let five = r(NOW + 10, json!({"status": "allowed", "rateLimitType": "five_hour"}));
        assert!(!merge(opus.clone(), five, at(NOW + 5)).reached.is_empty());
        let own = r(NOW + 10, json!({"status": "allowed", "rateLimitType": "seven_day_opus", "resetsAt": NOW + 90_000}));
        assert!(merge(opus, own, at(NOW + 5)).reached.is_empty());
        assert!(applies_to("seven_day_opus", "claude-Opus-5") && !applies_to("seven_day_opus", "haiku") && applies_to("seven_day", "haiku"));
    }

    #[test]
    fn an_answer_that_says_less_wipes_nothing_still_current() {
        let r = |now: i64, info: Value| read_events(&event(info), at(now)).unwrap();
        let first = read_events(RECORDED, at(NOW)).unwrap();
        let (reset, five) = (1_797_931_800, |m: &Reading| m.windows["five_hour"].clone());
        // No share, no reset time: both stay, with the share's own time.
        let bare = json!({"status": "allowed", "rateLimitType": "five_hour"});
        let m = merge(first.clone(), r(NOW + 50, bare.clone()), at(NOW + 40));
        assert_eq!(five(&m), Window { used: Some(0.24), resets_at: Some(at(reset)), status: Some(LimitStatus::Allowed), read_at: at(NOW) });
        // A share with no reset time: the time stays.
        let m = merge(m, r(NOW + 60, json!({"rateLimitType": "five_hour", "utilization": 0.3})), at(NOW + 55));
        assert_eq!((five(&m).used, five(&m).resets_at, five(&m).read_at), (Some(0.3), Some(at(reset)), at(NOW + 60)));
        assert_eq!((m.status, m.overage), (Some(LimitStatus::Allowed), Some(false)));
        // After the reset it is not current any more.
        let m = merge(first.clone(), r(reset + 5, bare.clone()), at(reset + 1));
        assert_eq!((five(&m).used, five(&m).resets_at, m.overage), (None, None, None));
        // The reset time comes later: the share read inside that window stays, an earlier one does not.
        let share = r(NOW, json!({"rateLimitType": "five_hour", "utilization": 0.5}));
        let timed = |t: i64| r(NOW + 9, json!({"rateLimitType": "five_hour", "status": "allowed", "resetsAt": t}));
        assert_eq!(five(&merge(share.clone(), timed(NOW + 18_000), at(NOW + 5))).used, Some(0.5));
        assert_eq!(five(&merge(share.clone(), timed(NOW + 18_001), at(NOW + 5))).used, None);
        // No reset time ever: a share is gone once its window must be.
        assert_eq!(five(&merge(share.clone(), r(NOW + 17_999, bare.clone()), at(NOW + 17_990))).used, Some(0.5));
        assert_eq!(five(&merge(share, r(NOW + 18_000, bare), at(NOW + 17_990))).used, None);
    }

    #[test]
    fn an_older_call_overwrites_nothing_newer() {
        let r = |now: i64, info: Value| read_events(&event(info), at(now)).unwrap();
        let reset = NOW + 9_000;
        let known = r(NOW, json!({"status": "allowed_warning", "rateLimitType": "five_hour", "resetsAt": reset, "utilization": 0.9, "isUsingOverage": true}));
        let late = |info: Value| merge(known.clone(), r(NOW + 5, info), at(NOW - 20));
        let m = late(json!({"status": "allowed", "rateLimitType": "five_hour", "resetsAt": reset, "utilization": 0.8, "isUsingOverage": false}));
        assert_eq!((m.status, m.overage, m.windows == known.windows), (Some(LimitStatus::AllowedWarning), Some(true), true));
        // The window before it: nothing of it. A higher share, or a window not known: added.
        assert_eq!(late(json!({"status": "allowed", "rateLimitType": "five_hour", "resetsAt": NOW - 9_000, "utilization": 1.0})).windows, known.windows);
        assert_eq!(late(json!({"rateLimitType": "five_hour", "resetsAt": reset, "utilization": 0.95})).windows["five_hour"].used, Some(0.95));
        assert_eq!(late(json!({"rateLimitType": "seven_day", "utilization": 0.1})).windows.len(), 2);
        // The time read never goes back.
        assert_eq!(merge(known.clone(), r(NOW - 5, json!({"status": "allowed"})), at(NOW - 20)).read_at, at(NOW));
    }

    #[test]
    fn a_reached_limit_stays_until_its_reset_or_a_newer_plain_yes() {
        let r = |now: i64, info: Value| read_events(&event(info), at(now)).unwrap();
        let hit = r(NOW, json!({"status": "rejected", "rateLimitType": "five_hour", "resetsAt": NOW + 600}));
        let then = |old: &Reading, info: Value| merge(old.clone(), r(NOW + 10, info), at(NOW + 5)).reached.into_iter().map(|h| (h.window.unwrap_or_default(), h.until)).collect::<Vec<_>>();
        let still = vec![("five_hour".to_string(), at(NOW + 600))];
        // Refused again with no time, a status not known, only another window's share: still reached.
        for less in [json!({"status": "rejected"}), json!({"status": "rejected", "rateLimitType": "five_hour"}), json!({"status": "new_word", "rateLimitType": "five_hour", "utilization": 1.0}), json!({"rateLimitType": "seven_day", "utilization": 0.4, "status": null})] {
            assert_eq!(then(&hit, less.clone()), still, "{less}");
        }
        // Allowed, or let through on extra usage: open.
        assert_eq!(then(&hit, json!({"status": "allowed"})), []);
        assert_eq!(then(&hit, json!({"status": "rejected", "rateLimitType": "five_hour", "isUsingOverage": true})), []);
        // Another limit reached as well: both stand. A newer time for the same one: that.
        assert_eq!(then(&hit, json!({"status": "rejected", "rateLimitType": "seven_day", "resetsAt": NOW + 9_000})).len(), 2);
        assert_eq!(then(&hit, json!({"status": "rejected", "rateLimitType": "five_hour", "resetsAt": NOW + 700})), [("five_hour".to_string(), at(NOW + 700))]);
        // Refused with no time where the window's reset is known: until that.
        let open = r(NOW, json!({"status": "allowed", "rateLimitType": "five_hour", "resetsAt": NOW + 600, "utilization": 0.9}));
        assert_eq!(then(&open, json!({"status": "rejected", "rateLimitType": "five_hour"})), still);
        // Past its reset it is over; refused then with no time, or a time that is past, there is nothing to wait for.
        for stale in [json!({"status": "rejected", "rateLimitType": "five_hour"}), json!({"status": "rejected", "rateLimitType": "five_hour", "resetsAt": NOW + 600})] {
            let again = r(NOW + 601, stale);
            assert!(again.refused() && merge(hit.clone(), again, at(NOW + 600)).reached.is_empty());
        }
    }

    #[test]
    fn a_reading_stops_a_run_only_for_a_limit_met_since_it_started() {
        let r = |info: Value| read_events(&event(info), at(NOW)).unwrap();
        let hit = r(json!({"status": "rejected", "rateLimitType": "five_hour", "resetsAt": NOW + 600}));
        let stops = |r: &Reading, model: &str, since: i64, now: i64| r.stops(model, at(since), at(now)).map(|l| l.until);
        assert_eq!(stops(&hit, "opus", NOW, NOW + 1), Some(Some(at(NOW + 600))));
        // Read before it started; past its reset.
        assert_eq!((stops(&hit, "opus", NOW + 1, NOW + 2), stops(&hit, "opus", NOW, NOW + 600)), (None, None));
        let opus = r(json!({"status": "rejected", "rateLimitType": "seven_day_opus", "resetsAt": NOW + 600}));
        assert_eq!((stops(&opus, "claude-opus-5", NOW, NOW).is_some(), stops(&opus, "sonnet", NOW, NOW)), (true, None));
        let timeless = r(json!({"status": "rejected", "rateLimitType": "five_hour"}));
        assert_eq!((stops(&timeless, "opus", NOW, NOW), stops(&timeless, "opus", NOW + 1, NOW + 1)), (Some(None), None));
        for open in [json!({"status": "allowed", "rateLimitType": "five_hour", "utilization": 1.0}), json!({"status": "rejected", "rateLimitType": "five_hour", "isUsingOverage": true})] {
            assert_eq!(stops(&r(open), "opus", NOW, NOW), None);
        }
        // Answered all the same: it went through past the limit, for its model.
        assert_eq!(stops(&hit.clone().answered("opus"), "opus", NOW, NOW), None);
        assert_eq!(opus.clone().answered("sonnet"), opus);
        assert!(merge(hit.clone(), Reading { read_at: at(NOW + 5), ..hit.answered("opus") }, at(NOW + 1)).reached.is_empty());
    }

    #[test]
    fn a_window_of_a_kind_not_known_keeps_its_name() {
        let r = read_events(&event(json!({"unifiedWindows": {"monthly": {"utilization": 0.5}, "seven_day_extra_usage": {"utilization": 0.1}, "Ab3": {"utilization": 0.5}, "org-1": {"utilization": 0.5}}})), at(NOW)).unwrap();
        assert_eq!(r.windows.keys().collect::<Vec<_>>(), ["monthly", "seven_day_extra_usage"]);
        assert_eq!((known("seven_day_opus"), known("seven_day"), known("monthly"), known("five_hourly"), known("seven_day_extra_usage")), (Some(("seven_day", Some("opus"))), Some(("seven_day", None)), None, None, None));
    }
}
