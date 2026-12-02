//! The WebSocket boundary: authentication, subscription ownership, and the
//! pump between one socket and the session actors.
//!
//! A browser cannot put the bearer token on a WebSocket upgrade, so the first
//! frame is `hello { token }`. From then on the socket's current draft decides
//! where its protocol messages go; closing it unsubscribes that one subscriber
//! and leaves the other tabs alone.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use axum::extract::ws::{Message, WebSocket};
use axum::extract::{State, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse as _, Response};
use chrono::Utc;
use futures::{SinkExt, StreamExt};
use tokio::sync::mpsc;

use crate::Server;
use crate::actor::{Hub, Subscriber};
use crate::auth;
use crate::proto::{self, ClientMessage, ServerMessage};

/// Identifies one socket subscriber to the actors that receive it.
static NEXT_SUBSCRIBER: AtomicU64 = AtomicU64::new(1);

pub async fn handle(
    State(server): State<Arc<Server>>,
    upgrade: WebSocketUpgrade,
    headers: HeaderMap,
) -> Response {
    let origin = headers
        .get(axum::http::header::ORIGIN)
        .and_then(|value| value.to_str().ok());
    let host = server.config.bind().ip().to_string();
    if !auth::allowed_origin(origin, &host, server.config.listens_on_all_interfaces()) {
        return (
            StatusCode::FORBIDDEN,
            [("content-type", "text/plain; charset=utf-8")],
            "the upgrade's origin is not allowed",
        )
            .into_response();
    }

    upgrade.on_upgrade(move |socket| serve(socket, server))
}

async fn serve(socket: WebSocket, server: Arc<Server>) {
    let (mut sink, mut stream) = socket.split();
    let (out_tx, mut out_rx) = mpsc::unbounded_channel();
    let id = NEXT_SUBSCRIBER.fetch_add(1, Ordering::Relaxed);
    let mut draft: Option<String> = None;
    let mut authenticated = false;

    loop {
        tokio::select! {
            biased;

            Some(message) = out_rx.recv() => {
                if send(&mut sink, message).await.is_err() {
                    break;
                }
            }
            message = stream.next() => {
                let Some(message) = message else { break };
                let Ok(message) = message else { break };
                let message = match message {
                    Message::Text(text) => text,
                    Message::Close(_) => break,
                    Message::Binary(_) | Message::Ping(_) | Message::Pong(_) => continue,
                };

                let message = match serde_json::from_str(&message) {
                    Ok(message) => message,
                    Err(err) => {
                        reject(&mut sink, &format!("the frame was not a client message: {err}")).await;
                        break;
                    }
                };

                if !authenticated {
                    match message {
                        ClientMessage::Hello { token }
                            if token == server.auth.token() =>
                        {
                            authenticated = true;
                            let _ = out_tx.send(proto::welcome(
                                env!("CARGO_PKG_VERSION"),
                                Utc::now(),
                            ));
                        }
                        _ => {
                            reject(&mut sink, "hello with the server token must be the first message").await;
                            break;
                        }
                    }
                    continue;
                }

                route(message, &server.hub, id, &mut draft, out_tx.clone()).await;
            }
        }
    }

    if let Some(draft) = draft {
        server.hub.unsubscribe(&draft, id).ok();
    }
}

async fn route(
    message: ClientMessage,
    hub: &Hub,
    subscriber: u64,
    draft: &mut Option<String>,
    out: mpsc::UnboundedSender<ServerMessage>,
) {
    match message {
        ClientMessage::Hello { .. } => {}
        ClientMessage::Subscribe { draft_id } => {
            if draft.as_ref() == Some(&draft_id) {
                return;
            }
            if let Some(old) = draft.take() {
                hub.unsubscribe(&old, subscriber).ok();
            }
            let subscriber = Subscriber {
                id: subscriber,
                sender: out.clone(),
            };
            match hub.subscribe(&draft_id, subscriber) {
                Ok(()) => {
                    *draft = Some(draft_id);
                }
                Err(err) => {
                    out.send(ServerMessage::Error {
                        message: format!("{err:#}"),
                    })
                    .ok();
                }
            }
        }
        ClientMessage::Unsubscribe => {
            if let Some(old) = draft.take() {
                hub.unsubscribe(&old, subscriber).ok();
            }
        }
        ClientMessage::Ping => {
            out.send(ServerMessage::Pong).ok();
        }
        message => {
            let Some(draft) = draft.as_ref() else {
                out.send(ServerMessage::Error {
                    message: "subscribe to a draft before sending it messages".into(),
                })
                .ok();
                return;
            };
            hub.forward(draft, subscriber, message).ok();
        }
    }
}

async fn send(
    sink: &mut futures::stream::SplitSink<WebSocket, Message>,
    message: ServerMessage,
) -> Result<(), axum::Error> {
    let text = serde_json::to_string(&message).expect("server protocol messages serialize");
    sink.send(Message::Text(text.into())).await
}

async fn reject(sink: &mut futures::stream::SplitSink<WebSocket, Message>, message: &str) {
    send(
        sink,
        ServerMessage::Error {
            message: message.to_owned(),
        },
    )
    .await
    .ok();
    sink.close().await.ok();
}
