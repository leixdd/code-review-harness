//! The subscription's limits (backlog B-31, decision 0039): the newest
//! reading of what Claude Code's output reported in a review that ran
//! anyway, kept in the database; what the API and the page say of it; and
//! whether automatic reviews wait for a window to reset. Nothing is asked
//! of the CLI only to read a limit, and a figure not reported is said to
//! be that, never guessed. The hold is worked out from what is stored each
//! time a review is claimed, so a restart changes nothing.

use super::model::Trigger;
use super::{db, notify, ReviewerState};
use crate::platform::limits::{applies_to, merge, LimitStatus, LimitsSink, Reading};
use crate::platform::provider::Provider;
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// How often the reset times are looked at, for the page and the workers.
const LOOK_EVERY: Duration = Duration::from_secs(5);

/// Why automatic reviews wait, and until when.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Hold {
    pub why: String,
    pub until: DateTime<Utc>,
}

/// What is known now, and what the review job runs on.
#[derive(Debug, Clone)]
pub struct Now {
    /// The review job's provider; `None` when its settings cannot be read.
    pub provider: Option<Provider>,
    pub model: String,
    pub reading: Option<Reading>,
    pub hold_at: Option<i32>,
    pub at: DateTime<Utc>,
}

/// A window in words: "5-hour limit", "7-day limit (opus)".
fn label(window: &str) -> String {
    let (base, words) = if window.starts_with("five_hour") { ("five_hour", "5-hour limit") } else { ("seven_day", "7-day limit") };
    match window.strip_prefix(base).and_then(|r| r.strip_prefix('_')) {
        Some(family) => format!("{words} ({family})"),
        None => words.to_string(),
    }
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
        if self.provider != Some(Provider::ClaudeCli) {
            return None;
        }
        let r = self.reading.as_ref()?;
        let mut holds: Vec<Hold> = Vec::new();
        if let Some(reached) = r.reached.as_ref().filter(|h| h.until > self.at && h.window.as_deref().is_none_or(|w| applies_to(w, &self.model))) {
            let which = reached.window.as_deref().map_or_else(|| "usage limit".to_string(), label);
            holds.push(Hold { why: format!("The Claude subscription's {which} is reached."), until: reached.until });
        }
        if let Some(line) = self.hold_at {
            for (name, w) in r.windows.iter().filter(|(name, _)| applies_to(name, &self.model)) {
                if let (Some(used), Some(until)) = (w.used.map(percent), w.resets_at.filter(|t| *t > self.at)) {
                    if used >= i64::from(line) {
                        holds.push(Hold { why: format!("The Claude subscription's {} is {used}% used; automatic reviews wait from {line}%.", label(name)), until });
                    }
                }
            }
        }
        // The one that ends last; of two that end together, the first.
        holds.into_iter().rev().max_by_key(|h| h.until)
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

    /// What changes by time alone: the hold, and which windows have reset.
    fn by_the_clock(&self) -> (Option<Hold>, Vec<String>) {
        let reset = self.reading.iter().flat_map(|r| &r.windows).filter(|(_, w)| w.resets_at.is_some_and(|t| t <= self.at)).map(|(n, _)| n.clone()).collect();
        (self.hold(), reset)
    }
}

/// What is known now. What cannot be read is logged and holds nothing.
pub async fn now(state: &ReviewerState) -> Now {
    let failed = |what: &str, e: &dyn std::fmt::Display| eprintln!("the subscription's limits: reading {what} failed: {e}");
    let (provider, model) = match db::job_models(&state.pool).await {
        Ok(stored) => match super::job_models::config_from(&state.config, &stored, false) {
            Ok(c) => (Some(c.provider), c.model),
            // The review that needs them fails with this sentence itself.
            Err(_) => (None, String::new()),
        },
        Err(e) => {
            failed("the models per job", &e);
            (None, String::new())
        }
    };
    let (hold_at, reading) = db::limits(&state.pool, Provider::ClaudeCli.name()).await.unwrap_or_else(|e| {
        failed("them", &e);
        (None, None)
    });
    Now { provider, model, reading, hold_at, at: Utc::now() }
}

