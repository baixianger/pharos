//! Trusted bridge from the information desk to the active worker configuration.
use crate::worker::{WorkerBinding, WorkerConfig};
use pharos_server::{
    Error, Result, TenantRuntime,
    agents::Registry,
    collaboration::{ChatActor, ChatActorKind},
    identity::IdentityMembership,
    orchestration::{self, Binding, SharedChannelBusiness},
    superagent::{Coordinator, DirectConsent, DirectOwner},
    superagent_surface::{
        Accepted, Availability, ConfiguredAgents, DirectStore, PublicConsent, RequestReceipt, Run,
        RunStatus, VisibleMessage, VisibleRole,
    },
};
use pharos_server_http::{
    agents::LiveAuthority,
    server_identity::tenant_bridge::{BetterAuthSessions, IdentityTenantBridge},
};
use std::sync::Arc;

type Bridge = IdentityTenantBridge<BetterAuthSessions, IdentityMembership>;

/// This object stays inside the host and must be constructed from the same
/// validated configuration used to start the worker. It never serializes it.
pub struct HostDirectStore {
    bridge: Arc<Bridge>,
    config: WorkerConfig,
    configured: ConfiguredAgents,
}
impl HostDirectStore {
    pub fn new(
        bridge: Arc<Bridge>,
        config: WorkerConfig,
        configured: ConfiguredAgents,
    ) -> std::result::Result<Self, &'static str> {
        config.validate()?;
        if !config.enabled {
            return Err("worker disabled");
        }
        Ok(Self {
            bridge,
            config,
            configured,
        })
    }
    fn binding(
        &self,
        supplied: &Binding,
        runtime: &TenantRuntime,
        actor: &ChatActor,
    ) -> Result<&WorkerBinding> {
        if actor.kind != ChatActorKind::User
            || actor.actor_id != actor.owner_principal_id
            || actor.session_ref.is_some()
            || supplied.tenant != runtime.id().as_str()
        {
            return Err(Error::NotFound);
        }
        self.config
            .bindings
            .iter()
            .find(|b| b.binding() == *supplied)
            .ok_or(Error::NotFound)
    }
    fn execute<T>(
        &self,
        runtime: &TenantRuntime,
        actor: &ChatActor,
        binding: &Binding,
        f: impl FnOnce(
            &mut Coordinator,
            &DirectOwner,
            &mut SharedChannelBusiness<'_, LiveAuthority<BetterAuthSessions, IdentityMembership>>,
        ) -> Result<T>,
    ) -> Result<T> {
        let configured = self.binding(binding, runtime, actor)?;
        let token = configured
            .agent_secret
            .resolve()
            .map_err(|_| Error::NotFound)?;
        let mut coordinator = Coordinator::open(runtime)?;
        let registry = Registry::open(runtime)?;
        let store = runtime.collaboration()?;
        let authority = LiveAuthority {
            bridge: self.bridge.clone(),
        };
        let mut business = SharedChannelBusiness {
            store: &store,
            registry: &registry,
            authority: &authority,
            agent_token: &token,
            guest_authorizer: None,
        };
        let owner = DirectOwner {
            principal: actor.owner_principal_id.clone(),
            member_instance: actor.membership_instance.clone(),
        };
        f(&mut coordinator, &owner, &mut business)
    }
}
/// Trusted grant verifier for guest-originated Channel work. The caller must
/// separately match the immutable source event before invoking this check.
pub(crate) struct GuestSourceVerifier {
    pub bridge: Arc<Bridge>,
}
impl GuestSourceVerifier {
    fn membership(
        &self,
        tenant: &str,
        principal: &str,
        expected: &str,
    ) -> std::result::Result<(), orchestration::GuestAuthorization> {
        use orchestration::GuestAuthorization::{Denied, Unavailable};
        use pharos_server::{TenantId, tenant_access::AccessError};
        let id = TenantId::parse(tenant).map_err(|_| Denied)?;
        std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    let executor = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .map_err(|_| Unavailable)?;
                    match executor.block_on(self.bridge.tenants.membership_id(principal, &id)) {
                        Ok(value) if value == expected => Ok(()),
                        Ok(_) | Err(AccessError::Denied) => Err(Denied),
                        Err(AccessError::Unavailable) => Err(Unavailable),
                    }
                })
                .join()
                .unwrap_or(Err(Unavailable))
        })
    }
    /// Reconstruct and compare the immutable event on each admission/effect.
    pub fn authorize(
        &self,
        binding: &Binding,
        origin: &orchestration::GuestEventOrigin,
    ) -> orchestration::GuestAuthorization {
        use orchestration::GuestAuthorization::{Allowed, Denied, Unavailable};
        use pharos_server::{
            guest_channel::{GuestEventEntity, GuestEventSourceResult, GuestEventSubject},
            tenant_access::AccessError,
        };
        let check = || -> std::result::Result<(), orchestration::GuestAuthorization> {
            if origin.sequence <= 0 || origin.channel != binding.channel || origin.grant_epoch <= 0
            {
                return Err(Denied);
            }
            let id = pharos_server::TenantId::parse(&binding.tenant).map_err(|_| Denied)?;
            let (_, host) =
                self.bridge
                    .tenants
                    .authentication_runtime(&id)
                    .map_err(|e| match e {
                        AccessError::Denied => Denied,
                        AccessError::Unavailable => Unavailable,
                    })?;
            let source = match host.guest_event_source(origin.sequence, &binding.channel) {
                GuestEventSourceResult::Found(v) => v,
                GuestEventSourceResult::InvalidSource => return Err(Denied),
                GuestEventSourceResult::Unavailable => return Err(Unavailable),
            };
            if source.sequence != origin.sequence
                || source.channel_id != origin.channel
                || source.grant_id != origin.grant_id
                || source.grant_epoch != origin.grant_epoch
            {
                return Err(Denied);
            }
            let subject = match source.subject {
                GuestEventSubject::Agent { .. } => "agent",
                GuestEventSubject::Human { .. } => "human",
            };
            let (kind, entity) = match source.entity {
                GuestEventEntity::ChannelMessage { message_id } => {
                    ("guest_channel_message_posted", message_id)
                }
                GuestEventEntity::ThreadMessage {
                    thread_id,
                    message_id,
                } => ("guest_message_posted", format!("{thread_id}:{message_id}")),
                GuestEventEntity::Thread { .. } => return Err(Denied),
            };
            if subject != origin.subject_kind || kind != origin.kind || entity != origin.entity {
                return Err(Denied);
            }
            self.check_grant_identity(
                &host,
                &binding.channel,
                subject,
                &origin.grant_id,
                origin.grant_epoch,
            )
        };
        match check() {
            Ok(()) => Allowed,
            Err(v) => v,
        }
    }
    pub fn check_grant_identity(
        &self,
        host: &TenantRuntime,
        channel: &str,
        subject: &str,
        grant_id: &str,
        epoch: i64,
    ) -> std::result::Result<(), orchestration::GuestAuthorization> {
        use orchestration::GuestAuthorization::{Denied, Unavailable};
        use pharos_server::{
            TenantId, guest_channel::GuestPrincipal, guest_human::HumanGuestPrincipal,
            tenant_access::AccessError,
        };
        fn map(e: Error) -> orchestration::GuestAuthorization {
            if matches!(e, Error::NotFound) {
                Denied
            } else {
                Unavailable
            }
        }
        match subject {
            "agent" => {
                let grant = host.guest_grant_record(grant_id).map_err(map)?;
                if grant.channel_id != channel || grant.epoch != epoch || !grant.read || !grant.post
                {
                    return Err(Denied);
                }
                let home = TenantId::parse(&grant.identity.home_tenant_id).map_err(|_| Denied)?;
                let (_, runtime) =
                    self.bridge
                        .tenants
                        .authentication_runtime(&home)
                        .map_err(|e| match e {
                            AccessError::Denied => Denied,
                            AccessError::Unavailable => Unavailable,
                        })?;
                let registry = Registry::open(&runtime).map_err(|_| Unavailable)?;
                let agent = registry
                    .candidate_by_id(&grant.identity.agent_id)
                    .map_err(map)?;
                if agent.owner != grant.identity.owner_principal_id
                    || agent.membership != grant.identity.owner_membership_id
                    || !agent.capabilities.iter().any(|c| c == "channel.post")
                {
                    return Err(Denied);
                }
                self.membership(
                    home.as_str(),
                    &grant.identity.owner_principal_id,
                    &grant.identity.owner_membership_id,
                )?;
                self.membership(
                    host.id().as_str(),
                    &grant.issuer_principal_id,
                    &grant.issuer_membership_id,
                )?;
                host.guest_validate(&GuestPrincipal {
                    identity: grant.identity,
                    grant_id: grant.id,
                    epoch,
                })
                .map_err(map)?;
                Ok(())
            }
            "human" => {
                let grant = host.human_guest_grant_record(grant_id).map_err(map)?;
                if grant.channel_id != channel || grant.epoch != epoch || !grant.read || !grant.post
                {
                    return Err(Denied);
                }
                self.membership(
                    &grant.identity.home_tenant_id,
                    &grant.identity.principal_id,
                    &grant.identity.membership_id,
                )?;
                self.membership(
                    host.id().as_str(),
                    &grant.issuer_principal_id,
                    &grant.issuer_membership_id,
                )?;
                host.human_guest_validate(&HumanGuestPrincipal {
                    identity: grant.identity,
                    grant_id: grant.id,
                    epoch,
                })
                .map_err(map)?;
                Ok(())
            }
            _ => Err(Denied),
        }
    }
}
impl DirectStore for HostDirectStore {
    fn send(
        &self,
        runtime: &TenantRuntime,
        actor: &ChatActor,
        binding: &Binding,
        key: &str,
        body: &str,
        model_selection: Option<&str>,
        consent: &PublicConsent,
    ) -> Result<Accepted> {
        let available = self
            .configured
            .get(&binding.tenant, &binding.channel)
            .filter(|c| c.binding == *binding)
            .is_some_and(|c| c.availability.get() == Availability::Ready);
        if !available {
            return Err(Error::Conflict);
        }
        let configured_binding = self.binding(binding, runtime, actor)?;
        let choices = configured_binding.model_choices();
        self.execute(runtime, actor, binding, |coordinator, owner, business| {
            // A retry is tied to the original durable pin, even if the caller's
            // current selection or the Host allowlist has since changed.
            let selected_binding = match coordinator.direct_request(&binding.channel, &binding.agent, owner, key) {
                Ok((receipt, _)) => {
                    let scope = coordinator.run_scope(&receipt.run_id)?;
                    let (provider, revision) = scope.model_ref.split_once('\0').ok_or(Error::Conflict)?;
                    let mut original = binding.clone();
                    original.model_ref = provider.to_owned();
                    original.model_config_revision = revision.to_owned();
                    original
                }
                Err(Error::NotFound) => match model_selection {
                    None => binding.clone(),
                    Some(id) => choices.iter().find_map(|(candidate, selected)| (candidate == id).then(|| selected.binding())).ok_or(Error::NotFound)?,
                },
                Err(error) => return Err(error),
            };
            let consent = DirectConsent {
                channel_id: binding.channel.clone(),
                actions: consent.actions.clone(),
                thread_ids: consent.thread_ids.clone(),
            };
            let receipt = orchestration::direct_send(
                coordinator,
                &selected_binding,
                owner,
                business,
                key,
                body,
                &consent,
            )?;
            Ok(Accepted {
                message_id: receipt.message_id.to_string(),
                run_id: receipt.run_id,
            })
        })
    }
    fn messages(
        &self,
        runtime: &TenantRuntime,
        actor: &ChatActor,
        binding: &Binding,
        after: i64,
        limit: u32,
    ) -> Result<Vec<VisibleMessage>> {
        self.execute(runtime, actor, binding, |coordinator, owner, business| {
            orchestration::direct_list(coordinator, binding, owner, business, after, limit)?
                .into_iter()
                .map(|m| {
                    let role = match m.role.as_str() {
                        "user" => VisibleRole::User,
                        "assistant" => VisibleRole::Assistant,
                        _ => return Err(Error::Conflict),
                    };
                    Ok(VisibleMessage {
                        id: m.id.to_string(),
                        run_id: m.run,
                        role,
                        body: m.text,
                    })
                })
                .collect()
        })
    }
    fn recent(
        &self,
        runtime: &TenantRuntime,
        actor: &ChatActor,
        binding: &Binding,
        before: Option<i64>,
        limit: u32,
    ) -> Result<Vec<VisibleMessage>> {
        self.execute(runtime, actor, binding, |coordinator, owner, business| {
            orchestration::direct_recent(coordinator, binding, owner, business, before, limit)?
                .into_iter()
                .map(|m| {
                    let role = match m.role.as_str() {
                        "user" => VisibleRole::User,
                        "assistant" => VisibleRole::Assistant,
                        _ => return Err(Error::Conflict),
                    };
                    Ok(VisibleMessage {
                        id: m.id.to_string(),
                        run_id: m.run,
                        role,
                        body: m.text,
                    })
                })
                .collect()
        })
    }
    fn request(
        &self,
        runtime: &TenantRuntime,
        actor: &ChatActor,
        binding: &Binding,
        request_id: &str,
    ) -> Result<RequestReceipt> {
        self.execute(runtime, actor, binding, |coordinator, owner, business| {
            let (receipt, status) = orchestration::direct_lookup_request(
                coordinator,
                binding,
                owner,
                business,
                request_id,
            )?;
            Ok(RequestReceipt {
                message_id: receipt.message_id.to_string(),
                run_id: receipt.run_id,
                status: map_status(&status)?,
                blocked_reason: blocked_reason(&status),
            })
        })
    }
    fn cancel(&self, runtime: &TenantRuntime, actor: &ChatActor, binding: &Binding, run_id: &str) -> Result<Run> {
        self.binding(binding, runtime, actor)?;
        let owner = DirectOwner { principal: actor.owner_principal_id.clone(), member_instance: actor.membership_instance.clone() };
        let mut coordinator = Coordinator::open(runtime)?;
        let scope = coordinator.run_scope(run_id)?;
        if coordinator.direct_owner(run_id)?.as_ref() != Some(&owner)
            || scope.channel != binding.channel || scope.agent != binding.agent {
            return Err(Error::NotFound);
        }
        coordinator.cancel(run_id)?;
        let raw_status = coordinator.status(run_id)?;
        Ok(Run { id: run_id.into(), status: map_status(&raw_status)?, blocked_reason: blocked_reason(&raw_status), effects: effects(&coordinator, run_id)? })
    }
    fn run(
        &self,
        runtime: &TenantRuntime,
        actor: &ChatActor,
        binding: &Binding,
        run_id: &str,
    ) -> Result<Run> {
        self.execute(runtime, actor, binding, |coordinator, owner, business| {
            let raw_status = orchestration::direct_status(
                coordinator,
                binding,
                owner,
                business,
                run_id,
            )?;
            let status = map_status(&raw_status)?;
            Ok(Run {
                id: run_id.into(),
                status,
                blocked_reason: blocked_reason(&raw_status),
                effects: effects(coordinator, run_id)?,
            })
        })
    }
}

