//! `GET /api/events`: the event bus over a WebSocket, for any front end.
//! On connect a `hello` frame, then every event as one JSON text frame
//! (`{"kind","data","at"}`), a ping every 25 s, and a `resync` frame when
//! this listener fell behind and missed events. What the client sends is
//! ignored, apart from closing. A plain GET without the upgrade is a 426 in
//! the API's error shape.

use super::events::{Event, Events, Received};
use super::http::ApiError;
use axum::extract::ws::{rejection::WebSocketUpgradeRejection, Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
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

async fn upgrade(State(events): State<Events>, ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>) -> Response {
    match ws {
        Ok(ws) => {
            // Subscribed before the upgrade, so nothing published from the
            // answer on is missed.
            let sub = events.subscribe();
            ws.on_upgrade(move |socket| session(socket, sub)).into_response()
        }
        Err(e) => ApiError::new(StatusCode::UPGRADE_REQUIRED, format!("This is a WebSocket: connect with an upgrade request ({}).", e.body_text())).into_response(),
    }
}

async fn send(socket: &mut WebSocket, event: &Event) -> bool {
    socket.send(Message::Text(event.to_json().into())).await.is_ok()
}

async fn session(mut socket: WebSocket, mut sub: super::events::Subscription) {
    let hello = Event::new("hello", serde_json::json!({ "server_time": chrono::Utc::now() }));
    if !send(&mut socket, &hello).await {
        return;
    }
    let mut ping = tokio::time::interval(PING_EVERY);
    ping.tick().await;
    loop {
        tokio::select! {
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

    #[tokio::test]
    async fn a_client_gets_hello_then_what_is_published() {
        let events = Events::new();
        let app = Router::new().nest("/api", router(events.clone()));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/api/events")).await.unwrap();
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
