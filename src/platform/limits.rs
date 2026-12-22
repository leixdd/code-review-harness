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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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
    /// The window, when it is one known here.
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
    pub reached: Option<Reached>,
    pub read_at: DateTime<Utc>,
}

/// Whether a name is a window's (`five_hour`, `seven_day`, or one of them
/// for one family of models, `seven_day_opus`). Anything else, which could
/// be an id, is not kept.
fn is_window(name: &str) -> bool {
    ["five_hour", "seven_day"].iter().any(|base| match name.strip_prefix(base) {
        Some("") => true,
        Some(rest) => rest.strip_prefix('_').is_some_and(|f| (1..=20).contains(&f.len()) && f.bytes().all(|b| b.is_ascii_lowercase())),
        None => false,
    })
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
    let mut r = Reading { status: LimitStatus::read(&info["status"]), overage: info["isUsingOverage"].as_bool(), windows: BTreeMap::new(), reached: None, read_at: now };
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
        }
    }
    // Refused, unless the call went through on extra usage.
    if r.status == Some(LimitStatus::Rejected) && r.overage != Some(true) {
        let until = time(&info["resetsAt"], now).or_else(|| r.windows.get(about?)?.resets_at);
        r.reached = until.map(|until| Reached { window: about.map(str::to_owned), until, read_at: now });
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
    match window.strip_prefix("five_hour_").or_else(|| window.strip_prefix("seven_day_")) {
        Some(family) => model.to_ascii_lowercase().contains(family),
        None => true,
    }
}

/// `new`, from a call started at `asked`, put on top of what was known.
/// Windows it does not mention are kept. Calls overlap, so a call started
/// before the last reading may report an older state: within the same
/// window it never lowers the share, and never takes back that the limit
/// was reached.
pub fn merge(old: Reading, new: Reading, asked: DateTime<Utc>) -> Reading {
    let mut windows = old.windows;
    // The windows this answer says are open.
    let open: Vec<String> = new.windows.iter().filter(|(_, w)| w.status.is_some_and(|s| s != LimitStatus::Rejected)).map(|(n, _)| n.clone()).collect();
    for (name, mut w) in new.windows {
        if let Some(o) = windows.get(&name).filter(|o| o.resets_at == w.resets_at) {
            let older_call = asked < o.read_at;
            // The share left out: the last one stands, with its own time.
            if (w.used.is_none() && o.used.is_some()) || (older_call && o.used > w.used) {
                (w.used, w.read_at) = (o.used, o.read_at);
            }
        }
        windows.insert(name, w);
    }
    let reached = match (new.reached, old.reached) {
        (Some(n), _) => Some(n),
        (None, Some(o)) => {
            // Taken back only by an answer that ran after it; a limit of
            // one family of models only by an answer about that window.
            let about_it = match &o.window {
                Some(name) if name != "five_hour" && name != "seven_day" => open.contains(name),
                _ => new.status.is_some(),
            };
            (asked < o.read_at || !about_it).then_some(o)
        }
        (None, None) => None,
    };
    Reading { status: new.status, overage: new.overage, windows, reached, read_at: new.read_at }
}

type Take = dyn Fn(Reading, DateTime<Utc>) + Send + Sync;

/// Where a command-line agent's readings go: called with each reading and
/// when its call started, before the call returns.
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
        assert_eq!((r.status, r.overage, r.reached.is_none()), (Some(LimitStatus::Allowed), Some(false), true));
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
            read_events(&event(info), at(NOW)).unwrap().reached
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
        assert_eq!((m.reached.is_some(), m.windows["five_hour"].used), (true, Some(1.0)));
        let m = merge(hit, late, at(NOW + 100));
        assert_eq!((m.reached.is_some(), m.windows["five_hour"].used), (false, Some(0.98)));
        // One family's limit is not taken back by an answer about another window.
        let opus = r(NOW, json!({"status": "rejected", "rateLimitType": "seven_day_opus", "resetsAt": NOW + 9_000}));
        let five = r(NOW + 10, json!({"status": "allowed", "rateLimitType": "five_hour"}));
        assert!(merge(opus.clone(), five, at(NOW + 5)).reached.is_some());
        let own = r(NOW + 10, json!({"status": "allowed", "rateLimitType": "seven_day_opus", "resetsAt": NOW + 90_000}));
        assert!(merge(opus, own, at(NOW + 5)).reached.is_none());
        assert!(applies_to("seven_day_opus", "claude-Opus-5") && !applies_to("seven_day_opus", "haiku") && applies_to("seven_day", "haiku"));
    }
}
