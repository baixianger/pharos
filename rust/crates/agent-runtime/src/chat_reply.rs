//! Capability-checked explicit chat.reply RPC, forwarded to the shared service.
use crate::{Registry, RuntimeError, RuntimeResult, value};
use pharos_api::{ConversationRef, ReplyChatMessageRequest};
use serde::Deserialize;
use serde_json::Value;
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ChatReplyInput {
    conversation: ConversationRef,
    as_member: String,
    text: String,
    message_id: Option<String>,
    idempotency_key: Option<String>,
    #[serde(default)]
    target_member_ids: Vec<String>,
    member_token: String,
}
impl Registry {
    pub(crate) fn chat_reply(&mut self, params: &Value) -> RuntimeResult {
        let input: ChatReplyInput = serde_json::from_value(params.clone()).map_err(|_| {
            RuntimeError::invalid(
                "chat.reply requires a typed conversation, member capability, author and text",
            )
        })?;
        if input.as_member.trim().is_empty()
            || input.as_member == "human"
            || input.text.trim().is_empty()
            || input.text.len() > crate::MAX_REPLY_BYTES
            || input.member_token.trim().is_empty()
            || input.member_token.len() > 8192
            || input.member_token.chars().any(char::is_control)
            || input.message_id.is_none() && input.idempotency_key.is_none()
        {
            return Err(RuntimeError::invalid(
                "explicit chat reply requires a valid Agent capability and an original messageId or idempotencyKey",
            ));
        }
        let result = self.chat_reply_client.post(
            &input.conversation,
            &input.member_token,
            ReplyChatMessageRequest {
                as_member: input.as_member,
                text: input.text,
                message_id: input.message_id,
                idempotency_key: input.idempotency_key,
                target_member_ids: input.target_member_ids,
            },
        )?;
        value(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pharos_chat::{
        ChatService, MemberSessionTarget, SendChatMessageRequest, SenderIdentity, SqliteChatStore,
    };
    use pharos_http::{RealOptions, build_real_app_state};
    use serde_json::json;
    use std::{path::PathBuf, sync::Arc};
    struct Fixture {
        root: tempfile::TempDir,
        data: PathBuf,
        state: pharos_http::AppState,
        store: Arc<SqliteChatStore>,
        scope: ConversationRef,
        other: String,
        origin: String,
        token: String,
        server: tokio::task::JoinHandle<()>,
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            self.server.abort();
        }
    }
    async fn fixture() -> Fixture {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("data");
        let state = build_real_app_state(RealOptions::new(&data)).unwrap();
        let store = state.chat_store.as_ref().unwrap().clone();
        let channel = store
            .create_channel(
                "Runtime explicit replies",
                &[],
                &["agent".into(), "other-agent".into(), "grokbot".into()],
                "c",
            )
            .unwrap();
        let other = store.create_channel("Other", &[], &[], "o").unwrap();
        let child = store
            .create_thread(&channel.channel_id, "Child", None, &[], "t")
            .unwrap();
        let scope = ConversationRef::thread(&channel.channel_id, child.thread_id);
        store
            .bind_chat_member(
                &scope,
                "agent",
                &MemberSessionTarget {
                    host_id: "local".into(),
                    provider: "simulation".into(),
                    session_id: "owned-session".into(),
                },
            )
            .unwrap();
        let token = store.issue_chat_member_token(&scope, "agent").unwrap();
        let origin = store
            .send_message(
                &scope,
                &SenderIdentity {
                    member_id: "human".into(),
                    nick: "Human".into(),
                },
                SendChatMessageRequest {
                    text: "origin".into(),
                    target_member_ids: vec![],
                    reply_to_message_id: None,
                    idempotency_key: None,
                },
            )
            .unwrap();
        let (addr, server) = pharos_web::serve_ephemeral_with_token(
            pharos_web::resolve_webui_dir(None).unwrap(),
            state.clone(),
            Some(pharos_web::AuthToken::new("non-secret-runtime-owner-fixture").unwrap()),
        )
        .await
        .unwrap();
        std::fs::write(data.join("public-base-url"), format!("http://{addr}\n")).unwrap();
        Fixture {
            root,
            data,
            state,
            store,
            scope,
            other: other.channel_id,
            origin: origin.id,
            token,
            server,
        }
    }
    fn params(f: &Fixture) -> Value {
        json!({"conversation":f.scope,"asMember":"agent","text":"EXPLICIT_RUNTIME_REPLY","messageId":f.origin,"memberToken":f.token})
    }
    fn registry(f: &Fixture) -> Registry {
        Registry::load(f.root.path().join("runtime"))
            .unwrap()
            .with_chat_data_dir(f.data.clone())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn grokbot_producer_uses_real_runtime_ipc_and_shared_authenticated_http() {
        use std::io::{BufRead, BufReader, Write};
        let f = fixture().await;
        f.store
            .bind_chat_member(
                &f.scope,
                "grokbot",
                &MemberSessionTarget {
                    host_id: "local".into(),
                    provider: "simulation".into(),
                    session_id: "owned-grokbot-session".into(),
                },
            )
            .unwrap();
        let token = f
            .store
            .issue_chat_member_token(&f.scope, "grokbot")
            .unwrap();
        let socket = f.root.path().join("grokbot.sock");
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let mut runtime = registry(&f);
        let handler = std::thread::spawn(move || {
            for _ in 0..3 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut input = String::new();
                BufReader::new(stream.try_clone().unwrap())
                    .read_line(&mut input)
                    .unwrap();
                let request: Value = serde_json::from_str(&input).unwrap();
                let response = match runtime
                    .invoke(request["method"].as_str().unwrap(), &request["params"])
                {
                    Ok(result) => json!({"jsonrpc":"2.0","id":request["id"],"result":result}),
                    Err(error) => {
                        json!({"jsonrpc":"2.0","id":request["id"],"error":{"message":error.message}})
                    }
                };
                writeln!(stream, "{response}").unwrap();
            }
        });
        let scope = f.scope.clone();
        let origin = f.origin.clone();
        let (first, again) = tokio::task::spawn_blocking(move || {
            let client = pharos_grokbot::RuntimeClient::new(socket);
            let first = pharos_grokbot::reply_chat(
                &client,
                &scope,
                &origin,
                "GROKBOT_EXPLICIT_MARKER",
                &token,
            )
            .unwrap();
            let again = pharos_grokbot::reply_chat(
                &client,
                &scope,
                &origin,
                "GROKBOT_EXPLICIT_MARKER",
                &token,
            )
            .unwrap();
            let error = pharos_grokbot::reply_chat(
                &client,
                &scope,
                &origin,
                "GROKBOT_EXPLICIT_MARKER",
                "wrong-synthetic-capability",
            )
            .unwrap_err();
            assert!(!error.to_string().contains("wrong-synthetic-capability"));
            (first, again)
        })
        .await
        .unwrap();
        handler.join().unwrap();
        assert_eq!(first.id, again.id);
        assert_eq!(first.conversation, f.scope);
        assert_eq!(first.sender_id, "grokbot");
        assert_eq!(
            f.store.list_messages(&f.scope, None, None).unwrap().len(),
            2
        );
        assert!(
            f.store
                .list_messages(&ConversationRef::channel(f.scope.channel_id()), None, None)
                .unwrap()
                .is_empty()
        );
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn explicit_rpc_uses_shared_http_scope_events_and_stable_identity() {
        let f = fixture().await;
        let mut registry = registry(&f);
        let mut events = f.state.events.subscribe();
        let first = registry.invoke("chat.reply", &params(&f)).unwrap();
        let repeated = registry.invoke("chat.reply", &params(&f)).unwrap();
        assert_eq!(first["conversation"], json!(f.scope));
        assert_eq!(first["id"], repeated["id"]);
        assert!(first["id"].as_str().unwrap().starts_with("reply-"));
        assert_eq!(
            f.store.list_messages(&f.scope, None, None).unwrap().len(),
            2
        );
        let event = tokio::time::timeout(std::time::Duration::from_secs(1), async {
            loop {
                let e = events.recv().await.unwrap();
                if let pharos_api::ClientEvent::ChatMessageReceived { chat_message } = e {
                    break chat_message;
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(event.conversation, f.scope);
        assert_eq!(event.id, first["id"].as_str().unwrap());
        let persisted =
            std::fs::read_to_string(f.root.path().join("runtime/agent-runtime-registry.json"))
                .unwrap_or_default();
        assert!(!persisted.contains(&f.token));
        let hello = registry.invoke("runtime.hello", &json!({})).unwrap();
        assert!(
            hello["capabilities"]
                .as_array()
                .unwrap()
                .contains(&json!("chat-reply-v2"))
        );
        assert!(
            !hello["capabilities"]
                .as_array()
                .unwrap()
                .contains(&json!("thread-reply-v1"))
        );
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn wrong_parent_main_stream_and_forged_author_never_publish() {
        let f = fixture().await;
        let mut registry = registry(&f);
        for (scope, author) in [
            (ConversationRef::thread(&f.other, f.scope.id()), "agent"),
            (ConversationRef::channel(f.scope.channel_id()), "agent"),
            (f.scope.clone(), "other-agent"),
            (f.scope.clone(), "human"),
        ] {
            let mut p = params(&f);
            p["conversation"] = json!(scope);
            p["asMember"] = json!(author);
            let e = registry.invoke("chat.reply", &p).unwrap_err();
            assert!(!e.message.contains(&f.token));
        }
        assert_eq!(
            f.store.list_messages(&f.scope, None, None).unwrap().len(),
            1
        );
        assert!(
            f.store
                .list_messages(&ConversationRef::channel(f.scope.channel_id()), None, None)
                .unwrap()
                .is_empty()
        );
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn rebind_revokes_rpc_authority_and_never_auto_enrolls_an_unknown_member() {
        let f = fixture().await;
        let mut registry = registry(&f);
        let mut p = params(&f);
        p["asMember"] = json!("unknown-member");
        assert!(registry.invoke("chat.reply", &p).is_err());
        assert!(
            !f.store
                .get_channel(f.scope.channel_id())
                .unwrap()
                .member_ids
                .contains(&"unknown-member".into())
        );
        f.store
            .bind_chat_member(
                &f.scope,
                "agent",
                &MemberSessionTarget {
                    host_id: "local".into(),
                    provider: "simulation".into(),
                    session_id: "replacement".into(),
                },
            )
            .unwrap();
        assert!(registry.invoke("chat.reply", &params(&f)).is_err());
        assert_eq!(
            f.store.list_messages(&f.scope, None, None).unwrap().len(),
            1
        );
    }
    #[test]
    fn invalid_or_legacy_reply_never_opens_default_chat_data() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("must-not-create");
        let mut registry = Registry::load(root.path().join("runtime"))
            .unwrap()
            .with_chat_data_dir(data.clone());
        for p in [
            json!({"room":"old","asMember":"agent","text":"no"}),
            json!({"conversation":{"kind":"channel","channelId":"c"},"asMember":"agent","text":"no","messageId":"m"}),
            json!({"conversation":{"kind":"thread","channelId":"c","threadId":"t"},"asMember":"agent","text":"no","memberToken":"non-secret-placeholder"}),
        ] {
            assert!(registry.invoke("chat.reply", &p).is_err());
        }
        let e = registry.invoke("thread.reply", &json!({})).unwrap_err();
        assert!(e.message.contains("retired"));
        assert!(!data.exists());
    }
}