fn effects(
    coordinator: &Coordinator,
    run: &str,
) -> Result<Vec<pharos_server::superagent_surface::Effect>> {
    coordinator
        .effect_records(run)?
        .into_iter()
        .map(|(operation, tool, state, receipt)| {
            pharos_server::superagent_surface::Effect::from_record(operation, tool, state, receipt)
        })
        .collect()
}

fn blocked_reason(value: &str) -> Option<&'static str> {
    match value { "blocked_scope" => Some("scope_mismatch"), "blocked_retry" => Some("retry_pending"), _ => None }
}
fn map_status(value: &str) -> Result<RunStatus> {
    match value {
        "ready" => Ok(RunStatus::Accepted),
        "blocked_scope" | "blocked_retry" => Ok(RunStatus::Blocked),
        "running" | "modeling" => Ok(RunStatus::Running),
        "waiting" => Ok(RunStatus::Waiting),
        "complete" => Ok(RunStatus::Completed),
        "model_error" | "budget" | "expired" => Ok(RunStatus::Failed),
        "cancelled" => Ok(RunStatus::Cancelled),
        "unknown" | "cancelled_unknown" | "expired_unknown" => Ok(RunStatus::Uncertain),
        _ => Err(Error::Conflict),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker::SecretRef;
    use better_auth::integrations::axum::AxumIntegration;
    use pharos_server::{
        TenantId,
        agents::{Authority, User},
        bootstrap::{BootstrapOwner, initialize_new, open_ready},
        identity::build_auth,
    };
    use std::os::unix::fs::PermissionsExt;
    async fn capture(
        out: &mut Vec<serde_json::Value>,
        operation: &str,
        request: Option<serde_json::Value>,
        response: reqwest::Response,
    ) -> (reqwest::StatusCode, serde_json::Value) {
        let status = response.status();
        let cache = response
            .headers()
            .get("cache-control")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        assert_eq!(
            cache.as_deref(),
            Some("no-store"),
            "{operation} cache policy"
        );
        let original: serde_json::Value = response.json().await.expect("JSON response");
        let mut redacted = original.clone();
        if let Some(messages) = redacted.get_mut("messages").and_then(|v| v.as_array_mut()) {
            for message in messages {
                if message.get("body").is_some() {
                    message["body"] = serde_json::json!("synthetic message");
                }
            }
        }
        out.push(serde_json::json!({"operationId":operation,"status":status.as_u16(),"cacheControl":cache,"request":request,"response":redacted}));
        (status, original)
    }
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
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn guest_grant_verifier_uses_live_two_tenant_authorities() {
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
            .header(header::COOKIE, cookie)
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
        let (agent, _token) = registry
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
        let guest_principal = pharos_server::guest_channel::GuestPrincipal {
            identity: identity.clone(),
            grant_id: grant.id.clone(),
            epoch: grant.epoch,
        };
        let message = host_rt
            .guest_send(
                &guest_principal,
                None,
                "guest event",
                None,
                "source-message",
            )
            .unwrap();
        let event = store
            .pending_events(&actor, &channel, 100)
            .unwrap()
            .into_iter()
            .find(|event| {
                event.kind == "guest_channel_message_posted" && event.entity_id == message.id
            })
            .unwrap();
        let origin = orchestration::GuestEventOrigin {
            sequence: event.sequence,
            channel: channel.clone(),
            kind: event.kind,
            entity: event.entity_id,
            subject_kind: "agent".into(),
            grant_id: grant.id.clone(),
            grant_epoch: grant.epoch,
        };
        let binding = Binding {
            tenant: host_id.as_str().into(),
            channel: channel.clone(),
            principal: principal.clone(),
            member_instance: actor.membership_instance.clone(),
            agent: "host-agent".into(),
            model_ref: "synthetic".into(),
            model_config_revision: "synthetic".into(),
            max_steps: 1,
            max_tools: 1,
            budget_ms: 1000,
            human_input_allow_members: false,
            human_input_max_wait_seconds: 86400,
        };
        let verifier = GuestSourceVerifier {
            bridge: Arc::new(IdentityTenantBridge {
                sessions: BetterAuthSessions(auth),
                tenants: handles.tenants,
            }),
        };
        tokio::task::spawn_blocking(move || {
            assert!(matches!(
                verifier.authorize(&binding, &origin),
                orchestration::GuestAuthorization::Allowed
            ));
            let mut forged = origin.clone();
            forged.entity = "other-message".into();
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
                    .check_grant_identity(
                        &host_rt,
                        "other-channel",
                        "agent",
                        &grant.id,
                        grant.epoch
                    )
                    .is_err()
            );
            assert!(
                verifier
                    .check_grant_identity(&host_rt, &channel, "agent", &grant.id, grant.epoch + 1)
                    .is_err()
            );
            host_rt
                .guest_revoke(&actor, &grant.id, grant.epoch)
                .unwrap();
            assert!(matches!(
                verifier.authorize(&binding, &origin),
                orchestration::GuestAuthorization::Denied
            ));
            assert!(
                verifier
                    .check_grant_identity(&host_rt, &channel, "agent", &grant.id, grant.epoch)
                    .is_err()
            );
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
        server.abort();
    }

    struct RevocationProbeModel {
        sink: Option<pharos_server::superagent::TextSink>,
        release: Arc<std::sync::atomic::AtomicBool>,
        emitted: Arc<std::sync::atomic::AtomicBool>,
    }
    impl pharos_server::superagent::ModelPort for RevocationProbeModel {
        fn set_text_sink(&mut self, sink: Option<pharos_server::superagent::TextSink>) { self.sink = sink; }
        fn turn(&mut self, _: &pharos_server::superagent::Scope, history: &[String]) -> std::result::Result<pharos_server::superagent::Turn, String> {
            if history.iter().any(|entry| entry.contains("revocation-fixture-marker")) {
                let sink = self.sink.as_ref().ok_or("missing sink")?;
                sink("before-revocation");
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
                while !self.release.load(std::sync::atomic::Ordering::Acquire) {
                    if std::time::Instant::now() > deadline { return Err("test gate timeout".into()); }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                sink("after-revocation-sentinel");
                self.emitted.store(true, std::sync::atomic::Ordering::Release);
                std::thread::sleep(std::time::Duration::from_millis(300));
            }
            Ok(pharos_server::superagent::Turn { message: pharos_server::superagent::rig_adapter::assistant_message("synthetic done")?, calls: vec![] })
        }
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn persisted_wake_reopens_and_rejects_other_membership() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let root = dir.path().join("root");
        let host = crate::HostConfig::new("https://pharos.constpi.com").unwrap();
        let secret = "synthetic-test-secret-32-bytes-long";
        let status = initialize_new(
            &root,
            crate::auth_config(secret.into(), &host),
            BootstrapOwner {
                email: "owner@example.test",
                name: "Owner",
                password: "SyntheticPassword123!",
                organization_name: "Fixture",
                organization_slug: "fixture",
            },
        )
        .await
        .unwrap();
        let h = open_ready(&root).await.unwrap();
        let tenant = status.tenant_id.unwrap();
        let principal = status.owner_id.unwrap();
        let tid = TenantId::parse(&tenant).unwrap();
        let membership = h.tenants.membership_id(&principal, &tid).await.unwrap();
        let (_, runtime) = h.tenants.resolve(&principal, &tid).await.unwrap();
        let chat = runtime.collaboration().unwrap();
        let mut registry = Registry::open(&runtime).unwrap();
        let authority = FixtureAuthority {
            tenant: tenant.clone(),
            owner: principal.clone(),
            membership: membership.clone(),
        };
        let expires = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
            + 600;
        let (agent, token) = registry
            .register(
                &authority,
                &User {
                    principal: &principal,
                    membership: &membership,
                },
                "Agent",
                None,
                None,
                expires,
                &["channel.read".into(), "channel.post".into()],
            )
            .unwrap();
        let user = ChatActor {
            kind: ChatActorKind::User,
            actor_id: principal.clone(),
            owner_principal_id: principal.clone(),
            membership_instance: membership.clone(),
            session_ref: None,
        };
        let agent_actor = ChatActor {
            kind: ChatActorKind::Agent,
            actor_id: agent.id.clone(),
            owner_principal_id: principal.clone(),
            membership_instance: membership.clone(),
            session_ref: None,
        };
        let channel = chat.create_channel(&user, "channel", "Fixture").unwrap();
        chat.set_member(&user, &channel.channel_id, &agent_actor, "member", true)
            .unwrap();
        let token_file = dir.path().join("agent-token");
        std::fs::write(&token_file, token).unwrap();
        std::fs::set_permissions(&token_file, std::fs::Permissions::from_mode(0o600)).unwrap();
        let binding = WorkerBinding { allowed_models: vec!["alternate".into()],
            tenant: tenant.clone(),
            channel: channel.channel_id,
            principal: principal.clone(),
            member_instance: membership.clone(),
            agent: agent.id,
            model_ref: "opencode-go".into(),
            model: "synthetic".into(),
            instructions: "synthetic".into(),
            max_steps: 2,
            max_tools: 2,
            budget_ms: 60000,
            human_input_allow_members: false,
            human_input_max_wait_seconds: 86400,
            agent_secret: SecretRef::File {
                path: token_file.to_str().unwrap().into(),
            },
            model_secret: SecretRef::File {
                path: token_file.to_str().unwrap().into(),
            },
        };
        Coordinator::open(&runtime).unwrap();
        let auth = build_auth(crate::auth_config(secret.into(), &host), &h.identity)
            .await
            .unwrap();
        let bridge = Arc::new(IdentityTenantBridge {
            sessions: BetterAuthSessions(auth),
            tenants: h.tenants,
        });
        let config = WorkerConfig {
            version: 1,
            enabled: true,
            poll_seconds: 1,
            bindings: vec![binding.clone()],
            subscriptions: vec![],
            feedback_bindings: vec![],
            product_feedback_bindings: vec![],
        };
        let live = pharos_server::superagent_surface::LiveAvailability::new(Availability::Ready);
        let configured =
            ConfiguredAgents::new(vec![pharos_server::superagent_surface::ConfiguredAgent {
                binding: binding.binding(),
                model: Some(binding.model.clone()),
                model_choices: binding.model_choices().into_iter().map(|(id, choice)| (id, choice.model)).collect(),
                availability: live.clone(),
            }])
            .unwrap();
        let surface = HostDirectStore::new(bridge, config.clone(), configured).unwrap();
        let work = binding.binding();
        let consent = PublicConsent {
            actions: ["create_thread", "create_task", "publish_message", "dispatch_task"].map(str::to_owned).to_vec(),
            thread_ids: vec![],
        };
        let first = surface
            .send(&runtime, &user, &work, "request", "hello", None, &consent)
            .unwrap();
        let recovered = surface.request(&runtime, &user, &work, "request").unwrap();
        assert_eq!(recovered.message_id, first.message_id);
        assert_eq!(recovered.run_id, first.run_id);
        let second = surface
            .send(&runtime, &user, &work, "request", "hello", None, &consent)
            .unwrap();
        assert_eq!(first, second);
        assert!(matches!(
            surface.send(&runtime, &user, &work, "request", "different", None, &consent),
            Err(Error::Conflict)
        ));
        let messages = surface.messages(&runtime, &user, &work, 0, 10).unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].body, "hello");
        assert_eq!(
            surface
                .run(&runtime, &user, &work, &first.run_id)
                .unwrap()
                .status,
            RunStatus::Accepted
        );
        let mut stranger = user.clone();
        stranger.membership_instance = "other-membership".into();
        assert!(matches!(surface.cancel(&runtime, &stranger, &work, &first.run_id), Err(Error::NotFound)));
        assert_eq!(surface.cancel(&runtime, &user, &work, &first.run_id).unwrap().status, RunStatus::Cancelled);
        assert!(matches!(surface.cancel(&runtime, &user, &work, &first.run_id), Err(Error::Conflict)));
        let choices = binding.model_choices();
        assert!(matches!(surface.send(&runtime, &user, &work, "bad-choice", "x", Some("not-allowed"), &consent), Err(Error::NotFound)));
        let second_run = surface
            .send(&runtime, &user, &work, "request-two", "second", Some(&choices[1].0), &consent)
            .unwrap();
        let scope = Coordinator::open(&runtime).unwrap().run_scope(&second_run.run_id).unwrap();
        let selected = choices[1].1.binding();
        assert_eq!(scope.model_ref, format!("{}\0{}", selected.model_ref, selected.model_config_revision));
        let replay = surface.send(&runtime, &user, &work, "request-two", "second", Some(&choices[0].0), &consent).unwrap();
        assert_eq!(replay, second_run);
        struct ModelProbe { pin: Option<String>, history: Vec<String> }
        impl pharos_server::superagent::ModelPort for ModelProbe {
            fn turn(&mut self, scope: &pharos_server::superagent::Scope, history: &[String]) -> std::result::Result<pharos_server::superagent::Turn, String> {
                self.pin = Some(scope.model_ref.clone());
                self.history = history.to_vec();
                Err("synthetic provider failure".into())
            }
        }
        let mut probe = ModelProbe { pin: None, history: vec![] };
        let _ = choices[1].1.run_ready(surface.bridge.clone(), &mut probe);
        assert_eq!(probe.pin.as_deref(), Some(scope.model_ref.as_str()));
        assert!(probe.history.iter().any(|message| message.contains("hello")));
        let third_run = surface
            .send(&runtime, &user, &work, "request-three", "third", None, &consent)
            .unwrap();
        Coordinator::open(&runtime)
            .unwrap()
            .cancel(&third_run.run_id)
            .unwrap();
        let recent = surface.recent(&runtime, &user, &work, None, 2).unwrap();
        assert_eq!(
            recent.iter().map(|m| m.body.as_str()).collect::<Vec<_>>(),
            vec!["second", "third"]
        );
        let previous = surface
            .recent(
                &runtime,
                &user,
                &work,
                Some(recent[0].id.parse().unwrap()),
                2,
            )
            .unwrap();
        assert_eq!(
            previous.iter().map(|m| m.body.as_str()).collect::<Vec<_>>(),
            vec!["hello"]
        );
        assert!(
            surface
                .recent(&runtime, &user, &work, Some(999999), 2)
                .is_err()
        );
        live.set(Availability::Unavailable);
        assert!(
            surface
                .send(&runtime, &user, &work, "after-stop", "hello", None, &consent)
                .is_err()
        );
        assert_eq!(
            surface
                .request(&runtime, &user, &work, "request")
                .unwrap()
                .run_id,
            first.run_id
        );
        live.set(Availability::Ready);
        let mut removed = user.clone();
        removed.membership_instance = "other-membership".into();
        assert!(
            surface
                .request(&runtime, &removed, &work, "request")
                .is_err()
        );
        assert!(surface.messages(&runtime, &removed, &work, 0, 10).is_err());
        assert!(
            surface
                .run(&runtime, &removed, &work, &first.run_id)
                .is_err()
        );
        assert!(
            surface
                .send(&runtime, &removed, &work, "other", "hello", None, &consent)
                .is_err()
        );
        let removed_profile_run = surface.send(&runtime, &user, &work, "removed-profile", "pending", Some(&choices[1].0), &consent).unwrap();
        // Simulate a process stopping with the alternate run active; exclusive
        // startup recovery must preserve its pin and block it when removed.
        Coordinator::open(&runtime).unwrap().acquire(&removed_profile_run.run_id).unwrap();
        let mut no_alternate = binding.clone();
        no_alternate.allowed_models.clear();
        let lease = Arc::new(crate::worker_lease::WorkerLease::acquire(dir.path()).unwrap());
        no_alternate.recover_exclusive_startup(surface.bridge.clone(), lease).unwrap();
        assert_eq!(surface.run(&runtime, &user, &work, &removed_profile_run.run_id).unwrap().status, RunStatus::Blocked);
        assert!(surface.run(&runtime, &removed, &work, &removed_profile_run.run_id).is_err());
        surface.cancel(&runtime, &user, &work, &removed_profile_run.run_id).unwrap();
        let interrupted = surface.send(&runtime, &user, &work, "model-interrupted", "pending", Some(&choices[1].0), &consent).unwrap();
        let mut coordinator = Coordinator::open(&runtime).unwrap();
        let old_lease = coordinator.acquire(&interrupted.run_id).unwrap();
        drop(coordinator);
        // Simulate process loss after dispatch but before the model response was saved.
        runtime.open_database().unwrap().execute("UPDATE sa_run SET status='modeling' WHERE id=?1", [&interrupted.run_id]).unwrap();
        let lease = Arc::new(crate::worker_lease::WorkerLease::acquire(dir.path()).unwrap());
        binding.recover_exclusive_startup(surface.bridge.clone(), lease).unwrap();
        assert_eq!(surface.run(&runtime, &user, &work, &interrupted.run_id).unwrap().status, RunStatus::Uncertain);
        assert!(surface.run(&runtime, &removed, &work, &interrupted.run_id).is_err());
        let mut no_replay = ModelProbe { pin: None, history: vec![] };
        let _ = choices[1].1.run_ready(surface.bridge.clone(), &mut no_replay);
        assert!(no_replay.pin.is_none());
        assert!(Coordinator::open(&runtime).unwrap().run_turn(&old_lease, &mut no_replay).is_err());
        assert_eq!(surface.cancel(&runtime, &user, &work, &interrupted.run_id).unwrap().status, RunStatus::Cancelled);
        let web = dir.path().join("web");
        std::fs::create_dir(&web).unwrap();
        std::fs::write(web.join("index.html"), "fixture").unwrap();
        let mut host_config = host.clone();
        host_config.worker = Some(config);
        let revocation_release = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let revocation_emitted = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let factory_release = revocation_release.clone(); let factory_emitted = revocation_emitted.clone();
        host_config.test_model_factory = Some(Arc::new(move |_, _| Ok(crate::worker::TestModel(Box::new(RevocationProbeModel { sink:None, release:factory_release.clone(), emitted:factory_emitted.clone() })))));
        let stopped = host_config.worker_cancelled.clone();
        let app = crate::router(root, web, secret.into(), host_config)
            .await
            .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let client = reqwest::Client::new();
        let sign = |email: &str| {
            client
                .post(format!("{base}/auth/sign-in/email"))
                .header("host", "pharos.constpi.com")
                .header("origin", "https://pharos.constpi.com")
                .json(&serde_json::json!({"email":email,"password":"SyntheticPassword123!"}))
        };
        let login = sign("owner@example.test").send().await.unwrap();
        assert_eq!(login.status(), 200);
        let alice = login.headers()["set-cookie"]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned();
        let alice_body: serde_json::Value = login.json().await.unwrap();
        assert_eq!(alice_body["user"]["id"], principal);
        let prefix = format!("{base}/api/v1/tenants/{tenant}");
        let invitation = client
            .post(format!("{prefix}/invitations"))
            .header("host", "pharos.constpi.com")
            .header("origin", "https://pharos.constpi.com")
            .header("cookie", &alice)
            .json(&serde_json::json!({"email":"bob@example.test","role":"member"}))
            .send()
            .await
            .unwrap();
        assert_eq!(invitation.status(), 200);
        let invitation: serde_json::Value = invitation.json().await.unwrap();
        let token = invitation["acceptLink"]
            .as_str()
            .unwrap()
            .split("#token=")
            .nth(1)
            .unwrap();
        let accept = client
            .post(format!("{base}/api/v1/invitations/accept"))
            .header("host", "pharos.constpi.com")
            .header("origin", "https://pharos.constpi.com")
            .json(
                &serde_json::json!({"token":token,"name":"Bob","password":"SyntheticPassword123!"}),
            )
            .send()
            .await
            .unwrap();
        assert_eq!(accept.status(), 200);
        let login = sign("bob@example.test").send().await.unwrap();
        assert_eq!(login.status(), 200);
        let bob = login.headers()["set-cookie"]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned();
        let body: serde_json::Value = login.json().await.unwrap();
        let bob_id = body["user"]["id"].as_str().unwrap();
        let member = client
            .put(format!(
                "{prefix}/channels/{}/members/{bob_id}",
                work.channel
            ))
            .header("host", "pharos.constpi.com")
            .header("origin", "https://pharos.constpi.com")
            .header("cookie", &alice)
            .json(&serde_json::json!({"role":"member"}))
            .send()
            .await
            .unwrap();
        assert_eq!(member.status(), 200);
        let settings_url = format!("{base}/api/v1/tenants/{tenant}/superagents/settings");
        let get_settings = |cookie: &str| client.get(&settings_url).header("host", "pharos.constpi.com").header("cookie", cookie);
        let patch_settings = |cookie: &str| client.patch(&settings_url).header("host", "pharos.constpi.com").header("origin", "https://pharos.constpi.com").header("cookie", cookie);
        assert_eq!(get_settings(&alice).send().await.unwrap().json::<serde_json::Value>().await.unwrap()["contextCompressionPercent"], 85);
        let saved = patch_settings(&alice).json(&serde_json::json!({"contextCompressionPercent":40})).send().await.unwrap();
        assert_eq!(saved.status(), 200);
        assert_eq!(saved.headers()["cache-control"], "no-store");
        assert_eq!(saved.json::<serde_json::Value>().await.unwrap()["contextCompressionPercent"], 40);
        let human_bearer = alice_body["token"].as_str().unwrap();
        assert_eq!(client.get(&settings_url).header("host", "pharos.constpi.com").bearer_auth(human_bearer).send().await.unwrap().json::<serde_json::Value>().await.unwrap()["contextCompressionPercent"], 40);
        assert_eq!(client.patch(&settings_url).header("host", "pharos.constpi.com").bearer_auth(human_bearer).json(&serde_json::json!({"contextCompressionPercent":40})).send().await.unwrap().status(), 200);
        assert_eq!(client.patch(&settings_url).header("host", "pharos.constpi.com").bearer_auth(human_bearer).header("origin", "https://evil.example").json(&serde_json::json!({"contextCompressionPercent":50})).send().await.unwrap().status(), 403);
        for token in ["phn1_synthetic", "pha1_synthetic"] {
            assert_eq!(client.get(&settings_url).header("host", "pharos.constpi.com").bearer_auth(token).send().await.unwrap().status(), 401);
        }
        assert_eq!(get_settings(&alice).send().await.unwrap().json::<serde_json::Value>().await.unwrap()["contextCompressionPercent"], 40);
        assert_eq!(get_settings(&bob).send().await.unwrap().json::<serde_json::Value>().await.unwrap()["contextCompressionPercent"], 85);
        for invalid in [
            serde_json::json!({}), serde_json::json!({"contextCompressionPercent":0}),
            serde_json::json!({"contextCompressionPercent":101}), serde_json::json!({"contextCompressionPercent":40.5}),
            serde_json::json!({"contextCompressionPercent":"40"}), serde_json::json!({"contextCompressionPercent":40,"principal":"bob"}),
        ] {
            assert_eq!(patch_settings(&alice).json(&invalid).send().await.unwrap().status(), 400, "{invalid}");
        }
        assert_eq!(client.patch(&settings_url).header("host", "pharos.constpi.com").header("cookie", &alice).json(&serde_json::json!({"contextCompressionPercent":50})).send().await.unwrap().status(), 403);
        assert_eq!(client.patch(&settings_url).header("host", "pharos.constpi.com").header("cookie", &alice).header("origin", "https://evil.example").json(&serde_json::json!({"contextCompressionPercent":50})).send().await.unwrap().status(), 403);
        assert_eq!(client.get(&settings_url).header("host", "pharos.constpi.com").send().await.unwrap().status(), 401);
        assert_eq!(client.get(&settings_url).header("host", "pharos.constpi.com").header("cookie", &alice).header("authorization", "Bearer synthetic").send().await.unwrap().status(), 401);
        assert_eq!(client.get(format!("{base}/api/v1/tenants/foreign/superagents/settings")).header("host", "pharos.constpi.com").header("cookie", &alice).send().await.unwrap().status(), 403);
        assert_eq!(patch_settings(&bob).json(&serde_json::json!({"contextCompressionPercent":65})).send().await.unwrap().status(), 200);
        assert_eq!(get_settings(&alice).send().await.unwrap().json::<serde_json::Value>().await.unwrap()["contextCompressionPercent"], 40);
        assert_eq!(patch_settings(&alice).json(&serde_json::json!({"contextCompressionPercent":null})).send().await.unwrap().json::<serde_json::Value>().await.unwrap()["contextCompressionPercent"], 85);
        let probe = surface
            .send(&runtime, &user, &work, "pre-http", "probe", None, &consent)
            .expect("local direct probe after invitation");
        Coordinator::open(&runtime)
            .unwrap()
            .cancel(&probe.run_id)
            .unwrap();
        // A cancelled direct run supplies a stable owner scope for synthetic
        // persisted statistics; no model or worker is involved in this fixture.
        let breakdown = serde_json::json!({"method":"serializedUtf8BytesDiv4V1","serializedBytes":80,"estimatedTokens":20,"parts":[{"kind":"chatHistory","serializedBytes":80,"estimatedTokens":20,"itemCount":2}]});
        let snapshot_id = format!("internal-compact:{}", probe.run_id);
        let event = serde_json::json!({"runId":probe.run_id,"state":"complete","trigger":"manual","requestedAtMs":100,"finishedAtMs":200,"throughSequence":3,"before":{"messageCount":2,"serializedBytes":80,"estimatedTokens":20,"tokenEstimateMethod":"serialized_bytes_div_4"},"after":{"messageCount":1,"serializedBytes":40,"estimatedTokens":10,"tokenEstimateMethod":"serialized_bytes_div_4"},"summaryId":snapshot_id,"summaryBytes":15,"errorCode":null});
        let usage = serde_json::json!({"runId":probe.run_id,"observedAtMs":123,"usage":{"inputTokens":25,"outputTokens":5,"totalTokens":90,"contextWindow":100,"modelId":"fixture-model","contextWindowSource":"catalog"},"requestContext":breakdown});
        let db = runtime.open_database().unwrap();
        db.execute("INSERT INTO sa_note(channel,id,body,source) VALUES(?1,'internal:model-usage',?2,'internal-model-usage')", rusqlite::params![work.channel, usage.to_string()]).unwrap();
        let event_id = format!("internal-compact-event:{}", probe.run_id);
        db.execute("INSERT INTO sa_note(channel,id,body,source) VALUES(?1,?2,?3,'internal-compact-event')", rusqlite::params![work.channel, event_id, event.to_string()]).unwrap();
        let snapshot = serde_json::json!({"through":3,"summary":"private summary"});
        db.execute("INSERT INTO sa_note(channel,id,body,source) VALUES(?1,?2,?3,'internal-compact')", rusqlite::params![work.channel, snapshot_id, snapshot.to_string()]).unwrap();
        let mut receipts = Vec::new();
        let list = client
            .get(format!("{prefix}/superagents"))
            .header("host", "pharos.constpi.com")
            .header("cookie", &alice)
            .send()
            .await
            .unwrap();
        let (status, list) = capture(&mut receipts, "listServerSuperAgents", None, list).await;
        assert_eq!(status, 200);
        assert!(!list["superagents"].as_array().unwrap().is_empty());
        let desk = format!("{prefix}/channels/{}/superagent", work.channel);
        // A private cancelled run may be read only by its original owner. The
        // terminal event closes without starting or repeating a model call.
        let stream_url = format!("{desk}/runs/{}/stream", probe.run_id);
        assert_eq!(client.get(&stream_url).header("host", "pharos.constpi.com").send().await.unwrap().status(), 401);
        assert_eq!(client.get(&stream_url).header("host", "pharos.constpi.com").header("cookie", &bob).send().await.unwrap().status(), 404);
        let stream = client.get(&stream_url).header("host", "pharos.constpi.com").header("cookie", &alice).send().await.unwrap();
        assert_eq!(stream.status(), 200);
        assert_eq!(stream.headers()["content-type"], "text/event-stream");
        let events = tokio::time::timeout(std::time::Duration::from_secs(3), stream.text()).await.unwrap().unwrap();
        assert!(events.contains("event: terminal"));
        assert!(!events.contains("event: partial"));

        let metadata = client
            .get(&desk)
            .header("host", "pharos.constpi.com")
            .header("cookie", &alice)
            .send()
            .await
            .unwrap();
        let (metadata_status, metadata_body) =
            capture(&mut receipts, "getServerSuperAgent", None, metadata).await;
        assert_eq!(metadata_status, 200, "GET desk: {metadata_body}");
        assert!(metadata_body["superagent"]["agentId"].is_string());
        let context = client
            .get(format!("{desk}/status"))
            .header("host", "pharos.constpi.com")
            .header("cookie", &alice)
            .send().await.unwrap();
        assert_eq!(context.status(), 200);
        assert_eq!(context.headers()["cache-control"], "no-store");
        let context: serde_json::Value = context.json().await.unwrap();
        assert_eq!(context["channelId"], work.channel);
        assert_eq!(context["compactionSupported"], true);
        assert_eq!(context["contextBasis"], "lastRequestInputTokens");
        assert_eq!(context["contextWindow"], 100);
        assert_eq!(context["contextPercent"], 25);
        assert_eq!(context["lastUsage"]["observedAtMs"], 123);
        assert_eq!(context["lastUsage"]["usage"], usage["usage"]);
        assert_eq!(context["contextBreakdown"], usage["requestContext"]);
        assert_eq!(context["lastCompaction"], event);
        assert_eq!(context["compactionState"], "complete");
        let compact_view = client.get(format!("{desk}/compact")).header("host", "pharos.constpi.com").header("cookie", &alice).send().await.unwrap();
        assert_eq!(compact_view.status(), 200);
        assert_eq!(compact_view.headers()["cache-control"], "no-store");
        let compact_view: serde_json::Value = compact_view.json().await.unwrap();
        assert_eq!(compact_view, serde_json::json!({"lastCompaction":event,"summary":"private summary"}));
        let other_owner = client.get(format!("{desk}/status"))
            .header("host", "pharos.constpi.com").header("cookie", &bob).send().await.unwrap();
        assert_eq!(other_owner.status(), 200);
        let other_owner: serde_json::Value = other_owner.json().await.unwrap();
        assert!(other_owner["lastUsage"].is_null());
        assert!(other_owner["contextBreakdown"].is_null());
        assert!(other_owner["lastCompaction"].is_null());
        let other_view = client.get(format!("{desk}/compact")).header("host", "pharos.constpi.com").header("cookie", &bob).send().await.unwrap();
        assert_eq!(other_view.status(), 200);
        assert_eq!(other_view.json::<serde_json::Value>().await.unwrap(), serde_json::json!({"lastCompaction":null,"summary":null}));
        let anonymous = client.get(format!("{desk}/status"))
            .header("host", "pharos.constpi.com").send().await.unwrap();
        assert_eq!(anonymous.status(), 401);
        let foreign = client.get(format!("{base}/api/v1/tenants/foreign/channels/{}/superagent/status", work.channel))
            .header("host", "pharos.constpi.com").header("cookie", &alice).send().await.unwrap();
        assert!(matches!(foreign.status().as_u16(), 403 | 404));
        let anonymous_compact = client.get(format!("{desk}/compact")).header("host", "pharos.constpi.com").send().await.unwrap();
        assert_eq!(anonymous_compact.status(), 401);
        let foreign_compact = client.get(format!("{base}/api/v1/tenants/foreign/channels/{}/superagent/compact", work.channel)).header("host", "pharos.constpi.com").header("cookie", &alice).send().await.unwrap();
        assert!(matches!(foreign_compact.status().as_u16(), 403 | 404));
        db.execute("DELETE FROM sa_note WHERE channel=?1 AND id='internal:model-usage' AND source='internal-model-usage'", [&work.channel]).unwrap();
        db.execute("DELETE FROM sa_note WHERE channel=?1 AND id=?2 AND source='internal-compact-event'", rusqlite::params![work.channel, event_id]).unwrap();
        db.execute("DELETE FROM sa_note WHERE channel=?1 AND id=?2 AND source='internal-compact'", rusqlite::params![work.channel, snapshot_id]).unwrap();
        for actions in [
            vec!["create_thread", "create_task", "publish_message", "dispatch_task", "dispatch_task"],
            vec!["dispatch_task"],
            vec!["create_thread", "operate_desktop"],
            vec!["create_thread", "shell.exec"],
        ] {
            let response = client.post(format!("{desk}/messages"))
                .header("host", "pharos.constpi.com")
                .header("origin", "https://pharos.constpi.com")
                .header("cookie", &alice)
                .header("idempotency-key", "invalid-consent")
                .json(&serde_json::json!({"body":"invalid consent", "consent":{"actions":actions,"threadIds":[]}}))
                .send().await.unwrap();
            assert_eq!(response.status(), 400);
        }
        let posted = client
            .post(format!("{desk}/messages"))
            .header("host", "pharos.constpi.com")
            .header("origin", "https://pharos.constpi.com")
            .header("cookie", &alice)
            .header("idempotency-key", "http-request")
            .json(&serde_json::json!({"body":"private HTTP message", "consent":{"actions":["create_thread","create_task","publish_message","dispatch_task"],"threadIds":[]}}))
            .send()
            .await
            .unwrap();
        let (status, posted) = capture(
            &mut receipts,
            "sendServerSuperAgentMessage",
            Some(serde_json::json!({"body":"synthetic message"})),
            posted,
        )
        .await;
        assert_eq!(status, 202, "POST response: {posted}");
        let recovery = client
            .get(format!("{desk}/requests/http-request"))
            .header("host", "pharos.constpi.com")
            .header("cookie", &alice)
            .send()
            .await
            .unwrap();
        let (status, recovery) =
            capture(&mut receipts, "getServerSuperAgentRequest", None, recovery).await;
        assert_eq!(status, 200);
        assert_eq!(posted["runId"], recovery["runId"]);
        assert_eq!(posted["messageId"], recovery["messageId"]);
        let run = client
            .get(format!("{desk}/runs/{}", posted["runId"].as_str().unwrap()))
            .header("host", "pharos.constpi.com")
            .header("cookie", &alice)
            .send()
            .await
            .unwrap();
        let (status, run) = capture(&mut receipts, "getServerSuperAgentRun", None, run).await;
        assert_eq!(status, 200);
        assert!(run["effects"].is_array());
        let expected = effects(
            &Coordinator::open(&runtime).unwrap(),
            posted["runId"].as_str().unwrap(),
        )
        .unwrap();
        assert_eq!(run["effects"].as_array().unwrap().len(), expected.len());
        let other_run = client
            .get(format!("{desk}/runs/{}", posted["runId"].as_str().unwrap()))
            .header("host", "pharos.constpi.com")
            .header("cookie", &bob)
            .send()
            .await
            .unwrap();
        assert_eq!(other_run.status(), 404);
        let recent = client
            .get(format!("{desk}/messages?window=latest&limit=2"))
            .header("host", "pharos.constpi.com")
            .header("cookie", &alice)
            .send()
            .await
            .unwrap();
        let (status, recent) =
            capture(&mut receipts, "listServerSuperAgentMessages", None, recent).await;
        assert_eq!(status, 200);
        let recent_messages = recent["messages"].as_array().unwrap();
        assert_eq!(recent_messages.len(), 2);
        let cursor = recent["previousCursor"].as_str().unwrap();
        assert_eq!(cursor, recent_messages[0]["id"].as_str().unwrap());
        let previous = client
            .get(format!(
                "{desk}/messages?window=latest&limit=2&before={cursor}"
            ))
            .header("host", "pharos.constpi.com")
            .header("cookie", &alice)
            .send()
            .await
            .unwrap();
        let (status, previous) = capture(
            &mut receipts,
            "listServerSuperAgentMessages",
            None,
            previous,
        )
        .await;
        assert_eq!(status, 200);
        let previous_messages = previous["messages"].as_array().unwrap();
        assert!(!previous_messages.is_empty());
        assert!(
            previous_messages
                .iter()
                .all(|m| m["id"].as_str().unwrap().parse::<i64>().unwrap()
                    < cursor.parse::<i64>().unwrap())
        );
        for (query, expected) in [
            ("window=latest&before=999999", 404),
            ("window=latest&before=0", 400),
            ("limit=0", 400),
            ("limit=101", 400),
            ("window=latest&after=1", 400),
            ("before=1", 400),
        ] {
            let invalid = client
                .get(format!("{desk}/messages?{query}"))
                .header("host", "pharos.constpi.com")
                .header("cookie", &alice)
                .send()
                .await
                .unwrap();
            let (status, _) =
                capture(&mut receipts, "listServerSuperAgentMessages", None, invalid).await;
            assert_eq!(status.as_u16(), expected, "query {query}");
        }
        for id in ["%21", &"x".repeat(129)] {
            let invalid = client
                .get(format!("{desk}/requests/{id}"))
                .header("host", "pharos.constpi.com")
                .header("cookie", &alice)
                .send()
                .await
                .unwrap();
            let (status, _) =
                capture(&mut receipts, "getServerSuperAgentRequest", None, invalid).await;
            assert_eq!(status, 400);
        }
        let invalid = client
            .post(format!("{desk}/messages"))
            .header("host", "pharos.constpi.com")
            .header("origin", "https://pharos.constpi.com")
            .header("cookie", &alice)
            .header("idempotency-key", "invalid/key")
            .json(&serde_json::json!({"body":"synthetic message"}))
            .send()
            .await
            .unwrap();
        let (status, _) = capture(
            &mut receipts,
            "sendServerSuperAgentMessage",
            Some(serde_json::json!({"body":"synthetic message"})),
            invalid,
        )
        .await;
        assert_eq!(status, 400);
        let other = client
            .get(format!("{desk}/requests/http-request"))
            .header("host", "pharos.constpi.com")
            .header("cookie", &bob)
            .send()
            .await
            .unwrap();
        assert_eq!(other.status(), 404);
        let listing = client
            .get(format!("{desk}/messages?window=latest"))
            .header("host", "pharos.constpi.com")
            .header("cookie", &bob)
            .send()
            .await
            .unwrap();
        assert_eq!(listing.status(), 200);
        let listing: serde_json::Value = listing.json().await.unwrap();
        assert!(listing["messages"].as_array().unwrap().is_empty());
        // The model is held after one public fragment until Bob's Channel
        // access has actually been removed. The next fragment must not leak.
        let revocation = client.post(format!("{desk}/messages")).header("host","pharos.constpi.com").header("origin","https://pharos.constpi.com").header("cookie",&bob).header("idempotency-key","revocation-fixture").json(&serde_json::json!({"body":"revocation-fixture-marker"})).send().await.unwrap();
        assert_eq!(revocation.status(), 202);
        let revocation:serde_json::Value=revocation.json().await.unwrap(); let revocation_run=revocation["runId"].as_str().unwrap();
        let mut stream = client.get(format!("{desk}/runs/{revocation_run}/stream")).header("host","pharos.constpi.com").header("cookie",&bob).send().await.unwrap(); assert_eq!(stream.status(), 200);
        let mut before = Vec::new();
        tokio::time::timeout(std::time::Duration::from_secs(20), async {
            while !before.windows(b"before-revocation".len()).any(|v| v == b"before-revocation") { before.extend_from_slice(&stream.chunk().await.unwrap().expect("stream closed before fragment")); }
        }).await.unwrap();
        let removed = client.delete(format!("{prefix}/channels/{}/members/{bob_id}",work.channel)).header("host","pharos.constpi.com").header("origin","https://pharos.constpi.com").header("cookie",&alice).send().await.unwrap();
        assert_eq!(removed.status(),200);
        revocation_release.store(true,std::sync::atomic::Ordering::Release);
        let after = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            let mut data=Vec::new(); while let Some(chunk)=stream.chunk().await.unwrap() { data.extend_from_slice(&chunk); } data
        }).await.unwrap();
        assert!(!after.windows(b"after-revocation-sentinel".len()).any(|v| v == b"after-revocation-sentinel"));
        tokio::time::timeout(std::time::Duration::from_secs(5), async { while !revocation_emitted.load(std::sync::atomic::Ordering::Acquire) { tokio::time::sleep(std::time::Duration::from_millis(10)).await; } }).await.unwrap();
        assert!(matches!(client.get(format!("{desk}/runs/{revocation_run}/stream")).header("host","pharos.constpi.com").header("cookie",&bob).send().await.unwrap().status().as_u16(), 403|404));
        println!("revocation before=true gate_released=true post_revoke_fragment_produced=true leaked=false stream_closed=true");
        stopped.store(true, std::sync::atomic::Ordering::Release);
        let stopped_send = client
            .post(format!("{desk}/messages"))
            .header("host", "pharos.constpi.com")
            .header("origin", "https://pharos.constpi.com")
            .header("cookie", &alice)
            .header("idempotency-key", "stopped")
            .json(&serde_json::json!({"body":"after stop"}))
            .send()
            .await
            .unwrap();
        assert_eq!(stopped_send.status(), 503);
        assert_eq!(stopped_send.json::<serde_json::Value>().await.unwrap()["error"]["code"], "notAccepted");
        let recovery = client
            .get(format!("{desk}/requests/http-request"))
            .header("host", "pharos.constpi.com")
            .header("cookie", &alice)
            .send()
            .await
            .unwrap();
        assert_eq!(recovery.status(), 200);
        if let Some(path) = std::env::var_os("PHAROS_SUPERAGENT_SCHEMA_EVIDENCE") {
            std::fs::write(path, serde_json::to_vec_pretty(&receipts).unwrap()).unwrap();
        }
        server.abort();
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    #[ignore = "explicit real-provider private SSE acceptance"]
    async fn live_private_worker_sse_fullchain() {
        use std::time::Duration;
        assert!(std::env::var_os("OPENCODE_API_KEY").is_some());
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let root = dir.path().join("root"); let web = dir.path().join("web");
        std::fs::create_dir(&web).unwrap(); std::fs::write(web.join("index.html"), "fixture").unwrap();
        let mut cfg = crate::HostConfig::new("https://pharos.constpi.com").unwrap();
        let secret = "synthetic-private-stream-secret-32-bytes";
        let init = initialize_new(&root, crate::auth_config(secret.into(), &cfg), BootstrapOwner {
            email:"owner-stream@example.test", name:"Stream Owner", password:"SyntheticPassword123!", organization_name:"Stream", organization_slug:"stream",
        }).await.unwrap();
        let tenant = init.tenant_id.unwrap(); let principal = init.owner_id.unwrap();
        let handles = open_ready(&root).await.unwrap();
        let tid = TenantId::parse(&tenant).unwrap();
        let membership = handles.tenants.membership_id(&principal, &tid).await.unwrap();
        let (_, runtime) = handles.tenants.resolve(&principal, &tid).await.unwrap();
        let chat = runtime.collaboration().unwrap();
        let user = ChatActor { kind:ChatActorKind::User, actor_id:principal.clone(), owner_principal_id:principal.clone(), membership_instance:membership.clone(), session_ref:None };
        let mut registry = Registry::open(&runtime).unwrap();
        let authority = FixtureAuthority { tenant:tenant.clone(), owner:principal.clone(), membership:membership.clone() };
        let expires = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64 + 600;
        let (agent, agent_token) = registry.register(&authority, &User { principal:&principal, membership:&membership }, "Synthetic Stream Agent", None, None, expires, &["channel.read".into(),"channel.post".into()]).unwrap();
        let channel = chat.create_channel(&user, "stream-test", "Synthetic Stream").unwrap().channel_id;
        let agent_actor = ChatActor { kind:ChatActorKind::Agent, actor_id:agent.id.clone(), owner_principal_id:principal.clone(), membership_instance:membership.clone(), session_ref:None };
        chat.set_member(&user, &channel, &agent_actor, "member", true).unwrap();
        let agent_path = dir.path().join("agent"); std::fs::write(&agent_path, agent_token).unwrap(); std::fs::set_permissions(&agent_path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let binding = WorkerBinding { allowed_models: Vec::new(), tenant:tenant.clone(), channel:channel.clone(), principal:principal.clone(), member_instance:membership, agent:agent.id, model_ref:"opencode-go".into(), model:"glm-5.3-flash".into(), instructions:"Answer directly. Do not call tools.".into(), max_steps:2, max_tools:0, budget_ms:60000, human_input_allow_members:false, human_input_max_wait_seconds:86400,
            agent_secret:SecretRef::File { path:agent_path.to_str().unwrap().into() }, model_secret:SecretRef::Environment { name:"OPENCODE_API_KEY".into() } };
        cfg.worker = Some(WorkerConfig { version:1, enabled:true, poll_seconds:1, bindings:vec![binding], subscriptions:vec![], feedback_bindings:vec![], product_feedback_bindings:vec![] });
        let stop = cfg.worker_cancelled.clone(); let lifecycle = crate::host_lifecycle::HostLifecycle::from_config(&cfg);
        drop(registry); drop(handles);
        let router = crate::router(root, web, secret.into(), cfg).await.unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(); let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let client = reqwest::Client::builder().timeout(Duration::from_secs(90)).build().unwrap();
        let login = client.post(format!("{base}/auth/sign-in/email")).header("host","pharos.constpi.com").header("origin","https://pharos.constpi.com").json(&serde_json::json!({"email":"owner-stream@example.test","password":"SyntheticPassword123!"})).send().await.unwrap();
        assert_eq!(login.status(), 200); let cookie = login.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_owned();
        let prefix = format!("{base}/api/v1/tenants/{tenant}/channels/{channel}/superagent");
        let sent = client.post(format!("{prefix}/messages")).header("host","pharos.constpi.com").header("origin","https://pharos.constpi.com").header("cookie",&cookie).header("idempotency-key","stream-live-one").json(&serde_json::json!({"body":"Write a friendly 150 word story about a boat on a calm sea. Do not use any tools."})).send().await.unwrap();
        assert_eq!(sent.status(),202); let sent:serde_json::Value=sent.json().await.unwrap(); let run = sent["runId"].as_str().unwrap();
        let mut response = client.get(format!("{prefix}/runs/{run}/stream")).header("host","pharos.constpi.com").header("cookie",&cookie).send().await.unwrap(); assert_eq!(response.status(),200);
        let mut buf=String::new(); let mut partials=0usize; let mut terminal=false; let mut saw_text=false;
        while let Some(chunk) = response.chunk().await.unwrap() {
            buf.push_str(std::str::from_utf8(&chunk).unwrap());
            while let Some(pos) = buf.find("\n\n") {
                let event = buf[..pos].to_owned(); buf.drain(..pos+2);
                if event.contains("event: partial") { partials+=1; saw_text=true; }
                if event.contains("event: terminal") { terminal=true; }
            }
        }
        assert!(saw_text && terminal);
        let run_result:serde_json::Value = client.get(format!("{prefix}/runs/{run}")).header("host","pharos.constpi.com").header("cookie",&cookie).send().await.unwrap().json().await.unwrap();
        assert_eq!(run_result["status"],"completed");
        let messages:serde_json::Value = client.get(format!("{prefix}/messages?window=latest")).header("host","pharos.constpi.com").header("cookie",&cookie).send().await.unwrap().json().await.unwrap();
        assert!(messages["messages"].as_array().unwrap().iter().any(|m| m["runId"]==run && m["role"]=="assistant"));
        println!("fullchain partial_events={partials} terminal=true committed=true");
        stop.store(true,std::sync::atomic::Ordering::Release); server.abort();
        assert!(tokio::time::timeout(Duration::from_secs(20),lifecycle.cancel_and_wait()).await.unwrap().is_ok());
    }

}
