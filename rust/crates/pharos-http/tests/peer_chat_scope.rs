//! Owner-side scoped wire operations with independent SQLite scope checks.
use pharos_chat::{ChatService, ConversationRef, SendChatMessageRequest, SenderIdentity};
use pharos_http::{
    RealOptions, build_real_app_state,
    peer_chat::{ChatOwnerHandler, is_scoped_relay_path},
};
use pharos_mesh::PeerChatHandler;
use pharos_protocol::{
    chat::{ReplyChatMessageRequest, ThreadContextQuery},
    peer_chat::{MemberCapability, PeerChatOperation, PeerChatRequest},
};
use std::sync::Arc;

fn request(scope: &ConversationRef, token: &str, operation: PeerChatOperation) -> PeerChatRequest {
    PeerChatRequest {
        payload_version: 1,
        host_device_id: "owner".into(),
        conversation: scope.clone(),
        capability: MemberCapability::new(token.into()).unwrap(),
        operation,
    }
}
#[tokio::test]
async fn owner_scope_read_reply_dedup_revocation_and_weak_lifetime() {
    let root = tempfile::tempdir().unwrap();
    let state = Arc::new(build_real_app_state(RealOptions::new(root.path())).unwrap());
    let store = state.chat_store.as_ref().unwrap();
    let channel = store
        .create_channel("room", &[], &["reader".into()], "c")
        .unwrap();
    let parent = ConversationRef::channel(&channel.channel_id);
    let a = store
        .create_thread(&channel.channel_id, "A", None, &[], "a")
        .unwrap();
    let b = store
        .create_thread(&channel.channel_id, "B", None, &[], "b")
        .unwrap();
    let a = ConversationRef::thread(&channel.channel_id, &a.thread_id);
    let b = ConversationRef::thread(&channel.channel_id, &b.thread_id);
    for (scope, marker) in [(&parent, "MAIN"), (&a, "A_ONLY"), (&b, "B_ONLY")] {
        store
            .send_message(
                scope,
                &SenderIdentity {
                    member_id: "human".into(),
                    nick: "Human".into(),
                },
                SendChatMessageRequest {
                    text: marker.into(),
                    target_member_ids: vec![],
                    reply_to_message_id: None,
                    idempotency_key: None,
                },
            )
            .unwrap();
    }
    let parent_token = store.issue_chat_member_token(&parent, "reader").unwrap();
    let readonly = store
        .issue_child_read_capability(&a, "reader", Some(&parent_token))
        .unwrap();
    let sibling = store
        .issue_child_read_capability(&b, "reader", Some(&parent_token))
        .unwrap();
    let handler = ChatOwnerHandler::new("owner".into(), &state);
    for token in [&parent_token, &sibling, &"forged".into()] {
        let result = handler
            .request(request(
                &a,
                token,
                PeerChatOperation::Messages {
                    limit: None,
                    since: None,
                },
            ))
            .await
            .unwrap();
        assert_eq!(result.status, 403);
        assert!(!result.data.to_string().contains("A_ONLY"));
    }
    let page = handler
        .request(request(
            &a,
            &readonly,
            PeerChatOperation::Context {
                query: ThreadContextQuery::default(),
            },
        ))
        .await
        .unwrap();
    assert_eq!(page.status, 200);
    let text = page.data.to_string();
    assert!(text.contains("A_ONLY"));
    assert!(!text.contains("B_ONLY") && !text.contains("MAIN"));
    let reply = |text: &str| PeerChatOperation::Reply {
        request: ReplyChatMessageRequest {
            as_member: "reader".into(),
            text: text.into(),
            message_id: None,
            target_member_ids: vec![],
            idempotency_key: Some("stable".into()),
        },
    };
    assert_eq!(
        handler
            .request(request(&a, &readonly, reply("no")))
            .await
            .unwrap()
            .status,
        403
    );
    store
        .enroll_chat_member(&a, "reader", "Reader", None)
        .unwrap();
    let execution = store.issue_chat_member_token(&a, "reader").unwrap();
    let one = handler
        .request(request(&a, &execution, reply("reply")))
        .await
        .unwrap();
    assert_eq!(one.status, 200, "{:?}", one);
    let two = handler
        .request(request(&a, &execution, reply("reply")))
        .await
        .unwrap();
    assert_eq!(one.data["id"], two.data["id"]);
    assert_eq!(
        handler
            .request(request(&a, &execution, reply("changed")))
            .await
            .unwrap()
            .status,
        409
    );
    assert_eq!(store.list_messages(&a, None, None).unwrap().len(), 2);
    assert_eq!(store.list_messages(&b, None, None).unwrap().len(), 1);
    assert_eq!(store.list_messages(&parent, None, None).unwrap().len(), 1);
    store.revoke_chat_member_tokens(&a, "reader").unwrap();
    assert_eq!(
        handler
            .request(request(&a, &execution, PeerChatOperation::Describe {}))
            .await
            .unwrap()
            .status,
        403
    );
    let weak = Arc::downgrade(&state);
    drop(state);
    assert!(weak.upgrade().is_none());
    assert!(
        handler
            .request(request(&a, &execution, PeerChatOperation::Describe {}))
            .await
            .is_err()
    );
}
#[test]
fn relay_auth_deferral_has_no_admin_or_arbitrary_tunnel() {
    use axum::http::Method;
    let base = "/api/v1/peer-chat/owner/channels/c";
    for suffix in [
        "",
        "/messages",
        "/threads/t",
        "/threads/t/messages",
        "/threads/t/context",
    ] {
        assert!(is_scoped_relay_path(
            &format!("{base}{suffix}"),
            &Method::GET
        ));
        assert!(!is_scoped_relay_path(
            &format!("{base}{suffix}"),
            &Method::POST
        ));
    }
    assert!(is_scoped_relay_path(
        &format!("{base}/threads/t/reply"),
        &Method::POST
    ));
    for suffix in [
        "/context",
        "/members",
        "/threads",
        "/threads/t/read-capabilities",
        "/threads/t/members",
        "/threads/t/reply/extra",
    ] {
        for method in [Method::GET, Method::POST, Method::PATCH, Method::DELETE] {
            assert!(!is_scoped_relay_path(&format!("{base}{suffix}"), &method));
        }
    }
}
