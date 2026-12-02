use futures_util::{SinkExt, StreamExt};
use pharos_protocol::node_stream::{
    CommandAction, NODE_STREAM_PROTOCOL_VERSION, NodeCapabilityPolicySummary, NodeOperationKind,
    NodeStreamClientFrame, NodeStreamServerFrame,
};
use serde_json::{Value, json};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream,
    tungstenite::{Message, client::IntoClientRequest},
};

type Socket = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

pub struct NodeCommands {
    socket: Socket,
    next_id: u64,
}
impl NodeCommands {
    pub async fn connect(base: &str, tenant: &str, node: &str, token: &str) -> Self {
        let url = format!(
            "{}/api/v1/tenants/{tenant}/nodes/me/stream",
            base.replacen("http://", "ws://", 1)
        );
        let mut req = url.into_client_request().unwrap();
        req.headers_mut()
            .insert("host", "pharos.constpi.com".parse().unwrap());
        req.headers_mut()
            .insert("authorization", format!("Bearer {token}").parse().unwrap());
        let (socket, _) = tokio_tungstenite::connect_async(req).await.unwrap();
        let mut client = Self { socket, next_id: 0 };
        assert!(matches!(
            client.next().await,
            NodeStreamServerFrame::Welcome { .. }
        ));
        client
            .send(NodeStreamClientFrame::Hello {
                protocol_version: NODE_STREAM_PROTOCOL_VERSION,
                node_id: node.into(),
                policy_summary: NodeCapabilityPolicySummary {
                    authorized_roots: vec![],
                    enabled_capabilities: vec![],
                    enabled_agents: vec![],
                    updated_at_ms: 1,
                },
            })
            .await;
        client
            .send(NodeStreamClientFrame::CommandReady {
                grant_id: "g".into(),
            })
            .await;
        client
    }
    async fn send(&mut self, frame: NodeStreamClientFrame) {
        self.socket
            .send(Message::Text(serde_json::to_string(&frame).unwrap().into()))
            .await
            .unwrap();
    }
    async fn next(&mut self) -> NodeStreamServerFrame {
        loop {
            let message =
                tokio::time::timeout(std::time::Duration::from_secs(10), self.socket.next())
                    .await
                    .expect("Node stream timeout")
                    .expect("Node stream ended")
                    .expect("Node stream error");
            match message {
                Message::Text(text) => {
                    let frame: NodeStreamServerFrame = serde_json::from_str(&text).unwrap();
                    if let NodeStreamServerFrame::Ping { ts } = frame {
                        self.send(NodeStreamClientFrame::Pong { ts }).await;
                        continue;
                    }
                    return frame;
                }
                Message::Ping(data) => self.socket.send(Message::Pong(data)).await.unwrap(),
                Message::Close(frame) => panic!("Node stream closed: {frame:?}"),
                _ => continue,
            }
        }
    }
    pub async fn command(&mut self) -> Value {
        loop {
            if let NodeStreamServerFrame::Dispatch {
                kind: NodeOperationKind::SessionSend,
                payload,
                ..
            } = self.next().await
            {
                return payload;
            }
        }
    }
    pub async fn request(
        &mut self,
        operation: &str,
        action: CommandAction,
        body: Value,
    ) -> Option<Value> {
        self.next_id += 1;
        let request_id = format!("test-request-{}", self.next_id);
        let frame = if action == CommandAction::Receipt {
            NodeStreamClientFrame::OperationReceipt {
                operation_id: operation.into(),
                ok: true,
                result: Some(json!({"requestId":request_id,"commandReceipt":body})),
                error_code: None,
                error_message: None,
            }
        } else {
            NodeStreamClientFrame::CommandRequest {
                request_id: request_id.clone(),
                operation_id: operation.into(),
                action,
                body,
            }
        };
        self.send(frame).await;
        loop {
            if let NodeStreamServerFrame::CommandResult {
                request_id: id,
                result,
            } = self.next().await
            {
                if id == request_id {
                    return result;
                }
            }
        }
    }
}
