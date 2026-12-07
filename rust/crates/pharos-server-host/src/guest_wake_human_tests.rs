//! Isolated real-identity guest event -> configured worker fixture.
//! The scripted model replaces only the external model; chat, Coordinator,
//! worker binding, source lookup and membership authority are real.
use crate::{
    superagent_surface::GuestSourceVerifier,
    worker::{SecretRef, WorkerBinding},
};
use better_auth::integrations::axum::AxumIntegration;
use pharos_server::{
    TenantId,
    agents::{Authority, Registry, User},
    bootstrap::{BootstrapOwner, initialize_new, open_ready},
    collaboration::{ChatActor, ChatActorKind},
    identity::build_auth,
    orchestration,
    superagent::{self, ModelPort, Scope, Turn},
};
use pharos_server_http::server_identity::tenant_bridge::{
    BetterAuthSessions, IdentityTenantBridge,
};
use rig_core::completion::message::{AssistantContent, AssistantMessage};
use std::{os::unix::fs::PermissionsExt, sync::Arc};
struct FixtureAuthority {
    tenant: String,
    owner: String,
    membership: String,
}
impl Authority for FixtureAuthority {
    fn membership_current(&self, t: &str, p: &str, m: &str) -> bool {
        t == self.tenant && p == self.owner && m == self.membership
    }
    fn is_admin(&self, t: &str, p: &str, m: &str) -> bool {
        self.membership_current(t, p, m)
    }
}
struct ToolScript(usize);
impl ModelPort for ToolScript {
    fn turn(&mut self, _: &Scope, _: &[String]) -> Result<Turn, String> {
        self.0 += 1;
        let part = if self.0 == 1 {
            AssistantContent::tool_call(
                "guest-tool",
                "create_thread".try_into().unwrap(),
                serde_json::json!({"title":"guest-effect"}),
            )
        } else {
            AssistantContent::text("done")
        };
        superagent::rig_adapter::completed_turn(AssistantMessage::new(vec![part]))
    }
}
struct RevokeScript {
    runtime: pharos_server::TenantRuntime,
    actor: ChatActor,
    grant: String,
    epoch: i64,
    calls: usize,
}
impl ModelPort for RevokeScript {
    fn turn(&mut self, _: &Scope, _: &[String]) -> Result<Turn, String> {
        self.calls += 1;
        self.runtime
            .human_guest_revoke(&self.actor, &self.grant, self.epoch)
            .map_err(|_| "revoke failed".to_owned())?;
        superagent::rig_adapter::completed_turn(AssistantMessage::new(vec![
            AssistantContent::tool_call(
                "denied-tool",
                "create_thread".try_into().unwrap(),
                serde_json::json!({"title":"must-not-exist"}),
            ),
        ]))
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn human_guest_thread_wakes_worker_checks_scope_and_revocation() {
    use axum::{Router, http::header};
    use pharos_server::guest_channel::{GuestIdentity, InviteSpec};
    use serde_json::json;
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let root = dir.path().join("root");
    let config = crate::HostConfig::new("https://pharos.constpi.com").unwrap();
    let secret = "synthetic-guest-verifier-secret-32bytes";
    let state = initialize_new(
        &root,
        crate::auth_config(secret.into(), &config),
        BootstrapOwner {
            email: "verifier@example.test",
            name: "Verifier",
            password: "SyntheticPassword123!",
            organization_name: "A",
            organization_slug: "a",
        },
    )
    .await
    .unwrap();
    let handles = open_ready(&root).await.unwrap();
    let principal = state.owner_id.unwrap();
    let host_id = TenantId::parse(&state.tenant_id.unwrap()).unwrap();
    let host_membership = handles
        .tenants
        .membership_id(&principal, &host_id)
        .await
        .unwrap();
    let (_, host_rt) = handles.tenants.resolve(&principal, &host_id).await.unwrap();
    let actor = ChatActor {
        kind: ChatActorKind::User,
        actor_id: principal.clone(),
        owner_principal_id: principal.clone(),
        membership_instance: host_membership,
        session_ref: None,
    };
    let store = host_rt.collaboration().unwrap();
    let channel = store
        .create_channel(&actor, "channel", "Fixture")
        .unwrap()
        .channel_id;
    let auth = build_auth(
        crate::auth_config(secret.into(), &config),
        &handles.identity,
    )
    .await
    .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = Router::new()
        .nest("/auth", auth.clone().axum_router())
        .with_state(auth.clone());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let client = reqwest::Client::new();
    let login = client
        .post(format!("http://{addr}/auth/sign-in/email"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::ORIGIN, "https://pharos.constpi.com")
        .json(&json!({"email":"verifier@example.test","password":"SyntheticPassword123!"}))
        .send()
        .await
        .unwrap();
    assert_eq!(login.status(), 200);
    let cookie = login.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let org = client
        .post(format!("http://{addr}/auth/organization/create"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::ORIGIN, "https://pharos.constpi.com")
        .header(header::COOKIE, cookie.clone())
        .json(&json!({"name":"B","slug":"guest-b"}))
        .send()
        .await
        .unwrap();
    assert_eq!(org.status(), 200);
    let org: serde_json::Value = org.json().await.unwrap();
    let home = handles
        .tenants
        .provision_for_admin(&principal, org["id"].as_str().unwrap())
        .await
        .unwrap();
    let membership = handles
        .tenants
        .membership_id(&principal, &home)
        .await
        .unwrap();
    let (_, home_rt) = handles.tenants.resolve(&principal, &home).await.unwrap();
    let authority = FixtureAuthority {
        tenant: home.as_str().into(),
        owner: principal.clone(),
        membership: membership.clone(),
    };
    let mut registry = Registry::open(&home_rt).unwrap();
    let expires = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
        + 600;
    let (agent, _guest_token) = registry
        .register(
            &authority,
            &User {
                principal: &principal,
                membership: &membership,
            },
            "Guest",
            None,
            None,
            expires,
            &["channel.read".into(), "channel.post".into()],
        )
        .unwrap();
    let identity = GuestIdentity {
        home_tenant_id: home.as_str().into(),
        agent_id: agent.id.clone(),
        owner_principal_id: principal.clone(),
        owner_membership_id: membership.clone(),
    };
    let spec = InviteSpec {
        channel_id: channel.clone(),
        identity: identity.clone(),
        read: true,
        post: true,
        expires_at: expires,
        history_mode: "from_accept".into(),
    };
    let invite = host_rt.guest_invite(&actor, &spec, "invite").unwrap();
    let grant = host_rt
        .guest_accept(&identity, &invite.id, "accept")
        .unwrap();
    let (second_agent, _token) = registry
        .register(
            &authority,
            &User {
                principal: &principal,
                membership: &membership,
            },
            "Second Guest",
            None,
            None,
            expires,
            &["channel.read".into(), "channel.post".into()],
        )
        .unwrap();
    let second_identity = GuestIdentity {
        agent_id: second_agent.id.clone(),
        ..identity.clone()
    };
    let second_spec = InviteSpec {
        identity: second_identity.clone(),
        ..spec.clone()
    };
    let second_invite = host_rt
        .guest_invite(&actor, &second_spec, "invite-2")
        .unwrap();
    let second_grant = host_rt
        .guest_accept(&second_identity, &second_invite.id, "accept-2")
        .unwrap();
    let (bad_agent, _bad_token) = registry
        .register(
            &authority,
            &User {
                principal: &principal,
                membership: &membership,
            },
            "Revoked Guest",
            None,
            None,
            expires,
            &["channel.read".into(), "channel.post".into()],
        )
        .unwrap();
    let bad_identity = GuestIdentity {
        agent_id: bad_agent.id.clone(),
        ..identity.clone()
    };
    let bad_spec = InviteSpec {
        identity: bad_identity.clone(),
        ..spec.clone()
    };
    let bad_invite = host_rt
        .guest_invite(&actor, &bad_spec, "bad-invite")
        .unwrap();
    let bad_grant = host_rt
        .guest_accept(&bad_identity, &bad_invite.id, "bad-accept")
        .unwrap();
    let bad_principal = pharos_server::guest_channel::GuestPrincipal {
        identity: bad_identity,
        grant_id: bad_grant.id.clone(),
        epoch: bad_grant.epoch,
    };
    host_rt
        .guest_send(
            &bad_principal,
            None,
            "revoked before consume",
            None,
            "bad-message",
        )
        .unwrap();
    host_rt
        .guest_revoke(&actor, &bad_grant.id, bad_grant.epoch)
        .unwrap();
    let human_identity = pharos_server::guest_human::HumanGuestIdentity {
        home_tenant_id: home.as_str().into(),
        principal_id: principal.clone(),
        membership_id: membership.clone(),
    };
    let human_spec = pharos_server::guest_human::HumanInviteSpec {
        channel_id: channel.clone(),
        identity: human_identity.clone(),
        read: true,
        post: true,
        expires_at: expires,
        history_mode: "from_accept".into(),
    };
    let human_invite = host_rt
        .human_guest_invite(&actor, &human_spec, "human-invite")
        .unwrap();
    let human_grant = host_rt
        .human_guest_accept(&human_identity, &human_invite.id, "human-accept")
        .unwrap();
    let human_invite2 = host_rt
        .human_guest_invite(&actor, &human_spec, "human-invite-2")
        .unwrap();
    let human_grant2 = host_rt
        .human_guest_accept(&human_identity, &human_invite2.id, "human-accept-2")
        .unwrap();
    let human_principal = pharos_server::guest_human::HumanGuestPrincipal {
        identity: human_identity.clone(),
        grant_id: human_grant.id.clone(),
        epoch: human_grant.epoch,
    };
    let source_thread = host_rt
        .human_guest_create_thread(&human_principal, "human guest source", "human-thread")
        .unwrap();
    let host_authority = FixtureAuthority {
        tenant: host_id.as_str().into(),
        owner: principal.clone(),
        membership: actor.membership_instance.clone(),
    };
    let mut host_registry = Registry::open(&host_rt).unwrap();
    let (host_agent, host_token) = host_registry
        .register(
            &host_authority,
            &User {
                principal: &principal,
                membership: &actor.membership_instance,
            },
            "Host SuperAgent",
            None,
            None,
            expires,
            &["channel.read".into(), "channel.post".into()],
        )
        .unwrap();
    let host_agent_actor = ChatActor {
        kind: ChatActorKind::Agent,
        actor_id: host_agent.id.clone(),
        owner_principal_id: principal.clone(),
        membership_instance: actor.membership_instance.clone(),
        session_ref: None,
    };
    store
        .set_member(&actor, &channel, &host_agent_actor, "member", true)
        .unwrap();
    let token_file = dir.path().join("host-agent-token");
    std::fs::write(&token_file, host_token).unwrap();
    std::fs::set_permissions(&token_file, std::fs::Permissions::from_mode(0o600)).unwrap();
    let worker = WorkerBinding { allowed_models: Vec::new(),
        tenant: host_id.as_str().into(),
        channel: channel.clone(),
        principal: principal.clone(),
        member_instance: actor.membership_instance.clone(),
        agent: host_agent.id,
        model_ref: "opencode-go".into(),
        model: "synthetic".into(),
        instructions: "synthetic".into(),
        max_steps: 3,
        max_tools: 1,
        budget_ms: 30000,
        human_input_allow_members: false,
        human_input_max_wait_seconds: 86400,
        agent_secret: SecretRef::File {
            path: token_file.to_str().unwrap().into(),
        },
        model_secret: SecretRef::File {
            path: token_file.to_str().unwrap().into(),
        },
    };
    let binding = worker.binding();
    let web = dir.path().join("web");
    std::fs::create_dir(&web).unwrap();
    std::fs::write(web.join("index.html"), "fixture").unwrap();
    let mut host_config = config.clone();
    host_config.guest_channels_enabled = true;
    let lifecycle = crate::host_lifecycle::HostLifecycle::from_config(&host_config);
    let app = crate::router(root.clone(), web, secret.into(), host_config)
        .await
        .unwrap();
    let host_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host_addr = host_listener.local_addr().unwrap();
    let hosted = tokio::spawn(async move { axum::serve(host_listener, app).await.unwrap() });
    let response=client.post(format!("http://{host_addr}/api/v1/human-guest-tenants/{}/hosts/{}/grants/{}/threads/{}/messages",home.as_str(),host_id.as_str(),human_grant.id,source_thread.id)).header(header::HOST,"pharos.constpi.com").header(header::ORIGIN,"https://pharos.constpi.com").header(header::COOKIE,&cookie).header("idempotency-key","guest-source").json(&json!({"body":"human guest thread event","replyToMessageId":null})).send().await.unwrap();
    assert_eq!(response.status(), 200);
    let body: serde_json::Value = response.json().await.unwrap();
    let message_id = body["message"]["id"].as_str().unwrap().to_owned();
    let expected_entity = format!("{}:{message_id}", source_thread.id);
    let unrelated = store
        .create_thread(&actor, "unrelated-thread", &channel, "Unrelated")
        .unwrap()
        .thread_id;
    let event = store
        .pending_events(&actor, &channel, 100)
        .unwrap()
        .into_iter()
        .find(|event| event.kind == "guest_message_posted" && event.entity_id == expected_entity)
        .unwrap();
    let origin = orchestration::GuestEventOrigin {
        sequence: event.sequence,
        channel: channel.clone(),
        kind: event.kind,
        entity: event.entity_id,
        subject_kind: "human".into(),
        grant_id: human_grant.id.clone(),
        grant_epoch: human_grant.epoch,
    };
    let verifier = GuestSourceVerifier {
        bridge: Arc::new(IdentityTenantBridge {
            sessions: BetterAuthSessions(auth),
            tenants: handles.tenants,
        }),
    };
    let bridge = verifier.bridge.clone();
    tokio::task::spawn_blocking(move || {
        let mut model = ToolScript(0);
        worker.preflight(bridge.clone()).unwrap();
        let completed = worker.run_ready(bridge.clone(), &mut model).unwrap();
        assert!(completed.iter().any(|(_, status)| status == "complete"));
        assert_eq!(model.0, 2);
        let threads = store.threads(&actor, &channel).unwrap();
        assert!(threads.iter().any(|thread| thread.title == "guest-effect"));
        let mut replay = ToolScript(0);
        worker.run_ready(bridge.clone(), &mut replay).unwrap();
        assert_eq!(replay.0, 0, "source replay must not run the model twice");
        assert!(matches!(
            verifier.authorize(&binding, &origin),
            orchestration::GuestAuthorization::Allowed
        ));
        let mut forged = origin.clone();
        forged.entity = format!("{unrelated}:{message_id}");
        assert!(matches!(
            verifier.authorize(&binding, &forged),
            orchestration::GuestAuthorization::Denied
        ));
        assert!(
            verifier
                .check_grant_identity(&host_rt, &channel, "agent", &grant.id, grant.epoch)
                .is_ok()
        );
        assert!(
            verifier
                .check_grant_identity(&host_rt, "other-channel", "agent", &grant.id, grant.epoch)
                .is_err()
        );
        assert!(
            verifier
                .check_grant_identity(&host_rt, &channel, "agent", &grant.id, grant.epoch + 1)
                .is_err()
        );
        host_rt
            .human_guest_revoke(&actor, &human_grant.id, human_grant.epoch)
            .unwrap();
        assert!(matches!(
            verifier.authorize(&binding, &origin),
            orchestration::GuestAuthorization::Denied
        ));
        assert!(
            verifier
                .check_grant_identity(
                    &host_rt,
                    &channel,
                    "agent",
                    &second_grant.id,
                    second_grant.epoch
                )
                .is_ok()
        );
        let second_principal = pharos_server::guest_human::HumanGuestPrincipal {
            identity: human_identity,
            grant_id: human_grant2.id.clone(),
            epoch: human_grant2.epoch,
        };
        host_rt
            .human_guest_send(
                &second_principal,
                Some(&source_thread.id),
                "revoke during model",
                None,
                "second-source",
            )
            .unwrap();
        let (_, revoke_rt) = bridge
            .tenants
            .authentication_runtime(&TenantId::parse(&binding.tenant).unwrap())
            .unwrap();
        let before = store.threads(&actor, &channel).unwrap().len();
        let mut revoke_model = RevokeScript {
            runtime: revoke_rt,
            actor: actor.clone(),
            grant: human_grant2.id.clone(),
            epoch: human_grant2.epoch,
            calls: 0,
        };
        let _ = worker.run_ready(bridge, &mut revoke_model);
        assert_eq!(
            revoke_model.calls, 1,
            "model should run before authority changes"
        );
        let after = store.threads(&actor, &channel).unwrap();
        assert_eq!(
            after.len(),
            before,
            "revoked guest must not execute a tool effect"
        );
        assert!(!after.iter().any(|t| t.title == "must-not-exist"));
        registry
            .revoke(
                &authority,
                &User {
                    principal: &principal,
                    membership: &membership,
                },
                &second_agent.id,
            )
            .unwrap();
        assert!(
            verifier
                .check_grant_identity(
                    &host_rt,
                    &channel,
                    "agent",
                    &second_grant.id,
                    second_grant.epoch
                )
                .is_err()
        );
    })
    .await
    .unwrap();
    hosted.abort();
    let _ = hosted.await;
    lifecycle.cancel_and_wait().await.unwrap();
    server.abort();
    let _ = server.await;
}