/// Where a run's readings go: stored and published before the call that
/// brought them returns, so the next review claimed sees them. `reached`
/// is set when one says the limit is reached. Called from the run's
/// threads, which are not the async runtime's; a write that fails or takes
/// too long is logged and changes nothing for the review.
pub fn sink(state: &Arc<ReviewerState>, reached: Arc<AtomicBool>) -> LimitsSink {
    let (state, runtime) = (state.clone(), tokio::runtime::Handle::current());
    LimitsSink(Arc::new(move |reading, asked| {
        if reading.reached.is_some() {
            reached.store(true, Ordering::Relaxed);
        }
        let write = db::save_limits(&state.pool, Provider::ClaudeCli.name(), reading, asked, merge);
        match runtime.block_on(async { tokio::time::timeout(Duration::from_secs(10), write).await }) {
            Ok(Ok(())) => state.events.publish("limits.changed", notify::limits(Provider::ClaudeCli.name())),
            Ok(Err(e)) => eprintln!("storing the subscription's limits failed: {e}"),
            Err(_) => eprintln!("storing the subscription's limits took too long"),
        }
    }))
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
                (None, Some(h)) => eprintln!("automatic reviews wait until {}: {}", h.until.format("%Y-%m-%d %H:%M UTC"), h.why),
                (Some(_), None) => eprintln!("automatic reviews: the wait for the subscription's limit is over"),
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

    fn known(info: Value, hold_at: Option<i32>, now: i64) -> Now {
        let line = json!({ "type": "rate_limit_event", "rate_limit_info": info }).to_string();
        Now { provider: Some(Provider::ClaudeCli), model: "opus".into(), reading: read_events(&line, at(T)), hold_at, at: at(now) }
    }

    fn windows(five: f64, seven: f64) -> Value {
        json!({"status": "allowed", "rateLimitType": "five_hour", "resetsAt": T + 100, "unifiedWindows": {
            "five_hour": {"utilization": five, "resetsAt": T + 100, "status": "allowed"},
            "seven_day": {"utilization": seven, "resetsAt": T + 9000, "status": "allowed"}}})
    }

    #[test]
    fn automatic_reviews_wait_at_the_line_until_the_last_window_over_it_resets() {
        assert_eq!(known(windows(0.99, 0.99), None, T).hold(), None);
        assert_eq!(known(windows(0.799, 0.1), Some(80), T).hold(), None);
        let h = known(windows(0.29, 0.1), Some(29), T).hold().unwrap();
        assert_eq!((h.why.as_str(), h.until), ("The Claude subscription's 5-hour limit is 29% used; automatic reviews wait from 29%.", at(T + 100)));
        // Both over it: the later one. The first has reset: still the later.
        assert_eq!(known(windows(0.9, 0.8), Some(80), T).hold().unwrap().until, at(T + 9000));
        assert_eq!(known(windows(0.9, 0.1), Some(80), T + 100).hold(), None);
        // Nothing reported, no reset time, another provider, another family of models: no wait.
        assert_eq!(known(json!({"status": "odd"}), Some(1), T).hold(), None);
        assert_eq!(known(json!({"rateLimitType": "five_hour", "utilization": 1.0}), Some(1), T).hold(), None);
        for p in [Some(Provider::Api), Some(Provider::OpenCodeCli), None] {
            assert_eq!(Now { provider: p, ..known(windows(1.0, 1.0), Some(1), T) }.hold(), None);
        }
        let sonnet = json!({"rateLimitType": "seven_day_sonnet", "utilization": 1.0, "resetsAt": T + 50});
        assert_eq!(known(sonnet.clone(), Some(80), T).hold(), None);
        assert!(Now { model: "claude-sonnet-5".into(), ..known(sonnet, Some(80), T) }.hold().unwrap().why.contains("7-day limit (sonnet)"));
    }

    #[test]
    fn a_reached_limit_always_holds_until_its_reset_and_only_automatic_reviews() {
        let hit = json!({"status": "rejected", "rateLimitType": "five_hour", "resetsAt": T + 100});
        let k = known(hit.clone(), None, T);
        assert_eq!(k.hold(), Some(Hold { why: "The Claude subscription's 5-hour limit is reached.".into(), until: at(T + 100) }));
        assert!(k.waiting("queued", "auto").is_some());
        assert!(k.waiting("queued", "manual").is_none() && k.waiting("running", "auto").is_none());
        assert!(k.warning().unwrap().contains("still runs"));
        let after = known(hit, None, T + 100);
        assert_eq!((after.hold(), after.warning()), (None, None));
    }

    #[test]
    fn a_window_that_reset_shows_no_share_and_nothing_reported_is_said_so() {
        let j = known(windows(0.24, 0.34), None, T).json();
        assert_eq!((&j["reported"], &j["windows"][0]["label"], &j["windows"][0]["used_percent"]), (&json!(true), &json!("5-hour limit"), &json!(24)));
        let j = known(windows(0.24, 0.34), None, T + 200).json();
        assert_eq!((&j["windows"][0]["used_percent"], &j["windows"][0]["reset_since"], &j["windows"][1]["used_percent"]), (&Value::Null, &json!(true), &json!(34)));
        let none = Now { reading: None, ..known(json!(null), None, T) }.json();
        assert_eq!((&none["reported"], &none["windows"], &none["hold"]), (&json!(false), &json!([]), &Value::Null));
        let open = Now { provider: Some(Provider::OpenCodeCli), ..known(json!(null), None, T) }.json();
        assert!(open["note"].as_str().unwrap().contains("OpenCode does not report"));
        let warned = known(json!({"status": "allowed_warning", "rateLimitType": "five_hour", "resetsAt": T + 9}), None, T);
        assert!(warned.warning().unwrap().contains("nearly used up") && warned.hold().is_none());
    }
}
