//! `GET /api/events`: the event bus over a WebSocket, for any front end.
//! On connect a `hello` frame, then every event as one JSON text frame
//! (`{"kind","data","at"}`), a ping every 25 s, and a `resync` frame when
//! this listener fell behind and missed events. What the client sends is
//! ignored, apart from closing. The socket is closed (4401) as soon as the
//! sign-in it was opened with has ended. A plain GET without the upgrade is a 426 in
//! the API's error shape.

use crate::platform::log;
use super::access::Until;
use super::events::{Event, Events, Received};
use super::http::ApiError;
use axum::extract::ws::{rejection::WebSocketUpgradeRejection, CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Extension, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use std::time::Duration;

/// How often the server pings an open socket, so proxies keep it and a
/// dead client is noticed.
const PING_EVERY: Duration = Duration::from_secs(25);

/// The route, under `/api`.
pub fn router(events: Events) -> Router {
    Router::new().route("/events", get(upgrade)).with_state(events)
}

async fn upgrade(State(events): State<Events>, until: Option<Extension<Until>>, ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>) -> Response {
    match ws {
        Ok(ws) => {
            // Subscribed before the upgrade, so nothing published from the
            // answer on is missed.
            let sub = events.subscribe();
            ws.on_upgrade(move |socket| session(socket, sub, until.map(|Extension(u)| u))).into_response()
        }
        Err(e) => ApiError::new(StatusCode::UPGRADE_REQUIRED, format!("This is a WebSocket: connect with an upgrade request ({}).", e.body_text())).into_response(),
    }
}

async fn send(socket: &mut WebSocket, event: &Event) -> bool {
    socket.send(Message::Text(event.to_json().into())).await.is_ok()
}

/// One without a sign-in to end with (the guard always gives one) is closed
/// at once.
async fn signed_out(mut socket: WebSocket) {
    let _ = socket.send(Message::Close(Some(CloseFrame { code: SIGNED_OUT, reason: "signed out".into() }))).await;
}

/// The close code when the sign-in has ended (4000-4999 are an
/// application's own; 401 is HTTP's "sign in").
const SIGNED_OUT: u16 = 4401;

async fn session(mut socket: WebSocket, mut sub: super::events::Subscription, until: Option<Until>) {
    let Some(Until(ended)) = until else {
        log::error("live.refused", "a live connection was refused: the request did not pass the guard").write();
        return signed_out(socket).await;
    };
    let ended = ended();
    tokio::pin!(ended);
    let hello = Event::new("hello", serde_json::json!({ "server_time": chrono::Utc::now() }));
    if !send(&mut socket, &hello).await {
        return;
    }
    let mut ping = tokio::time::interval(PING_EVERY);
    ping.tick().await;
    loop {
        tokio::select! {
            // First, so nothing more is sent once the sign-in has ended.
            biased;
            _ = &mut ended => return signed_out(socket).await,
            received = sub.next() => {
                let sent = match received {
                    Received::Event(e) => send(&mut socket, &e).await,
                    Received::Resync => send(&mut socket, &Event::resync()).await,
                    Received::Closed => false,
                };
                if !sent {
                    break;
                }
            }
            _ = ping.tick() => {
                if socket.send(Message::Ping(Default::default())).await.is_err() {
                    break;
                }
            }
            incoming = socket.recv() => match incoming {
                None | Some(Err(_)) | Some(Ok(Message::Close(_))) => break,
                Some(Ok(_)) => {}
            },
        }
    }
    let _ = socket.send(Message::Close(None)).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message as WsMessage;

    async fn text(ws: &mut (impl StreamExt<Item = Result<WsMessage, tokio_tungstenite::tungstenite::Error>> + Unpin)) -> serde_json::Value {
        loop {
            match tokio::time::timeout(Duration::from_secs(5), ws.next()).await.expect("a frame in time").expect("open").expect("no error") {
                WsMessage::Text(t) => return serde_json::from_str(t.as_str()).unwrap(),
                _ => continue,
            }
        }
    }

    type Client = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

    async fn connect(app: Router) -> Client {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, Router::new().nest("/api", app)).await.unwrap() });
        tokio_tungstenite::connect_async(format!("ws://{addr}/api/events")).await.unwrap().0
    }

    async fn is_signed_out(ws: &mut Client) {
        let frame = tokio::time::timeout(Duration::from_secs(5), ws.next()).await.expect("closed in time");
        assert!(matches!(&frame, Some(Ok(WsMessage::Close(Some(f)))) if u16::from(f.code) == SIGNED_OUT), "{frame:?}");
        assert!(!matches!(ws.next().await, Some(Ok(_))), "something came after the close");
    }

    #[tokio::test]
    async fn when_the_sign_in_ends_it_is_closed_and_hears_nothing_more() {
        let (events, over) = (Events::new(), std::sync::Arc::new(tokio::sync::Notify::new()));
        let (bus, ends) = (events.clone(), over.clone());
        // The sign-in ends in the same moment as something is published.
        let until = Until(std::sync::Arc::new(move || {
            let (bus, ends) = (bus.clone(), ends.clone());
            Box::pin(async move {
                ends.notified().await;
                bus.publish("review.started", serde_json::json!({"id": "after"}));
            })
        }));
        let mut ws = connect(router(events.clone()).layer(Extension(until))).await;
        assert_eq!(text(&mut ws).await["kind"], "hello");
        events.publish("review.started", serde_json::json!({"id": "before"}));
        assert_eq!(text(&mut ws).await["data"]["id"], "before");
        over.notify_one();
        is_signed_out(&mut ws).await;
    }

    #[tokio::test]
    async fn one_that_did_not_pass_the_guard_is_closed_before_it_hears_anything() {
        let events = Events::new();
        is_signed_out(&mut connect(router(events)).await).await;
    }

    #[tokio::test]
    async fn a_client_gets_hello_then_what_is_published() {
        let events = Events::new();
        let stays = Until(std::sync::Arc::new(|| Box::pin(std::future::pending())));
        let mut ws = connect(router(events.clone()).layer(Extension(stays))).await;
        let hello = text(&mut ws).await;
        assert_eq!(hello["kind"], "hello");
        assert!(hello["data"]["server_time"].is_string());
        events.publish("review.started", serde_json::json!({"id": "abc"}));
        let e = text(&mut ws).await;
        assert_eq!((e["kind"].as_str(), e["data"]["id"].as_str()), (Some("review.started"), Some("abc")));
        // What the client says is ignored; closing ends the session.
        ws.send(WsMessage::Text("hi".into())).await.unwrap();
        ws.close(None).await.unwrap();
    }
}
