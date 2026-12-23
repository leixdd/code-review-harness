//! The subscription's limits (backlog B-31, decision 0039): the newest
//! reading of what Claude Code's output reported in a review that ran
//! anyway, kept in the database; what the API and the page say of it; and
//! whether automatic reviews wait for a window to reset. Nothing is asked
//! of the CLI only to read a limit, and a figure not reported is said to
//! be that, never guessed. The hold is worked out from what is stored each
//! time a review is claimed, so a restart changes nothing.

use super::model::Trigger;
use super::{db, notify, ReviewerState};
use crate::platform::log::{self, Reason};
use crate::platform::limits::{applies_to, known, label, merge, LimitStatus, LimitsKnown, LimitsSink, Reading};
use crate::platform::provider::Provider;
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

/// How often the reset times are looked at, for the page and the workers.
const LOOK_EVERY: Duration = Duration::from_secs(5);

/// What cannot be read right now. It is looked at every few seconds from
/// many places, so each failure is logged once, when it starts.
#[derive(Default)]
pub struct Outages(Mutex<BTreeSet<&'static str>>);

impl Outages {
    /// Notes whether reading `what` failed; true when that is news to log.
    fn starts(&self, what: &'static str, failed: bool) -> bool {
        let mut now = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if failed {
            now.insert(what)
        } else {
            now.remove(what);
            false
        }
    }
}

/// Why automatic reviews wait, until when, and when the figure behind it
/// was read.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Hold {
    pub why: String,
    pub until: DateTime<Utc>,
    pub read_at: DateTime<Utc>,
    /// The same `why`, in numbers and fixed words, for the log.
    #[serde(skip)]
    pub window: &'static str,
    /// Its share in percent and the line it is at; `None`: it is reached.
    #[serde(skip)]
    pub over: Option<(i64, i32)>,
}

/// What is known now, and what the review job runs on.
#[derive(Debug, Clone)]
pub struct Now {
    /// The review job's provider; `None` when its settings cannot be read.
    pub provider: Option<Provider>,
    pub model: String,
    pub reading: Option<Reading>,
    pub hold_at: Option<i32>,
    /// A sentence when what is stored could not be read, so nothing is held.
    pub problem: Option<&'static str>,
    pub at: DateTime<Utc>,
}

/// A window by a name fixed here, for the metrics and the log.
fn window_of(name: &str) -> &'static str {
    ["five_hour", "seven_day", "seven_day_opus", "seven_day_sonnet"].into_iter().find(|k| *k == name).unwrap_or("other")
}

/// A share in whole percent, rounded down so it never reads as at a line
/// it is still under.
fn percent(used: f64) -> i64 {
    (used * 100.0 + 1e-6).floor() as i64
}

impl Now {
    /// Why a review the poller queued waits now, until the last of the
    /// windows in its way resets; `None`: it does not. Only when the
    /// review job runs on Claude Code. A window with no reset time holds
    /// nothing: nothing would say when to go on.
    pub fn hold(&self) -> Option<Hold> {
        let r = self.reading.as_ref().filter(|_| self.provider == Some(Provider::ClaudeCli))?;
        let mut holds: Vec<Hold> = self.reached().into_iter().collect();
        if let Some(line) = self.hold_at {
            // Only windows of a kind known here: what another one's share
            // is of, nobody said.
            for (name, w) in r.windows.iter().filter(|(name, _)| known(name).is_some() && applies_to(name, &self.model)) {
                if let (Some(used), Some(until)) = (w.used.map(percent), w.resets_at.filter(|t| *t > self.at)) {
                    if used >= i64::from(line) {
                        holds.push(Hold { why: format!("The Claude subscription's {} is {used}% used; automatic reviews wait from {line}%.", label(name)), until, read_at: w.read_at, window: window_of(name), over: Some((used, line)) });
                    }
                }
            }
        }
        // The one that ends last; of two that end together, the first.
        holds.into_iter().rev().max_by_key(|h| h.until)
    }

    /// The limit Claude Code said is reached, while its reset is to come;
    /// of several, the one that ends last.
    pub fn reached(&self) -> Option<Hold> {
        let r = self.reading.as_ref().filter(|_| self.provider == Some(Provider::ClaudeCli))?;
        let last = r.reached.iter().filter(|h| h.until > self.at && h.window.as_deref().is_none_or(|w| applies_to(w, &self.model))).max_by_key(|h| h.until)?;
        let which = last.window.as_deref().map_or_else(|| "usage limit".to_string(), label);
        Some(Hold { why: format!("The Claude subscription's {which} is reached."), until: last.until, read_at: last.read_at, window: last.window.as_deref().map_or("usage", window_of), over: None })
    }

