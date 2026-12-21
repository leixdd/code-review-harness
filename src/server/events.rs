//! The in-process event bus: what the background jobs are doing, as small
//! notifications any number of listeners may hear (the WebSocket at
//! `GET /api/events` forwards them to the page). Layer 4, below the
//! modules: a module publishes to the `Events` it is handed and knows no
//! listener; this file knows no module.
//!
//! An event is a notification, never the thing itself: a kind
//! (`review.finished`) and a small payload (ids, counts, a stage), never a
//! review, a finding, a diff, guidelines or a token. A listener that wants
//! more asks the API.
//!
//! In-process: one server process per database, as today. Several
//! processes would need Postgres LISTEN/NOTIFY behind the same `publish`
//! (backlog B-25).

use chrono::{DateTime, Utc};
use serde::Serialize;
use tokio::sync::broadcast;

/// Events kept for a slow listener before it misses some (and is told to
/// resync).
pub const CAPACITY: usize = 1024;

/// One notification.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Event {
    pub kind: String,
    pub data: serde_json::Value,
    pub at: DateTime<Utc>,
}

impl Event {
    pub fn new(kind: impl Into<String>, data: serde_json::Value) -> Event {
        Event { kind: kind.into(), data, at: Utc::now() }
    }

    /// The frame sent when a listener fell behind and missed events: it
    /// should refetch what it shows instead of trusting a gap.
    pub fn resync() -> Event {
        Event::new("resync", serde_json::Value::Null)
    }

    /// As one JSON text: `{"kind","data","at"}`.
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| r#"{"kind":"resync","data":null}"#.to_string())
    }
}

/// A cheap-to-clone handle on the bus.
#[derive(Debug, Clone)]
pub struct Events {
    tx: broadcast::Sender<Event>,
}

impl Default for Events {
    fn default() -> Self {
        Events::new()
    }
}

impl Events {
    pub fn new() -> Events {
        Events::with_capacity(CAPACITY)
    }

    pub fn with_capacity(capacity: usize) -> Events {
        Events { tx: broadcast::channel(capacity.max(1)).0 }
    }

    /// Sends a notification to whoever listens now. Never blocks and never
    /// fails: with no listener the event is simply dropped.
    pub fn publish(&self, kind: &str, data: serde_json::Value) {
        let _ = self.tx.send(Event::new(kind, data));
    }

    /// A new listener; it hears what is published from now on.
    pub fn subscribe(&self) -> Subscription {
        Subscription(self.tx.subscribe())
    }
}

/// What a listener gets next.
#[derive(Debug, PartialEq)]
pub enum Received {
    Event(Event),
    /// It fell behind and missed events: refetch, do not trust the gap.
    Resync,
    /// The bus is gone (the server is stopping).
    Closed,
}

/// One listener.
#[derive(Debug)]
pub struct Subscription(broadcast::Receiver<Event>);

impl Subscription {
    pub async fn next(&mut self) -> Received {
        match self.0.recv().await {
            Ok(e) => Received::Event(e),
            Err(broadcast::error::RecvError::Lagged(_)) => Received::Resync,
            Err(broadcast::error::RecvError::Closed) => Received::Closed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn publishing_with_no_listener_is_fine() {
        let events = Events::new();
        events.publish("review.started", json!({"id": "x"}));
        events.clone().publish("queue.changed", json!({}));
    }

    #[tokio::test]
    async fn every_listener_hears_every_event_in_order() {
        let events = Events::new();
        let (mut a, mut b) = (events.subscribe(), events.subscribe());
        events.publish("one", json!({"n": 1}));
        events.publish("two", json!({"n": 2}));
        for s in [&mut a, &mut b] {
            let Received::Event(e) = s.next().await else { panic!() };
            assert_eq!((e.kind.as_str(), e.data.clone()), ("one", json!({"n": 1})));
            let Received::Event(e) = s.next().await else { panic!() };
            assert_eq!(e.kind, "two");
        }
    }

    #[tokio::test]
    async fn a_listener_that_falls_behind_is_told_to_resync_then_goes_on() {
        let events = Events::with_capacity(2);
        let mut s = events.subscribe();
        for n in 0..5 {
            events.publish("tick", json!({"n": n}));
        }
        assert_eq!(s.next().await, Received::Resync);
        let Received::Event(e) = s.next().await else { panic!() };
        assert_eq!(e.data, json!({"n": 3}));
        drop(events);
        let Received::Event(_) = s.next().await else { panic!() };
        assert_eq!(s.next().await, Received::Closed);
    }

    #[test]
    fn a_frame_has_kind_data_and_time() {
        let v: serde_json::Value = serde_json::from_str(&Event::new("review.stage", json!({"id": "x", "stage": "reviewing"})).to_json()).unwrap();
        assert_eq!(v["kind"], "review.stage");
        assert_eq!(v["data"]["stage"], "reviewing");
        assert!(v["at"].as_str().is_some_and(|t| t.contains('T')));
        assert_eq!(serde_json::from_str::<serde_json::Value>(&Event::resync().to_json()).unwrap()["kind"], "resync");
    }
}
