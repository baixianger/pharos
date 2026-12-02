#![cfg(feature = "superagent")]
use pharos_server::{
    TenantCatalog, TenantId,
    superagent::{
        BusinessPort, Call, Coordinator, DirectConsent, DirectOwner, ModelPort, Scope, ToolOutcome,
        Turn, rig_adapter,
    },
    superagent_surface::Effect,
};
use rig_core::completion::message::{AssistantContent, AssistantMessage};

struct Model {
    tool: bool,
}
impl ModelPort for Model {
    fn turn(&mut self, _: &Scope, _: &[String]) -> Result<Turn, String> {
        let content = if self.tool {
            vec![AssistantContent::tool_call(
                "effect-call",
                "create_task".try_into().unwrap(),
                serde_json::json!({"threadId":"thread","objective":"test"}),
            )]
        } else {
            vec![AssistantContent::text(
                "Dispatched successfully. operation=invented-id",
            )]
        };
        rig_adapter::completed_turn(AssistantMessage::new(content))
    }
}
struct Port {
    count: usize,
}
impl BusinessPort for Port {
    fn execute(&mut self, _: &Scope, _: &str, _: &Call) -> ToolOutcome {
        self.count += 1;
        ToolOutcome::Complete(serde_json::json!({"ok":false,"error":"task rejected"}).to_string())
    }
}
#[test]
fn effects_come_from_receipts_not_success_text_and_survive_reopen() {
    let tmp = tempfile::tempdir().unwrap();
    let catalog = TenantCatalog::initialize(tmp.path().join("catalog")).unwrap();
    let runtime = catalog
        .bootstrap(&TenantId::parse("tenant-a").unwrap())
        .unwrap();
    let scope = Scope {
        tenant: "tenant-a".into(),
        channel: "channel".into(),
        principal: "agent-owner".into(),
        member_instance: "agent-membership".into(),
        agent: "agent".into(),
        model_ref: "model\0revision".into(),
    };
    let owner = DirectOwner {
        principal: "alice".into(),
        member_instance: "membership".into(),
    };
    let consent = DirectConsent {
        channel_id: "channel".into(),
        actions: vec!["create_task".into()],
        thread_ids: vec!["thread".into()],
    };
    let mut coordinator = Coordinator::initialize(&runtime).unwrap();
    let first = coordinator
        .enqueue_direct(
            &scope,
            &owner,
            "text-only",
            "do work",
            4,
            4,
            60_000,
            &consent,
        )
        .unwrap();
    let lease = coordinator.acquire(&first.run_id).unwrap();
    coordinator
        .run_turn(&lease, &mut Model { tool: false })
        .unwrap();
    assert_eq!(coordinator.status(&first.run_id).unwrap(), "complete");
    assert!(
        coordinator
            .effect_records(&first.run_id)
            .unwrap()
            .is_empty()
    );
    let second = coordinator
        .enqueue_direct(
            &scope,
            &owner,
            "actual-tool",
            "do work",
            4,
            4,
            60_000,
            &consent,
        )
        .unwrap();
    let lease = coordinator.acquire(&second.run_id).unwrap();
    coordinator
        .run_turn(&lease, &mut Model { tool: true })
        .unwrap();
    let mut port = Port { count: 0 };
    assert!(coordinator.execute_next(&lease, &mut port).unwrap());
    assert_eq!(port.count, 1);
    coordinator
        .run_turn(&lease, &mut Model { tool: false })
        .unwrap();
    drop(coordinator);
    let coordinator = Coordinator::open(&runtime).unwrap();
    let rows = coordinator.effect_records(&second.run_id).unwrap();
    assert_eq!(rows.len(), 1);
    let (operation, tool, state, receipt) = rows.into_iter().next().unwrap();
    let effect = Effect::from_record(operation.clone(), tool, state, receipt).unwrap();
    assert!(!operation.is_empty());
    assert_ne!(operation, "invented-id");
    assert_eq!(effect.state, "complete");
    assert_eq!(effect.outcome, "rejected");
    assert!(effect.references.as_object().unwrap().is_empty());
}
#[test]
fn effect_projection_is_bounded_and_never_promotes_legacy_or_uncertain_receipts() {
    let receipt=serde_json::json!({"ok":true,"result":{"operationId":"task-op","threadId":"thread","revision":2,"body":"private text","token":"secret","arguments":{"command":"private"},"messageId":"bad\nref"}}).to_string();
    let effect = Effect::from_record(
        "tool-op".into(),
        "dispatch_task".into(),
        "complete".into(),
        Some(receipt.clone()),
    )
    .unwrap();
    assert_eq!(effect.outcome, "succeeded"); // Tool admission, not remote task completion.
    assert_eq!(
        effect.references,
        serde_json::json!({"operationId":"task-op","threadId":"thread","revision":2})
    );
    assert_eq!(
        Effect::from_record(
            "op".into(),
            "dispatch_task".into(),
            "unknown".into(),
            Some(receipt)
        )
        .unwrap()
        .outcome,
        "uncertain"
    );
    assert_eq!(
        Effect::from_record(
            "op".into(),
            "create_task".into(),
            "complete".into(),
            Some("done".into())
        )
        .unwrap()
        .outcome,
        "unclassified"
    );
    assert_eq!(
        Effect::from_record("op".into(), "create_task".into(), "waiting".into(), None)
            .unwrap()
            .outcome,
        "waiting"
    );
    assert!(
        Effect::from_record("op".into(), "create_task".into(), "invalid".into(), None).is_err()
    );
}