    /// What a person starting a review now should know: it runs, but near
    /// or past a limit. `None` when there is nothing to warn of.
    pub fn warning(&self) -> Option<String> {
        let runs = "A review started by hand still runs, and may fail if the limit is reached.";
        if let Some(h) = self.hold() {
            return Some(format!("{} {runs}", h.why));
        }
        let r = self.reading.as_ref().filter(|_| self.provider == Some(Provider::ClaudeCli))?;
        let near = r.windows.iter().find(|(name, w)| w.status.is_some_and(|s| s != LimitStatus::Allowed) && w.resets_at.is_some_and(|t| t > self.at) && applies_to(name, &self.model));
        near.map(|(name, _)| format!("Claude Code says the subscription's {} is nearly used up. {runs}", label(name)))
    }

    /// `limits` in `GET /api/settings` and `GET /api/reviews`.
    pub fn json(&self) -> Value {
        let windows: Vec<Value> = self
            .reading
            .iter()
            .flat_map(|r| &r.windows)
            .map(|(name, w)| {
                let reset = w.resets_at.is_some_and(|t| t <= self.at);
                json!({
                    "window": name,
                    "label": label(name),
                    // Of a window that has reset since, the share is not known.
                    "used_percent": w.used.filter(|_| !reset).map(percent),
                    "resets_at": w.resets_at,
                    "reset_since": reset,
                    "status": w.status.filter(|_| !reset),
                    "read_at": w.read_at,
                })
            })
            .collect();
        let note = match self.provider {
            Some(Provider::ClaudeCli) => "Other use of the same Claude login counts too, and a figure is as old as the last review that ran on it: nothing is asked only to read the limits.",
            Some(Provider::OpenCodeCli) => "OpenCode does not report a subscription's limits in the output a review reads, so they are not shown and automatic reviews are never held for them.",
            Some(Provider::Api) => "Reviews run on an API paid per call, so no subscription's limits apply to them.",
            None => "Which model reviews use could not be read, so automatic reviews are not held for a limit.",
        };
        json!({
            "provider": self.provider.map(Provider::name),
            "applies": self.provider == Some(Provider::ClaudeCli),
            "reported": !windows.is_empty(),
            "windows": windows,
            "extra_usage": self.reading.as_ref().and_then(|r| r.overage),
            "read_at": self.reading.as_ref().map(|r| r.read_at),
            "hold": self.hold(),
            "problem": self.problem,
            "warning": self.warning(),
            "note": note,
        })
    }

    /// Why this review waits: only a queued one the poller asked for.
    pub fn waiting(&self, status: &str, trigger: &str) -> Option<Hold> {
        if status == "queued" && trigger == Trigger::Auto.name() {
            self.hold()
        } else {
            None
        }
    }

    /// What changes with no new reading: the hold, which windows have
    /// reset, and whether what is stored can be read.
    fn by_the_clock(&self) -> (Option<Hold>, Vec<String>, Option<&'static str>) {
        let reset = self.reading.iter().flat_map(|r| &r.windows).filter(|(_, w)| w.resets_at.is_some_and(|t| t <= self.at)).map(|(n, _)| n.clone()).collect();
        (self.hold(), reset, self.problem)
    }
}

/// What is known now. What cannot be read holds nothing, is logged once
/// and is said (`problem`).
pub async fn now(state: &ReviewerState) -> Now {
    let look = |what: &'static str, error: Option<log::Why>| {
        if state.limits_outages.starts(what, error.is_some()) {
            log::warn("limits.read_failed", "the subscription's limits could not be read, so automatic reviews are not held for them").word("what", what).reason(error.unwrap_or_default()).write();
        }
    };
    let stored = db::job_models(&state.pool).await;
    look("the models per job", stored.as_ref().err().map(|e| e.why()));
    let (provider, model) = match stored {
        Ok(stored) => match super::job_models::config_from(&state.config, &stored, false) {
            Ok(c) => (Some(c.provider), c.model),
            // The review that needs them fails with this sentence itself.
            Err(_) => (None, String::new()),
        },
        Err(_) => (None, String::new()),
    };
    let stored = db::limits(&state.pool, Provider::ClaudeCli.name()).await;
    look("the settings and the last reading", stored.as_ref().err().map(|e| e.why()));
    let (hold_at, reading, problem) = match stored {
        Ok((hold_at, reading)) => {
            look("the stored reading", reading.as_ref().err().map(|e| e.why()));
            let problem = reading.is_err().then_some("The stored reading of the subscription's limits cannot be read, so automatic reviews are not held for a limit until a review brings a new one.");
            (hold_at, reading.ok().flatten(), problem)
        }
        Err(_) => (None, None, Some("The subscription's limits could not be read from the database, so automatic reviews are not held for them now.")),
    };
    Now { provider, model, reading, hold_at, problem, at: Utc::now() }
}

