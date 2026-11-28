//! Session-scoped notifications. They are hints; clients refetch canonical state.
use crate::{
    state::NodeState,
    surface::{StreamFirstFrameAuth, authenticate_stream},
};
use axum::extract::{
    Extension, Path, State,
    ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade},
};
use axum::response::Response;
use pharos_api::ClientEvent;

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
                        ClientEvent::TurnCompleted { turn } => turn.session_id == session_id,
                        _ => false,
                    };
                    if matches {
                        let Ok(text) = serde_json::to_string(&event) else { continue };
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
