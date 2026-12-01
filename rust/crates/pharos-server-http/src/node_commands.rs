//! Durable command business adapter for the existing authenticated Node stream.
use crate::connection_hub::MemoryConnectionHub;
use pharos_protocol::node_stream::{CommandAction, NodeOperationKind, NodeStreamServerFrame};
use pharos_server::{
    collaboration::{ChatActor, ChatActorKind, CollaborationStore, Command},
    nodes::NodeBinding,
};
use serde_json::{Value, json};

pub(super) fn owner(binding: &NodeBinding) -> ChatActor {
    ChatActor {
        kind: ChatActorKind::User,
        actor_id: binding.principal.clone(),
        owner_principal_id: binding.principal.clone(),
        membership_instance: binding.membership_id.clone(),
        session_ref: None,
    }
}

pub(super) fn command_json(c: Command) -> Value {
    json!({"operationId":c.operation_id,"attemptId":c.operation_id,"threadId":c.thread_id,"channelId":c.channel_id,"nodeId":c.node_id,"grantId":c.grant_id,"grantRevision":c.grant_revision,"sessionRef":c.session_ref,"projectRef":c.project_ref,"leaseEpoch":c.lease_epoch,"leaseExpiresAt":c.lease_expires,"operation":"session.send","objective":c.objective})
}

pub(super) fn deliver(
    store: &CollaborationStore,
    binding: &NodeBinding,
    grant: &str,
    connections: &MemoryConnectionHub,
    generation: u64,
) {
    let owner = owner(binding);
    // Reserve capacity before claiming a durable command. No database work or
    // potentially blocking send runs while the global connection lock is held.
    for _ in 0..32 {
        let permit = match connections.with_current_sender(&binding.tenant, &binding.node_id, generation, |sender| sender.clone().try_reserve_owned()) {
            Some(Ok(permit)) => permit,
            Some(Err(error)) => { eprintln!("Node command queue unavailable: {error}"); break; }
            None => break,
        };
        let Ok(Some(command)) = store.claim_stream(&binding.node_id, &owner, grant) else { break; };
        let op = command.operation_id.clone();
        let frame = NodeStreamServerFrame::Dispatch { operation_id: op.clone(), idempotency_key: op, kind: NodeOperationKind::SessionSend, payload: command_json(command) };
        if connections.with_current(&binding.tenant, &binding.node_id, generation, || { permit.send(frame); }).is_none() {
            // The claim is durable and will expire; never send it to a successor
            // without a fresh lease. This is visible and remains recoverable.
            eprintln!("Node disconnected after command claim; lease recovery required");
            break;
        }
    }
    if let Ok(operations) = store.pending_cancellations(&binding.node_id, &owner) {
        for op in operations {
            for frame in [
                NodeStreamServerFrame::Dispatch { operation_id: op.clone(), idempotency_key: op.clone(), kind: NodeOperationKind::SessionCancel, payload: json!({"operationId":op}) },
                NodeStreamServerFrame::Cancel { operation_id: op.clone() },
            ] {
                if !matches!(connections.with_current_sender(&binding.tenant, &binding.node_id, generation, |sender| sender.try_send(frame)), Some(Ok(()))) {
                    eprintln!("Node cancellation queue unavailable; retry on next wake");
                    return;
                }
            }
        }
    }
}