/// The windows' shares for the metrics, by names fixed here (the most used
/// of those with none), and whether automatic reviews wait for a limit now.
pub async fn shares(state: &ReviewerState) -> (Vec<(&'static str, f64)>, bool) {
    let now = now(state).await;
    (shares_of(&now), now.hold().is_some())
}

fn shares_of(now: &Now) -> Vec<(&'static str, f64)> {
    let mut out: BTreeMap<&'static str, f64> = BTreeMap::new();
    if now.provider != Some(Provider::ClaudeCli) {
        return Vec::new();
    }
    for (name, w) in now.reading.iter().flat_map(|r| &r.windows) {
        let Some(used) = w.used.filter(|_| !w.resets_at.is_some_and(|t| t <= now.at)) else { continue };
        let most = out.entry(window_of(name)).or_insert(used);
        *most = most.max(used);
    }
    out.into_iter().collect()
}

/// Where a run's readings go: stored and published before the call that
/// brought them returns, so the next review claimed sees them. `refused`
/// is set when a call on `model`, the review's, was refused for a limit (a
/// summary on another model says nothing of why the review ended). Called from the run's
/// threads, which are not the async runtime's; a write that fails or takes
/// too long is logged and changes nothing for the review.
pub fn sink(state: &Arc<ReviewerState>, model: &str, refused: Arc<AtomicBool>) -> LimitsSink {
    let (state, runtime, model) = (state.clone(), tokio::runtime::Handle::current(), model.trim().to_string());
    LimitsSink(Arc::new(move |reading, asked, on| {
        if reading.refused() && on.unwrap_or_default() == model {
            refused.store(true, Ordering::Relaxed);
        }
        let write = db::save_limits(&state.pool, Provider::ClaudeCli.name(), reading, asked, merge);
        match runtime.block_on(async { tokio::time::timeout(Duration::from_secs(10), write).await }) {
            Ok(Ok(replaced)) => {
                if let Some(why) = replaced {
                    log::warn("limits.replaced", "the stored reading of the subscription's limits could not be read; a new one took its place").reason(why).write();
                }
                state.events.publish("limits.changed", notify::limits(Provider::ClaudeCli.name()));
            }
            Ok(Err(e)) => log::error("limits.write_failed", "storing the subscription's limits failed").reason(e).write(),
            Err(_) => log::error("limits.write_failed", "storing the subscription's limits took too long").write(),
        }
    }))
}

/// The newest reading, for a run to look at before each of its calls: a
/// limit another run just met stops it too. Called from the run's threads,
/// as `sink`. One that cannot be read in time stops nothing (`watch` logs
/// that it cannot be read).
pub fn last_read(state: &Arc<ReviewerState>) -> LimitsKnown {
    let (state, runtime) = (state.clone(), tokio::runtime::Handle::current());
    LimitsKnown(Arc::new(move || {
        let read = db::limits(&state.pool, Provider::ClaudeCli.name());
        runtime.block_on(async { tokio::time::timeout(Duration::from_secs(5), read).await }).ok()?.ok()?.1.ok()?
    }))
}

/// Why automatic reviews wait now: which window, how full or reached.
fn held_line(h: &Hold) -> log::Line {
    let line = log::info("limits.held", "automatic reviews wait for the subscription's limit").word("window", h.window).until(h.until);
    match h.over {
        Some((used, from)) => line.word("why", "nearly_used").count("used_percent", used).count("hold_at_percent", from),
        None => line.word("why", "reached"),
    }
}

/// Tells the pages, and wakes the workers, when time alone changed
/// something: a window reset, a wait ended.
pub async fn watch(state: Arc<ReviewerState>) {
    let mut last = now(&state).await.by_the_clock();
    loop {
        tokio::time::sleep(LOOK_EVERY).await;
        let next = now(&state).await.by_the_clock();
        if next != last {
            match (&last.0, &next.0) {
                (None, Some(h)) => held_line(h).write(),
                (Some(_), None) => log::info("limits.over", "the wait for the subscription's limit is over").write(),
                _ => {}
            }
            state.events.publish("limits.changed", notify::limits(Provider::ClaudeCli.name()));
            state.queued.notify_waiters();
            last = next;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::limits::read_events;

    const T: i64 = 1_797_923_091;

    fn at(secs: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(secs, 0).unwrap()
    }

    fn known_as(info: Value, hold_at: Option<i32>, now: i64) -> Now {
        let line = json!({ "type": "rate_limit_event", "rate_limit_info": info }).to_string();
        Now { provider: Some(Provider::ClaudeCli), model: "opus".into(), reading: read_events(&line, at(T)), hold_at, problem: None, at: at(now) }
    }

    fn windows(five: f64, seven: f64) -> Value {
        json!({"status": "allowed", "rateLimitType": "five_hour", "resetsAt": T + 100, "unifiedWindows": {
            "five_hour": {"utilization": five, "resetsAt": T + 100, "status": "allowed"},
            "seven_day": {"utilization": seven, "resetsAt": T + 9000, "status": "allowed"}}})
    }

    #[test]
    fn the_metrics_name_only_windows_known_here_and_leave_out_what_has_reset() {
        assert_eq!(shares_of(&known_as(windows(0.24, 0.34), None, T)), [("five_hour", 0.24), ("seven_day", 0.34)]);
        assert_eq!(shares_of(&known_as(windows(0.24, 0.34), None, T + 100)), [("seven_day", 0.34)]);
        let odd = json!({"unifiedWindows": {"monthly": {"utilization": 0.5}, "yearly": {"utilization": 0.7}, "five_hour": {}}});
        assert_eq!(shares_of(&known_as(odd, None, T)), [("other", 0.7)]);
        assert!(shares_of(&Now { provider: Some(Provider::Api), ..known_as(windows(0.2, 0.3), None, T) }).is_empty());
    }

    #[test]
    fn automatic_reviews_wait_at_the_line_until_the_last_window_over_it_resets() {
        assert_eq!(known_as(windows(0.99, 0.99), None, T).hold(), None);
        assert_eq!(known_as(windows(0.799, 0.1), Some(80), T).hold(), None);
        let h = known_as(windows(0.29, 0.1), Some(29), T).hold().unwrap();
        assert_eq!((h.why.as_str(), h.until), ("The Claude subscription's 5-hour limit is 29% used; automatic reviews wait from 29%.", at(T + 100)));
        // Both over it: the later one. The first has reset: still the later.
        assert_eq!(known_as(windows(0.9, 0.8), Some(80), T).hold().unwrap().until, at(T + 9000));
        assert_eq!(known_as(windows(0.9, 0.1), Some(80), T + 100).hold(), None);
        // Nothing reported, no reset time, another provider, another family of models: no wait.
        assert_eq!(known_as(json!({"status": "odd"}), Some(1), T).hold(), None);
        assert_eq!(known_as(json!({"rateLimitType": "five_hour", "utilization": 1.0}), Some(1), T).hold(), None);
        for p in [Some(Provider::Api), Some(Provider::OpenCodeCli), None] {
            assert_eq!(Now { provider: p, ..known_as(windows(1.0, 1.0), Some(1), T) }.hold(), None);
        }
        let sonnet = json!({"rateLimitType": "seven_day_sonnet", "utilization": 1.0, "resetsAt": T + 50});
        assert_eq!(known_as(sonnet.clone(), Some(80), T).hold(), None);
        assert!(Now { model: "claude-sonnet-5".into(), ..known_as(sonnet, Some(80), T) }.hold().unwrap().why.contains("7-day limit (sonnet)"));
    }

    #[test]
    fn the_log_says_why_reviews_are_held() {
        let setup = log::Setup { level: log::Level::Info, format: log::Format::Text, redact: |_| 0, describe: |_| None };
        let text = held_line(&known_as(windows(0.91, 0.2), Some(80), T).hold().unwrap()).as_written(&setup);
        assert!(text.contains("window=five_hour ") && text.trim_end().ends_with("why=nearly_used used_percent=91 hold_at_percent=80"), "{text}");
        let hit = json!({"status": "rejected", "rateLimitType": "monthly", "resetsAt": T + 100});
        let text = held_line(&known_as(hit, None, T).hold().unwrap()).as_written(&setup);
        assert!(text.contains("window=other ") && text.trim_end().ends_with("why=reached"), "{text}");
    }

    #[test]
    fn a_reached_limit_always_holds_until_its_reset_and_only_automatic_reviews() {
        let hit = json!({"status": "rejected", "rateLimitType": "five_hour", "resetsAt": T + 100});
        let k = known_as(hit.clone(), None, T);
        assert_eq!(k.hold(), Some(Hold { why: "The Claude subscription's 5-hour limit is reached.".into(), until: at(T + 100), read_at: at(T), window: "five_hour", over: None }));
        assert!(k.waiting("queued", "auto").is_some());
        assert!(k.waiting("queued", "manual").is_none() && k.waiting("running", "auto").is_none());
        assert!(k.warning().unwrap().contains("still runs"));
        let after = known_as(hit, None, T + 100);
        assert_eq!((after.hold(), after.warning()), (None, None));
    }

    #[test]
    fn a_window_that_reset_shows_no_share_and_nothing_reported_is_said_so() {
        let j = known_as(windows(0.24, 0.34), None, T).json();
        assert_eq!((&j["reported"], &j["windows"][0]["label"], &j["windows"][0]["used_percent"]), (&json!(true), &json!("5-hour limit"), &json!(24)));
        let j = known_as(windows(0.24, 0.34), None, T + 200).json();
        assert_eq!((&j["windows"][0]["used_percent"], &j["windows"][0]["reset_since"], &j["windows"][1]["used_percent"]), (&Value::Null, &json!(true), &json!(34)));
        let none = Now { reading: None, ..known_as(json!(null), None, T) }.json();
        assert_eq!((&none["reported"], &none["windows"], &none["hold"]), (&json!(false), &json!([]), &Value::Null));
        let open = Now { provider: Some(Provider::OpenCodeCli), ..known_as(json!(null), None, T) }.json();
        assert!(open["note"].as_str().unwrap().contains("OpenCode does not report"));
        let warned = known_as(json!({"status": "allowed_warning", "rateLimitType": "five_hour", "resetsAt": T + 9}), None, T);
        assert!(warned.warning().unwrap().contains("nearly used up") && warned.hold().is_none());
    }

    #[test]
    fn of_two_reached_limits_the_later_reset_and_the_last_ones_time_read() {
        let at_reset = |now: i64, info: Value| {
            let line = json!({ "type": "rate_limit_event", "rate_limit_info": info }).to_string();
            read_events(&line, at(now)).unwrap()
        };
        let first = at_reset(T, json!({"status": "rejected", "rateLimitType": "five_hour", "resetsAt": T + 100}));
        let k = |reading: &Reading, now: i64| Now { reading: Some(reading.clone()), ..known_now(now) };
        assert_eq!(k(&first, T + 100).reached(), None);
        // Refused again after the reset: the new time; with no time: nothing to wait for.
        let again = merge(first.clone(), at_reset(T + 105, json!({"status": "rejected", "rateLimitType": "five_hour", "resetsAt": T + 900})), at(T + 101));
        assert_eq!(k(&again, T + 105).reached().map(|h| (h.until, h.read_at)), Some((at(T + 900), at(T + 105))));
        let timeless = merge(first.clone(), at_reset(T + 105, json!({"status": "rejected", "rateLimitType": "five_hour"})), at(T + 101));
        assert_eq!(k(&timeless, T + 105).reached(), None);
        let both = merge(first, at_reset(T + 5, json!({"status": "rejected", "rateLimitType": "seven_day", "resetsAt": T + 9000})), at(T + 1));
        assert!(k(&both, T + 5).hold().unwrap().why.contains("7-day limit is reached"));
    }

    fn known_now(now: i64) -> Now {
        known_as(json!(null), None, now)
    }

    #[test]
    fn a_window_not_known_is_shown_by_its_name_and_holds_nothing_by_its_share() {
        let k = known_as(json!({"status": "allowed", "unifiedWindows": {"monthly": {"utilization": 0.95, "resetsAt": T + 100}}}), Some(50), T);
        let j = k.json();
        assert_eq!((&j["windows"][0]["label"], &j["windows"][0]["used_percent"]), (&json!("monthly limit"), &json!(95)));
        assert_eq!(k.hold(), None);
        assert_eq!((label("seven_day_opus"), label("five_hour"), label("five_hourly")), ("7-day limit (opus)".into(), "5-hour limit".into(), "five_hourly limit".into()));
        // The CLI refused calls for it, with a time: that does hold.
        let hit = known_as(json!({"status": "rejected", "rateLimitType": "monthly", "resetsAt": T + 100}), None, T);
        assert!(hit.hold().unwrap().why.contains("monthly limit is reached"));
    }

    #[test]
    fn a_failure_is_news_once_per_outage() {
        let o = Outages::default();
        let news: Vec<bool> = [true, true, true, false, false, true, true].map(|failed| o.starts("a", failed)).to_vec();
        assert_eq!(news, [true, false, false, false, false, true, false]);
        assert!(o.starts("b", true), "another thing failing is its own news");
    }
}
