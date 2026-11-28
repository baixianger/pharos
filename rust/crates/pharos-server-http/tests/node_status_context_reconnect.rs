//! End-to-end status + context feed across a Node stream "reconnect"
//! (Hello again after a dropped session), using the in-process hub.

#![cfg(feature = "server-identity")]

use pharos_protocol::node_stream::{
    NODE_STREAM_PROTOCOL_VERSION, NodeCapability, NodeCapabilityPolicySummary,
    NodeStreamClientFrame,
};
use pharos_server::nodes::NodeBinding;
use pharos_server_http::node_stream::NodeStreamHub;

#[test]
fn status_and_context_survive_stream_reconnect() {
    let hub = NodeStreamHub::new();
    let binding = NodeBinding {
        tenant: "t1".into(),
        principal: "p1".into(),
        node_id: "ed25519:node1".into(),
        local_node_id: "local-1".into(),
        membership_id: "m1".into(),
    };
    let summary = NodeCapabilityPolicySummary {
        authorized_roots: vec!["/work".into()],
        enabled_capabilities: vec![NodeCapability::SessionChat],
        enabled_agents: vec!["codex".into()],
        updated_at_ms: 1,
    };

    assert!(hub.apply_client_frame(
        &binding,
        NodeStreamClientFrame::Hello {
            protocol_version: NODE_STREAM_PROTOCOL_VERSION,
            node_id: binding.node_id.clone(),
            policy_summary: summary.clone(),
        }
    ));
    let t0 = 1_700_000_000_000i64;
    assert!(hub.apply_client_frame(
        &binding,
        NodeStreamClientFrame::AgentStatus {
            pharos_session_id: "sess-a".into(),
            state: "working".into(),
            observed_at_ms: t0,
            context_used_tokens: Some(50_000),
            context_window_tokens: Some(200_000),
            context_percent: None,
        }
    ));
    let before = hub
        .get_agent_status("t1", &binding.node_id, "sess-a")
        .expect("status");
    assert_eq!(before["state"], "working");
    assert_eq!(before["contextPercent"], 25);

    // Drop + reconnect: new Hello, then refreshed status/context.
    assert!(hub.apply_client_frame(
        &binding,
        NodeStreamClientFrame::Hello {
            protocol_version: NODE_STREAM_PROTOCOL_VERSION,
            node_id: binding.node_id.clone(),
            policy_summary: summary,
        }
    ));
    let t1 = t0 + 5_000;
    assert!(hub.apply_client_frame(
        &binding,
        NodeStreamClientFrame::AgentStatus {
            pharos_session_id: "sess-a".into(),
            state: "idle".into(),
            observed_at_ms: t1,
            context_used_tokens: Some(60_000),
            context_window_tokens: Some(200_000),
            context_percent: Some(30),
        }
    ));
    let after = hub
        .get_agent_status("t1", &binding.node_id, "sess-a")
        .expect("status after reconnect");
    assert_eq!(after["state"], "idle");
    assert_eq!(after["contextPercent"], 30);
    assert_eq!(after["contextUsedTokens"], 60_000);
    assert_eq!(after["observedAtMs"], t1);
    let caps = hub.capabilities("t1", &binding.node_id);
    assert_eq!(caps["online"], true);
}
