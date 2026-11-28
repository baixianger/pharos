//! External chat bridge connector contract (ADR-0020).
//!
//! Slack skeleton + WeChat ClawBot 1:1 design stub. **No live tokens.**
//! External HITL approve/reject and Personal-tier availability remain owner-gated
//! (see docs/handoff.md NEEDS OWNER).

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BridgePlatform {
    Slack,
    Discord,
    Feishu,
    DingTalk,
    Wecom,
    Telegram,
    Teams,
    /// Not a group bridge — admin↔Super Agent 1:1 control plane only.
    WechatClawbot,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeConnection {
    pub id: String,
    pub tenant_id: String,
    pub channel_id: String,
    pub platform: BridgePlatform,
    pub external_chat_id: String,
    pub enabled: bool,
    /// Opaque credential reference — never the secret itself.
    pub credential_ref: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalMember {
    pub id: String,
    pub channel_id: String,
    pub platform: BridgePlatform,
    pub external_user_id: String,
    pub display_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NormalizedInbound {
    pub connection_id: String,
    pub external_event_id: String,
    pub external_thread_id: Option<String>,
    pub external_user_id: String,
    pub text: String,
    pub received_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutboundBotMessage {
    pub connection_id: String,
    pub external_thread_id: Option<String>,
    pub text: String,
}

/// Connector trait: one platform, many mapped chats.
pub trait BridgeConnector: Send {
    fn platform(&self) -> BridgePlatform;
    fn verify_inbound(&self, headers: &HashMap<String, String>, body: &[u8]) -> Result<(), String>;
    fn normalize_inbound(&self, body: &[u8]) -> Result<NormalizedInbound, String>;
    fn render_outbound(&self, message: &OutboundBotMessage) -> Result<Value, String>;
}

#[derive(Default)]
struct BridgeState {
    connections: HashMap<String, BridgeConnection>,
    _members: HashMap<String, ExternalMember>,
    /// Dedup keys: connection_id + external_event_id
    seen_events: HashSet<String>,
    /// Delivered Pharos message ids for tests
    delivered: Vec<NormalizedInbound>,
    outbound_log: Vec<Value>,
    seq: u64,
}

#[derive(Clone, Default)]
pub struct MemoryBridgeHub {
    inner: Arc<Mutex<BridgeState>>,
}

impl MemoryBridgeHub {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn upsert_connection(&self, mut conn: BridgeConnection) -> BridgeConnection {
        let mut state = self.inner.lock().expect("bridge");
        if conn.id.is_empty() {
            state.seq = state.seq.saturating_add(1);
            conn.id = format!("br-{}", state.seq);
        }
        // Never store raw secrets — only refs.
        if conn.credential_ref.contains("xoxb-") || conn.credential_ref.contains("secret=") {
            conn.credential_ref = "secret:rejected-live-token".into();
        }
        state.connections.insert(conn.id.clone(), conn.clone());
        conn
    }

    pub fn ingest(
        &self,
        connector: &dyn BridgeConnector,
        headers: &HashMap<String, String>,
        body: &[u8],
    ) -> Result<Option<NormalizedInbound>, String> {
        connector.verify_inbound(headers, body)?;
        let inbound = connector.normalize_inbound(body)?;
        let mut state = self.inner.lock().expect("bridge");
        let key = format!("{}:{}", inbound.connection_id, inbound.external_event_id);
        if !state.seen_events.insert(key) {
            return Ok(None);
        }
        state.delivered.push(inbound.clone());
        Ok(Some(inbound))
    }

    pub fn send_outbound(
        &self,
        connector: &dyn BridgeConnector,
        message: OutboundBotMessage,
    ) -> Result<Value, String> {
        let payload = connector.render_outbound(&message)?;
        let mut state = self.inner.lock().expect("bridge");
        state.outbound_log.push(payload.clone());
        Ok(payload)
    }

    pub fn delivered(&self) -> Vec<NormalizedInbound> {
        self.inner.lock().expect("bridge").delivered.clone()
    }

    pub fn outbound_log(&self) -> Vec<Value> {
        self.inner.lock().expect("bridge").outbound_log.clone()
    }
}

/// Slack Events API skeleton — signature check stubbed for fixtures (no live tokens).
pub struct SlackConnector {
    pub connection_id: String,
    pub signing_secret_ref: String,
}

impl BridgeConnector for SlackConnector {
    fn platform(&self) -> BridgePlatform {
        BridgePlatform::Slack
    }

    fn verify_inbound(&self, headers: &HashMap<String, String>, _body: &[u8]) -> Result<(), String> {
        if headers.get("x-slack-signature").map(|s| s.as_str()) != Some("v0=fixture") {
            return Err("slack signature rejected".into());
        }
        if self.signing_secret_ref.is_empty() {
            return Err("missing signing secret ref".into());
        }
        Ok(())
    }

    fn normalize_inbound(&self, body: &[u8]) -> Result<NormalizedInbound, String> {
        let value: Value =
            serde_json::from_slice(body).map_err(|e| format!("slack json: {e}"))?;
        if value.get("type").and_then(|v| v.as_str()) == Some("url_verification") {
            return Err("url_verification handled separately".into());
        }
        let event = value
            .get("event")
            .ok_or("missing event")?;
        let text = event
            .get("text")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_owned();
        let user = event
            .get("user")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown")
            .to_owned();
        let event_id = value
            .get("event_id")
            .and_then(|v| v.as_str())
            .unwrap_or("evt")
            .to_owned();
        let thread = event
            .get("thread_ts")
            .and_then(|v| v.as_str())
            .map(str::to_owned);
        Ok(NormalizedInbound {
            connection_id: self.connection_id.clone(),
            external_event_id: event_id,
            external_thread_id: thread,
            external_user_id: user,
            text,
            received_at_ms: now_ms(),
        })
    }

    fn render_outbound(&self, message: &OutboundBotMessage) -> Result<Value, String> {
        Ok(json!({
            "method": "chat.postMessage",
            "channel": "mapped-from-connection",
            "thread_ts": message.external_thread_id,
            "text": message.text,
            "credentialRef": self.signing_secret_ref,
        }))
    }
}

/// WeChat ClawBot 1:1 control-plane stub (not a group bridge).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WechatClawbotBinding {
    pub tenant_id: String,
    pub channel_id: String,
    pub admin_principal_id: String,
    pub clawbot_account_ref: String,
    pub super_agent_id: String,
}

pub struct WechatClawbotConnector {
    pub binding: WechatClawbotBinding,
}

impl BridgeConnector for WechatClawbotConnector {
    fn platform(&self) -> BridgePlatform {
        BridgePlatform::WechatClawbot
    }

    fn verify_inbound(&self, _headers: &HashMap<String, String>, _body: &[u8]) -> Result<(), String> {
        // Long-poll / QR bind path — verified against openclaw-weixin before live use.
        Ok(())
    }

    fn normalize_inbound(&self, body: &[u8]) -> Result<NormalizedInbound, String> {
        let value: Value =
            serde_json::from_slice(body).map_err(|e| format!("clawbot json: {e}"))?;
        let text = value
            .get("text")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_owned();
        let event_id = value
            .get("msgId")
            .and_then(|v| v.as_str())
            .unwrap_or("msg")
            .to_owned();
        Ok(NormalizedInbound {
            connection_id: format!("clawbot:{}", self.binding.channel_id),
            external_event_id: event_id,
            external_thread_id: None,
            external_user_id: self.binding.admin_principal_id.clone(),
            text,
            received_at_ms: now_ms(),
        })
    }

    fn render_outbound(&self, message: &OutboundBotMessage) -> Result<Value, String> {
        Ok(json!({
            "surface": "wechat_clawbot_1to1",
            "accountRef": self.binding.clawbot_account_ref,
            "superAgentId": self.binding.super_agent_id,
            "text": message.text,
            "notGroupBridge": true,
        }))
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slack_skeleton_dedups_and_renders_outbound_without_raw_token() {
        let hub = MemoryBridgeHub::new();
        let conn = hub.upsert_connection(BridgeConnection {
            id: String::new(),
            tenant_id: "t1".into(),
            channel_id: "c1".into(),
            platform: BridgePlatform::Slack,
            external_chat_id: "C123".into(),
            enabled: true,
            credential_ref: "secret:slack-bot-1".into(),
        });
        let connector = SlackConnector {
            connection_id: conn.id.clone(),
            signing_secret_ref: "secret:slack-signing-1".into(),
        };
        let mut headers = HashMap::new();
        headers.insert("x-slack-signature".into(), "v0=fixture".into());
        let body = json!({
            "event_id":"Ev1",
            "event":{"type":"message","user":"U1","text":"hello","thread_ts":"1.2"}
        })
        .to_string();
        let first = hub
            .ingest(&connector, &headers, body.as_bytes())
            .unwrap()
            .expect("first");
        assert_eq!(first.text, "hello");
        assert!(hub
            .ingest(&connector, &headers, body.as_bytes())
            .unwrap()
            .is_none());
        let out = hub
            .send_outbound(
                &connector,
                OutboundBotMessage {
                    connection_id: conn.id,
                    external_thread_id: Some("1.2".into()),
                    text: "reply".into(),
                },
            )
            .unwrap();
        assert_eq!(out["method"], "chat.postMessage");
        assert!(!out.to_string().contains("xoxb-"));
    }

    #[test]
    fn wechat_clawbot_is_not_group_bridge() {
        let connector = WechatClawbotConnector {
            binding: WechatClawbotBinding {
                tenant_id: "t1".into(),
                channel_id: "c1".into(),
                admin_principal_id: "admin-1".into(),
                clawbot_account_ref: "claw:acct-1".into(),
                super_agent_id: "sa-1".into(),
            },
        };
        assert_eq!(connector.platform(), BridgePlatform::WechatClawbot);
        let hub = MemoryBridgeHub::new();
        let body = json!({"msgId":"m1","text":"status?"}).to_string();
        let inbound = hub
            .ingest(&connector, &HashMap::new(), body.as_bytes())
            .unwrap()
            .unwrap();
        assert!(inbound.external_thread_id.is_none());
        let out = hub
            .send_outbound(
                &connector,
                OutboundBotMessage {
                    connection_id: inbound.connection_id,
                    external_thread_id: None,
                    text: "running".into(),
                },
            )
            .unwrap();
        assert_eq!(out["notGroupBridge"], true);
        assert_eq!(out["surface"], "wechat_clawbot_1to1");
    }
}
