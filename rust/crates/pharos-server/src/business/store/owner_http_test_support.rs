//! Feature-gated support for an owned synthetic PG fixture; no raw pool escapes.
use super::*;
#[path = "owner_trace_guard.rs"]
mod owner_trace_guard;
use crate::{
    identity::{PgIdentityStore, PgSessionAuthority},
    superagent::configured_model::{HostModelProfiles, ModelConfig},
};
use std::{
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::Path,
    sync::Arc,
};
use tracing::instrument::WithSubscriber;

pub struct SyntheticOwnerFixture {
    guard: owner_trace_guard::Guard,
    authority: PgSessionAuthority,
    owner: DatabaseConnection,
    profiles: Arc<HostModelProfiles>,
    token: String,
    tenant_a: String,
    tenant_b: String,
    channel: String,
    principal: String,
    member: String,
    agent: String,
}
impl SyntheticOwnerFixture {
    pub async fn open(path: &Path) -> std::result::Result<Self, &'static str> {
        let guard = owner_trace_guard::Guard::new();
        guard.add("synthetic-agent-fixture-secret-0123456789".to_owned());
        let dispatch = guard.dispatch();
        Self::open_guarded(path, guard)
            .with_subscriber(dispatch)
            .await
    }
    async fn open_guarded(
        path: &Path,
        guard: owner_trace_guard::Guard,
    ) -> std::result::Result<Self, &'static str> {
        let _span = tracing::trace_span!("owner_fixture").entered();
        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path)
            .map_err(|_| "fixture unavailable")?;
        let meta = file.metadata().map_err(|_| "fixture unavailable")?;
        if !path.is_absolute()
            || !meta.is_file()
            || meta.uid() != unsafe { libc::geteuid() }
            || meta.permissions().mode() & 0o777 != 0o600
            || meta.len() > 65536
        {
            return Err("invalid fixture");
        }
        let mut bytes = Vec::new();
        Read::by_ref(&mut file)
            .take(65537)
            .read_to_end(&mut bytes)
            .map_err(|_| "fixture unavailable")?;
        if bytes.len() > 65536 {
            return Err("invalid fixture");
        }
        let after = file.metadata().map_err(|_| "invalid fixture")?;
        let path_meta = std::fs::symlink_metadata(path).map_err(|_| "invalid fixture")?;
        if !path_meta.is_file()
            || (meta.dev(), meta.ino(), meta.uid(), meta.mode(), meta.len())
                != (
                    after.dev(),
                    after.ino(),
                    after.uid(),
                    after.mode(),
                    after.len(),
                )
            || (meta.dev(), meta.ino(), meta.uid(), meta.mode(), meta.len())
                != (
                    path_meta.dev(),
                    path_meta.ino(),
                    path_meta.uid(),
                    path_meta.mode(),
                    path_meta.len(),
                )
        {
            return Err("invalid fixture");
        }
        let v: serde_json::Value =
            serde_json::from_slice(&bytes).map_err(|_| "fixture unavailable")?;
        let field = |name: &str| {
            v.get(name)
                .and_then(|x| x.as_str())
                .map(str::to_owned)
                .ok_or("invalid fixture")
        };
        let app = field("app_url")?;
        let migration = field("migration_url")?;
        for url_text in [&app, &migration] {
            guard.add(url_text.clone());
            let parsed = url::Url::parse(url_text).map_err(|_| "invalid fixture")?;
            let password = parsed
                .password()
                .filter(|s| !s.is_empty())
                .ok_or("invalid fixture")?;
            guard.add(password.to_owned());
            let query = format!("p={}", password.replace('+', "%2B"));
            guard.add(
                url::form_urlencoded::parse(query.as_bytes())
                    .next()
                    .ok_or("invalid fixture")?
                    .1
                    .into_owned(),
            );
        }
        let tenant_a = field("tenant_a")?;
        let tenant_b = field("tenant_b")?;
        let principal = field("principal_a")?;
        let member = field("membership_a")?;
        let identity = PgIdentityStore::open(&app)
            .await
            .map_err(|_| "fixture unavailable")?;
        let owner = crate::identity::control_connect(&migration, false)
            .await
            .map_err(|_| "fixture unavailable")?;
        let sid = format!("owner-http-{}", uuid::Uuid::new_v4());
        let token = uuid::Uuid::new_v4().to_string();
        guard.add(token.clone());
        owner.execute_raw(stmt("INSERT INTO pharos_identity.session(id,token,\"userId\",\"expiresAt\",\"createdAt\",\"updatedAt\") VALUES($1,$2,$3,now()+interval '1 hour',now(),now())",vec![sid.clone().into(),token.clone().into(),principal.clone().into()])).await.map_err(|_| "fixture unavailable")?;
        let authority = PgSessionAuthority::new(
            better_auth::AuthConfig::new("synthetic-agent-fixture-secret-0123456789")
                .base_url("http://localhost:12345".to_owned())
                .base_path("/auth"),
            &identity,
        )
        .await
        .map_err(|_| "fixture unavailable")?;
        let mut headers = axum::http::HeaderMap::new();
        headers.insert(
            axum::http::header::AUTHORIZATION,
            format!("Bearer {token}")
                .parse()
                .map_err(|_| "fixture unavailable")?,
        );
        let proof = authority
            .authenticate(&headers)
            .await
            .map_err(|_| "fixture unavailable")?
            .ok_or("authentication failed")?;
        let tid = crate::TenantId::parse(&tenant_a).map_err(|_| "fixture unavailable")?;
        let mut checked = CheckedTenant::open(&identity, &tid, &principal)
            .await
            .map_err(|_| "fixture unavailable")?;
        checked.require_session(proof.session_id());
        let actor = Actor {
            principal: principal.clone(),
            membership: member.clone(),
        };
        let channel = checked
            .create_channel(&actor, "Owner fixture", "owner-http-channel")
            .await
            .map_err(|_| "fixture unavailable")?;
        let agent_authority = PgAgentAuthority {
            tenant: checked,
            binding: identity.identity_binding(),
        };
        let agent_token = format!(
            "pha1_{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        guard.add(agent_token.clone());
        let (agent, _agent_token) = agent_authority
            .register_synthetic(&actor, &channel, "opencode-go", 1, 600, agent_token)
            .await
            .map_err(|_| "fixture unavailable")?;
        guard.add(_agent_token);
        let profiles = Arc::new(
            HostModelProfiles::from_host_config(vec![(
                "fixture-profile".into(),
                ModelConfig {
                    tenant: tenant_a.clone(),
                    model: "fixture-model".into(),
                    instructions: "synthetic instructions".into(),
                    budget_ms: 60000,
                    human_input_allow_members: false,
                    human_input_max_wait_seconds: 60,
                    credential_ref_kind: "environment".into(),
                    credential_ref: "SYNTHETIC_MODEL_KEY".into(),
                    memory_tools: false,
                },
            )])
            .map_err(|_| "fixture unavailable")?,
        );
        Ok(Self {
            guard,
            authority,
            owner,
            profiles,
            token,
            tenant_a,
            tenant_b,
            channel,
            principal,
            member,
            agent,
        })
    }
    pub fn trace_dispatch(&self) -> tracing::Dispatch {
        self.guard.dispatch()
    }
    pub fn trace_safe(&self) -> bool {
        self.guard.safe()
    }
    pub fn authority(&self) -> PgSessionAuthority {
        self.authority.clone()
    }
    pub fn profiles(&self) -> Arc<HostModelProfiles> {
        self.profiles.clone()
    }
    pub fn owner_header(&self) -> String {
        format!("Bearer {}", self.token)
    }
    pub fn tenant_a(&self) -> &str {
        &self.tenant_a
    }
    pub fn tenant_b(&self) -> &str {
        &self.tenant_b
    }
    pub fn channel(&self) -> &str {
        &self.channel
    }
    pub fn principal(&self) -> &str {
        &self.principal
    }
    pub fn member(&self) -> &str {
        &self.member
    }
    pub fn agent(&self) -> &str {
        &self.agent
    }
    /// Fixed tenant-scoped full-row oracle; only a digest leaves the helper.
    pub async fn subscription_snapshot(&self) -> std::result::Result<[u8; 32], &'static str> {
        let row=self.owner.query_one_raw(stmt("SELECT jsonb_build_object('heads', (SELECT coalesce(jsonb_agg(to_jsonb(x) ORDER BY to_jsonb(x)::text),'[]'::jsonb) FROM pharos_superagent.subscription_head x WHERE tenant IN ($1,$2)), 'subscriptions', (SELECT coalesce(jsonb_agg(to_jsonb(x) ORDER BY to_jsonb(x)::text),'[]'::jsonb) FROM pharos_superagent.subscription x WHERE tenant IN ($1,$2)), 'channels', (SELECT coalesce(jsonb_agg(to_jsonb(x) ORDER BY to_jsonb(x)::text),'[]'::jsonb) FROM pharos_superagent.channel x WHERE tenant IN ($1,$2)))::text AS snapshot",vec![self.tenant_a.clone().into(),self.tenant_b.clone().into()])).await.map_err(|_|"fixture unavailable")?.ok_or("fixture unavailable")?;
        let text: String = row
            .try_get("", "snapshot")
            .map_err(|_| "fixture unavailable")?;
        Ok(Sha256::digest(text.as_bytes()).into())
    }
    pub async fn subscription_counts(&self) -> std::result::Result<(i64, i64), &'static str> {
        let row=self.owner.query_one_raw(stmt("SELECT (SELECT count(*)::bigint FROM pharos_superagent.subscription WHERE tenant=$1) AS a, (SELECT count(*)::bigint FROM pharos_superagent.subscription WHERE tenant=$2) AS b",vec![self.tenant_a.clone().into(),self.tenant_b.clone().into()])).await.map_err(|_|"fixture unavailable")?.ok_or("fixture unavailable")?;
        Ok((
            row.try_get("", "a").map_err(|_| "fixture unavailable")?,
            row.try_get("", "b").map_err(|_| "fixture unavailable")?,
        ))
    }
    pub async fn set_owner(&self, owner: bool) -> std::result::Result<(), &'static str> {
        let role = if owner { "owner" } else { "member" };
        let result=self.owner.execute_raw(stmt("UPDATE pharos_business.channel_members SET role=$5 WHERE tenant_id=$1 AND channel_id=$2 AND principal_id=$3 AND membership_id=$4",vec![self.tenant_a.clone().into(),self.channel.clone().into(),self.principal.clone().into(),self.member.clone().into(),role.into()])).await.map_err(|_|"fixture unavailable")?;
        if result.rows_affected() != 1 {
            return Err("fixture unavailable");
        }
        Ok(())
    }
}