pub(super) fn request(
    store: &CollaborationStore,
    binding: &NodeBinding,
    op: &str,
    action: CommandAction,
    body: Value,
) -> Option<Value> {
    if body["attemptId"].as_str()? != op || serde_json::to_vec(&body).ok()?.len() > 16384 {
        return None;
    }
    let epoch = body["leaseEpoch"].as_i64()?;
    let owner = owner(binding);
    let node = &binding.node_id;
    match action {
        CommandAction::Receipt => {
            let _: pharos_api::hosted::CommandReceipt =
                serde_json::from_value(body.clone()).ok()?;
            let kind = body["kind"].as_str()?;
            let result = match &body["result"] {
                Value::Null => None,
                Value::String(s) => Some(s.as_str()),
                _ => return None,
            };
            let revision = body["cancelRevision"].as_i64();
            if (kind == "cancelled") != revision.is_some()
                || (kind == "cancelled" && result.is_some())
            {
                return None;
            }
            let expiry = if let Some(rev) = revision {
                store.cancelled_receipt(node, &owner, op, epoch, rev)
            } else {
                store.receipt(node, &owner, op, epoch, kind, result)
            }
            .ok()?;
            Some(json!({"ok":true,"leaseExpiresAt":expiry}))
        }
        CommandAction::CancelControl => {
            Some(json!({"cancelRevision":store.cancel_control(node, &owner, op, epoch).ok()?}))
        }
        CommandAction::CancelReport => {
            store
                .cancel_report(
                    node,
                    &owner,
                    op,
                    epoch,
                    body["cancelRevision"].as_i64()?,
                    body["status"].as_str()?,
                )
                .ok()?;
            Some(json!({"ok":true}))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pharos_server::{TenantCatalog, TenantId, collaboration::Grant};
    use std::{
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
        time::{SystemTime, UNIX_EPOCH},
    };
    struct Fixture {
        _dir: tempfile::TempDir,
        store: CollaborationStore,
        other: CollaborationStore,
        binding: NodeBinding,
        channel: String,
        thread: String,
    }
    impl Fixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let catalog = TenantCatalog::initialize(dir.path().join("server")).unwrap();
            let store = catalog
                .bootstrap(&TenantId::parse("one").unwrap())
                .unwrap()
                .initialize_collaboration()
                .unwrap();
            let other = catalog
                .bootstrap(&TenantId::parse("two").unwrap())
                .unwrap()
                .initialize_collaboration()
                .unwrap();
            let binding = NodeBinding {
                tenant: "one".into(),
                node_id: "node".into(),
                principal: "user".into(),
                membership_id: "member".into(),
                local_node_id: "local".into(),
            };
            let actor = owner(&binding);
            let channel = store
                .create_channel(&actor, "c", "Channel")
                .unwrap()
                .channel_id;
            let thread = store
                .create_thread(&actor, "t", &channel, "Thread")
                .unwrap()
                .thread_id;
            store
                .create_task(&actor, "task", &channel, &thread, "work", "required")
                .unwrap();
            store
                .publish_grant(
                    &actor,
                    &Grant {
                        id: "grant".into(),
                        node_id: "node".into(),
                        owner_principal: "user".into(),
                        member_key: actor.member_key(),
                        channel_id: channel.clone(),
                        session_ref: "opaque".into(),
                        project_ref: None,
                        allowed_operations: vec!["session.send".into()],
                        expires: SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .unwrap()
                            .as_secs() as i64
                            + 3600,
                        revision: 1,
                        enabled: true,
                    },
                )
                .unwrap();
            Self {
                _dir: dir,
                store,
                other,
                binding,
                channel,
                thread,
            }
        }
        fn enqueue(&self) -> String {
            self.store
                .dispatch(
                    &owner(&self.binding),
                    "dispatch",
                    &self.channel,
                    &self.thread,
                    "node",
                    "grant",
                    1,
                )
                .unwrap()
        }
    }
    #[test]
    fn two_tenant_isolation_never_wakes_or_dispatches_to_other_tenant() {
        let f = Fixture::new();
        let hub = MemoryConnectionHub::new();
        let (tx, mut rx) = tokio::sync::mpsc::channel(crate::connection_hub::NODE_OUTBOUND_CAPACITY);
        let (other_tx, mut other_rx) = tokio::sync::mpsc::channel(crate::connection_hub::NODE_OUTBOUND_CAPACITY);
        let generation = hub.register_with("one", "node", tx, || {}).unwrap();
        hub.register_with("two", "node", other_tx, || {}).unwrap();
        let woke = Arc::new(AtomicUsize::new(0));
        let other_woke = Arc::new(AtomicUsize::new(0));
        let (a, b) = (woke.clone(), other_woke.clone());
        let _s = f.store.subscribe_commands(
            "node",
            "grant",
            Arc::new(move || {
                a.fetch_add(1, Ordering::SeqCst);
            }),
        );
        let _other = f.other.subscribe_commands(
            "node",
            "grant",
            Arc::new(move || {
                b.fetch_add(1, Ordering::SeqCst);
            }),
        );
        let op = f.enqueue();
        assert_eq!(woke.load(Ordering::SeqCst), 1);
        assert_eq!(other_woke.load(Ordering::SeqCst), 0);
        deliver(&f.store, &f.binding, "grant", &hub, generation);
        assert!(
            matches!(rx.try_recv().unwrap(),NodeStreamServerFrame::Dispatch { operation_id, kind:NodeOperationKind::SessionSend,.. } if operation_id==op)
        );
        assert!(other_rx.try_recv().is_err());
        let mut other_binding = f.binding.clone();
        other_binding.tenant = "two".into();
        assert!(
            request(
                &f.other,
                &other_binding,
                &op,
                CommandAction::Receipt,
                json!({"attemptId":op,"leaseEpoch":1,"kind":"started"})
            )
            .is_none()
        );
    }
    #[test]
    fn full_queue_does_not_claim_durable_command() {
        let f = Fixture::new();
        let hub = MemoryConnectionHub::new();
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        tx.try_send(NodeStreamServerFrame::Ping { ts: 1 }).unwrap();
        let generation = hub.register_with("one", "node", tx, || {}).unwrap();
        let op = f.enqueue();
        deliver(&f.store, &f.binding, "grant", &hub, generation);
        assert!(matches!(rx.try_recv(), Ok(NodeStreamServerFrame::Ping { ts: 1 })));
        deliver(&f.store, &f.binding, "grant", &hub, generation);
        assert!(matches!(rx.try_recv(), Ok(NodeStreamServerFrame::Dispatch { operation_id, kind: NodeOperationKind::SessionSend, .. }) if operation_id == op));
    }

    #[test]
    fn offline_command_is_queued_and_delivered_after_connect() {
        let f = Fixture::new();
        let hub = MemoryConnectionHub::new();
        let op = f.enqueue();
        deliver(&f.store, &f.binding, "grant", &hub, 1);
        assert_eq!(
            f.store
                .task(&owner(&f.binding), &f.channel, &f.thread)
                .unwrap()
                .state,
            "queued"
        );
        let (tx, mut rx) = tokio::sync::mpsc::channel(crate::connection_hub::NODE_OUTBOUND_CAPACITY);
        let generation = hub.register_with("one", "node", tx, || {}).unwrap();
        deliver(&f.store, &f.binding, "grant", &hub, generation);
        assert!(
            matches!(rx.try_recv().unwrap(),NodeStreamServerFrame::Dispatch { operation_id,.. } if operation_id==op)
        );
    }
    #[test]
    fn reconnect_reconciles_without_replaying_stream_accepted_command() {
        let f = Fixture::new();
        let hub = MemoryConnectionHub::new();
        let op = f.enqueue();
        let (tx, mut rx) = tokio::sync::mpsc::channel(crate::connection_hub::NODE_OUTBOUND_CAPACITY);
        let generation = hub.register_with("one", "node", tx, || {}).unwrap();
        let s = f.store.subscribe_commands("node", "grant", Arc::new(|| {}));
        assert!(
            f.store
                .claim_fallback("node", &owner(&f.binding))
                .unwrap()
                .is_none()
        );
        deliver(&f.store, &f.binding, "grant", &hub, generation);
        let _ = rx.try_recv().unwrap();
        assert!(
            request(
                &f.store,
                &f.binding,
                &op,
                CommandAction::Receipt,
                json!({"attemptId":op,"leaseEpoch":1,"kind":"started"})
            )
            .is_some()
        );
        hub.unregister_with("one", "node", generation, || {});
        drop(s);
        assert!(
            f.store
                .claim_fallback("node", &owner(&f.binding))
                .unwrap()
                .is_none()
        );
        let (tx, mut next) = tokio::sync::mpsc::channel(crate::connection_hub::NODE_OUTBOUND_CAPACITY);
        let current = hub.register_with("one", "node", tx, || {}).unwrap();
        deliver(&f.store, &f.binding, "grant", &hub, generation);
        deliver(&f.store, &f.binding, "grant", &hub, current);
        assert!(next.try_recv().is_err());
        let body = json!({"attemptId":op,"leaseEpoch":1,"kind":"completed","result":"done"});
        assert!(
            request(
                &f.store,
                &f.binding,
                &op,
                CommandAction::Receipt,
                body.clone()
            )
            .is_some()
        );
        let revision = f
            .store
            .task(&owner(&f.binding), &f.channel, &f.thread)
            .unwrap()
            .revision;
        assert!(request(&f.store, &f.binding, &op, CommandAction::Receipt, body).is_some());
        assert_eq!(
            f.store
                .task(&owner(&f.binding), &f.channel, &f.thread)
                .unwrap()
                .revision,
            revision
        );
        deliver(&f.store, &f.binding, "grant", &hub, current);
        assert!(next.try_recv().is_err());
    }
    #[test]
    fn stream_does_not_prelease_a_serial_workers_queue() {
        let f = Fixture::new();
        let hub = MemoryConnectionHub::new();
        let op = f.enqueue();
        let actor = owner(&f.binding);
        let next = f
            .store
            .create_thread(&actor, "next", &f.channel, "Next")
            .unwrap()
            .thread_id;
        f.store
            .create_task(&actor, "next-task", &f.channel, &next, "next", "required")
            .unwrap();
        let second = f
            .store
            .dispatch(&actor, "second", &f.channel, &next, "node", "grant", 1)
            .unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::channel(crate::connection_hub::NODE_OUTBOUND_CAPACITY);
        let generation = hub.register_with("one", "node", tx, || {}).unwrap();
        deliver(&f.store, &f.binding, "grant", &hub, generation);
        assert!(
            matches!(rx.try_recv().unwrap(),NodeStreamServerFrame::Dispatch {operation_id,..} if operation_id==op)
        );
        assert!(rx.try_recv().is_err());
        assert!(
            request(
                &f.store,
                &f.binding,
                &op,
                CommandAction::Receipt,
                json!({"attemptId":op,"leaseEpoch":1,"kind":"started"})
            )
            .is_some()
        );
        deliver(&f.store, &f.binding, "grant", &hub, generation);
        assert!(rx.try_recv().is_err());
        assert!(
            request(
                &f.store,
                &f.binding,
                &op,
                CommandAction::Receipt,
                json!({"attemptId":op,"leaseEpoch":1,"kind":"completed","result":"done"})
            )
            .is_some()
        );
        deliver(&f.store, &f.binding, "grant", &hub, generation);
        assert!(
            matches!(rx.try_recv().unwrap(),NodeStreamServerFrame::Dispatch {operation_id,..} if operation_id==second)
        );
    }
    #[test]
    fn cancellation_push_and_terminal_receipt_share_one_ledger_transition() {
        let f = Fixture::new();
        let hub = MemoryConnectionHub::new();
        let op = f.enqueue();
        let (tx, mut rx) = tokio::sync::mpsc::channel(crate::connection_hub::NODE_OUTBOUND_CAPACITY);
        let generation = hub.register_with("one", "node", tx, || {}).unwrap();
        deliver(&f.store, &f.binding, "grant", &hub, generation);
        let _ = rx.try_recv().unwrap();
        assert!(
            request(
                &f.store,
                &f.binding,
                &op,
                CommandAction::Receipt,
                json!({"attemptId":op,"leaseEpoch":1,"kind":"started"})
            )
            .is_some()
        );
        let task = f
            .store
            .cancel(&owner(&f.binding), &f.channel, &f.thread, 3)
            .unwrap();
        deliver(&f.store, &f.binding, "grant", &hub, generation);
        assert!(matches!(
            rx.try_recv().unwrap(),
            NodeStreamServerFrame::Dispatch {
                kind: NodeOperationKind::SessionCancel,
                ..
            }
        ));
        assert!(
            matches!(rx.try_recv().unwrap(),NodeStreamServerFrame::Cancel { operation_id } if operation_id==op)
        );
        let body = json!({"attemptId":op,"leaseEpoch":1,"kind":"cancelled","result":null,"cancelRevision":task.revision});
        assert!(
            request(
                &f.store,
                &f.binding,
                &op,
                CommandAction::Receipt,
                body.clone()
            )
            .is_some()
        );
        assert!(request(&f.store, &f.binding, &op, CommandAction::Receipt, body).is_some());
        assert!(
            request(
                &f.store,
                &f.binding,
                &op,
                CommandAction::Receipt,
                json!({"attemptId":op,"leaseEpoch":1,"kind":"completed","result":"late"})
            )
            .is_none()
        );
        let terminal = f
            .store
            .task(&owner(&f.binding), &f.channel, &f.thread)
            .unwrap();
        assert_eq!(terminal.state, "cancelled");
        assert_eq!(terminal.revision, task.revision + 1);
        deliver(&f.store, &f.binding, "grant", &hub, generation);
        assert!(rx.try_recv().is_err());
    }
    #[test]
    fn uncertain_execution_fences_next_command_until_exact_cancel_receipt() {
        let f = Fixture::new();
        let actor = owner(&f.binding);
        let op = f.enqueue();
        let first = f.store.claim_stream("node", &actor, "grant").unwrap().unwrap();
        assert_eq!(first.operation_id, op);
        assert!(request(&f.store, &f.binding, &op, CommandAction::Receipt,
            json!({"attemptId":op,"leaseEpoch":1,"kind":"started"})).is_some());
        let next = f.store.create_thread(&actor, "next-u", &f.channel, "Next").unwrap().thread_id;
        f.store.create_task(&actor, "task-u", &f.channel, &next, "next", "required").unwrap();
        let second = f.store.dispatch(&actor, "dispatch-u", &f.channel, &next, "node", "grant", 1).unwrap();
        assert!(request(&f.store, &f.binding, &op, CommandAction::Receipt,
            json!({"attemptId":op,"leaseEpoch":1,"kind":"uncertain","result":"outcome_unknown"})).is_some());
        assert!(f.store.claim_stream("node", &actor, "grant").unwrap().is_none());
        let cancel = f.store.cancel(&actor, &f.channel, &f.thread, 4).unwrap();
        assert_eq!(f.store.pending_cancellations("node", &actor).unwrap(), vec![op.clone()]);
        assert!(request(&f.store, &f.binding, &op, CommandAction::Receipt,
            json!({"attemptId":op,"leaseEpoch":1,"kind":"cancelled","result":null,"cancelRevision":cancel.revision})).is_some());
        assert_eq!(f.store.claim_stream("node", &actor, "grant").unwrap().unwrap().operation_id, second);
    }

}
