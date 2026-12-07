//! Session-scoped notifications. They are hints; clients refetch canonical state.
use crate::{
    state::NodeState,
    surface::{authenticate_stream, StreamFirstFrameAuth},
};
use axum::extract::{
    ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade},
    Extension, Path, State,
};
use axum::response::Response;
use pharos_api::ClientEvent;

// The owner connector accepts at most this much per event.
const MAX_EVENT: usize = 64 * 1024;

pub async fn session_events_ws(
    ws: WebSocketUpgrade,
    State(state): State<NodeState>,
    Path(session_id): Path<String>,
    auth: Option<Extension<StreamFirstFrameAuth>>,
) -> Response {
    let ws = if auth.is_some() {
        ws.max_message_size(512)
    } else {
        ws
    };
    ws.on_upgrade(move |mut socket| async move {
        if !authenticate_stream(&mut socket, auth.map(|Extension(auth)| auth)).await {
            let _ = socket
                .send(Message::Close(Some(CloseFrame {
                    code: 1008,
                    reason: "authentication failed".into(),
                })))
                .await;
            return;
        }
        run(socket, state, session_id).await;
    })
}

async fn resync(socket: &mut WebSocket, session_id: &str) -> bool {
    socket
        .send(Message::Text(
            serde_json::json!({
                "eventType":"sessionResyncRequired", "sessionId":session_id
            })
            .to_string()
            .into(),
        ))
        .await
        .is_ok()
}

async fn run(mut socket: WebSocket, state: NodeState, session_id: String) {
    let mut subscriber = state.events.subscribe();
    if !resync(&mut socket, &session_id).await {
        return;
    }
    loop {
        tokio::select! {
            incoming = socket.recv() => match incoming {
                None | Some(Err(_)) | Some(Ok(Message::Close(_))) => break,
                _ => {}
            },
            received = subscriber.recv() => match received {
                Ok(event) => {
                    let matches = match &event {
                        ClientEvent::SessionUpdated { session } => session.session_id == session_id,
                        ClientEvent::TurnCompleted { turn } | ClientEvent::TurnUpdated { turn } => turn.session_id == session_id,
                        _ => false,
                    };
                    if matches {
                        let Ok(text) = serde_json::to_string(&event) else {
                            if !resync(&mut socket, &session_id).await { break }
                            continue;
                        };
                        if text.len() > MAX_EVENT {
                            if !resync(&mut socket, &session_id).await { break }
                            continue;
                        }
                        if socket.send(Message::Text(text.into())).await.is_err() { break }
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    if !resync(&mut socket, &session_id).await { break }
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        services::{EventBus, FakeSessionService, SqliteChatStore},
        state::AppState,
    };
    use futures_util::StreamExt;
    use pharos_api::{CanonicalTurn, TurnPart, TurnStatus};
    use std::{sync::Arc, time::Duration};

    fn turn(session: &str, text: &str) -> CanonicalTurn {
        CanonicalTurn {
            turn_id: "turn".into(),
            session_id: session.into(),
            turn_number: 1,
            status: TurnStatus::InProgress,
            created_at: "".into(),
            completed_at: None,
            assistant_text: vec![],
            parts: vec![TurnPart::Text { text: text.into() }],
        }
    }

    #[tokio::test]
    async fn owner_websocket_forwards_scoped_updates_and_resyncs_oversize() {
        let bus = EventBus::new(32);
        let sessions = Arc::new(FakeSessionService::new(bus.clone()));
        let state = AppState::new(
            Arc::new(SqliteChatStore::open_in_memory().unwrap()),
            sessions,
            bus.clone(),
        )
        .node_state();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, crate::node_router(state))
                .await
                .unwrap()
        });
        let (mut socket, _) =
            tokio_tungstenite::connect_async(format!("ws://{addr}/api/v1/sessions/a/events"))
                .await
                .unwrap();
        let first = socket.next().await.unwrap().unwrap().into_text().unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&first).unwrap()["eventType"],
            "sessionResyncRequired"
        );
        bus.publish(ClientEvent::TurnUpdated {
            turn: turn("other", "private-other"),
        });
        bus.publish(ClientEvent::TurnUpdated {
            turn: turn("a", "visible"),
        });
        bus.publish(ClientEvent::TurnCompleted {
            turn: turn("a", "final"),
        });
        for (kind, expected) in [("turnUpdated", "visible"), ("turnCompleted", "final")] {
            let frame = tokio::time::timeout(Duration::from_secs(3), socket.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap()
                .into_text()
                .unwrap();
            let value: serde_json::Value = serde_json::from_str(&frame).unwrap();
            assert_eq!(value["eventType"], kind);
            assert_eq!(value["turn"]["sessionId"], "a");
            assert_eq!(value["turn"]["parts"][0]["text"], expected);
        }
        bus.publish(ClientEvent::TurnUpdated {
            turn: turn("a", &"x".repeat(MAX_EVENT)),
        });
        let frame = tokio::time::timeout(Duration::from_secs(3), socket.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap()
            .into_text()
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&frame).unwrap()["eventType"],
            "sessionResyncRequired"
        );
        server.abort();
    }
}
