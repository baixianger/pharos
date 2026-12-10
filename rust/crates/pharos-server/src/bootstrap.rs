//! One-shot operator bootstrap; incomplete roots are never adopted or resumed automatically.
use crate::{
    TenantCatalog, TenantId,
    identity::{
        CheckedIdentity, IdentityMembership, IdentityStore, SignupPolicy, build_auth_with_policy,
    },
    tenant_access::{MembershipAuthority, TenantAccess},
};
use better_auth::{AuthConfig, prelude::HttpMethod, server_api::EndpointInput};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, fs, io::Write, path::Path};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootstrapError {
    Invalid,
    ExistingRoot,
    Incomplete,
    Failed,
}
impl std::fmt::Display for BootstrapError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for BootstrapError {}
type Result<T> = std::result::Result<T, BootstrapError>;

/// Borrowed secrets are never included in result, manifest, Debug output or command arguments.
pub struct BootstrapOwner<'a> {
    pub email: &'a str,
    pub name: &'a str,
    pub password: &'a str,
    pub organization_name: &'a str,
    pub organization_slug: &'a str,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BootstrapStatus {
    pub version: u32,
    pub phase: String,
    pub owner_id: Option<String>,
    pub organization_id: Option<String>,
    pub tenant_id: Option<String>,
}
pub struct BootstrapHandles {
    pub identity: CheckedIdentity,
    pub nodes: crate::nodes::NodeStore,
    pub tenants: TenantAccess<IdentityMembership>,
    pub status: BootstrapStatus,
}

/// Creates an exclusive new root. Never binds a listener or enables network signup.
/// A failure leaves a non-ready root for explicit inspection; it is never resumed by this API.
pub async fn initialize_new(
    root: &Path,
    config: AuthConfig,
    owner: BootstrapOwner<'_>,
) -> Result<BootstrapStatus> {
    if !root.is_absolute()
        || [
            owner.email,
            owner.name,
            owner.password,
            owner.organization_name,
            owner.organization_slug,
        ]
        .iter()
        .any(|v| v.trim().is_empty() || v.chars().any(char::is_control))
    {
        return Err(BootstrapError::Invalid);
    }
    let parent = root.parent().ok_or(BootstrapError::Invalid)?;
    crate::directory(parent).map_err(|_| BootstrapError::Invalid)?;
    crate::create_private_dir(root).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            BootstrapError::ExistingRoot
        } else {
            BootstrapError::Failed
        }
    })?;
    let mut state = BootstrapStatus {
        version: 1,
        phase: "identity_pending".into(),
        owner_id: None,
        organization_id: None,
        tenant_id: None,
    };
    save(root, &state)?;
    let identity = IdentityStore::initialize(root.join("identity.sqlite"))
        .await
        .map_err(|_| BootstrapError::Failed)?;
    let identity = CheckedIdentity::from(identity);
    state.phase = "catalog_pending".into();
    save(root, &state)?;
    let catalog =
        TenantCatalog::initialize(root.join("catalog")).map_err(|_| BootstrapError::Failed)?;
    state.phase = "nodes_pending".into();
    save(root, &state)?;
    crate::nodes::NodeStore::initialize(root.join("nodes.sqlite"))
        .map_err(|_| BootstrapError::Failed)?;
    crate::identity::invitations::InvitationStore::initialize(root.join("invitations.sqlite"))
        .map_err(|_| BootstrapError::Failed)?;
    state.phase = "mapping_pending".into();
    save(root, &state)?;
    let access = TenantAccess::initialize(
        catalog,
        root.join("mapping.sqlite"),
        IdentityMembership::new(&identity),
    )
    .map_err(|_| BootstrapError::Failed)?;
    let auth = build_auth_with_policy(config, &identity, SignupPolicy::BootstrapOnly)
        .await
        .map_err(|_| BootstrapError::Failed)?;
    state.phase = "signup_pending".into();
    save(root, &state)?;
    let response = auth.call_endpoint(HttpMethod::Post, "/sign-up/email", EndpointInput { body: Some(serde_json::json!({"email":owner.email,"name":owner.name,"password":owner.password})), ..Default::default() }).await.map_err(|_| BootstrapError::Failed)?;
    let body = response
        .body
        .json()
        .map_err(|_| BootstrapError::Failed)?
        .ok_or(BootstrapError::Failed)?;
    let owner_id = body
        .get("user")
        .and_then(|x| x.get("id"))
        .and_then(|x| x.as_str())
        .ok_or(BootstrapError::Failed)?
        .to_owned();
    let cookie = response
        .headers
        .get_all("set-cookie")
        .find_map(|s| s.split(';').next().filter(|v| v.contains("session_token=")))
        .ok_or(BootstrapError::Failed)?
        .to_owned();
    state.owner_id = Some(owner_id.clone());
    state.phase = "organization_pending".into();
    save(root, &state)?;
    let response = auth.call_endpoint(HttpMethod::Post, "/organization/create", EndpointInput { headers: Some(HashMap::from([("cookie".into(), cookie.clone())])), body: Some(serde_json::json!({"name":owner.organization_name,"slug":owner.organization_slug})), ..Default::default() }).await.map_err(|_| BootstrapError::Failed)?;
    let body = response
        .body
        .json()
        .map_err(|_| BootstrapError::Failed)?
        .ok_or(BootstrapError::Failed)?;
    let org = body
        .get("id")
        .and_then(|x| x.as_str())
        .ok_or(BootstrapError::Failed)?
        .to_owned();
    let exists = identity
        .organization_exists(&org)
        .await
        .map_err(|_| BootstrapError::Failed)?;
    if !exists
        || !IdentityMembership::new(&identity)
            .is_member(&owner_id, &org)
            .await
            .map_err(|_| BootstrapError::Failed)?
    {
        return Err(BootstrapError::Failed);
    }
    // Do not leave the bootstrap-only session usable after provisioning.
    auth.call_endpoint(
        HttpMethod::Post,
        "/sign-out",
        EndpointInput {
            headers: Some(HashMap::from([("cookie".into(), cookie)])),
            ..Default::default()
        },
    )
    .await
    .map_err(|_| BootstrapError::Failed)?;
    state.organization_id = Some(org.clone());
    state.phase = "tenant_pending".into();
    save(root, &state)?;
    let tenant = access.provision(&org).map_err(|_| BootstrapError::Failed)?;
    let (grant, _) = access
        .resolve(&owner_id, &tenant)
        .await
        .map_err(|_| BootstrapError::Failed)?;
    if grant.org_id != org {
        return Err(BootstrapError::Failed);
    }
    state.tenant_id = Some(tenant.as_str().to_owned());
    state.phase = "ready".into();
    save(root, &state)?;
    Ok(state)
}

/// One-shot PostgreSQL owner bootstrap over already initialized stores.
/// Sign-up is limited to this call; the bootstrap session is revoked afterwards.
/// A failure leaves stores initialized but no owner; it is never resumed here.
pub async fn initialize_pg_owner(
    identity: &crate::identity::PgIdentityStore,
    config: AuthConfig,
    owner: BootstrapOwner<'_>,
) -> Result<BootstrapStatus> {
    if [owner.email, owner.name, owner.password, owner.organization_name, owner.organization_slug]
        .iter()
        .any(|v| v.trim().is_empty() || v.chars().any(char::is_control))
    {
        return Err(BootstrapError::Invalid);
    }
    // Non-secret stage trace for operators; never prints identifiers or secrets.
    fn fail(stage: &'static str) -> BootstrapError {
        if std::env::var_os("PHAROS_BOOTSTRAP_TRACE").is_some() {
            eprintln!("bootstrap-pg failed at stage: {stage}");
        }
        BootstrapError::Failed
    }
    let authority = crate::identity::PgSessionAuthority::with_policy(
        config,
        identity,
        SignupPolicy::BootstrapOnly,
    )
    .await
    .map_err(|_| fail("session_authority"))?;
    let auth = authority.auth();
    let response = auth
        .call_endpoint(
            HttpMethod::Post,
            "/sign-up/email",
            EndpointInput {
                body: Some(serde_json::json!({"email":owner.email,"name":owner.name,"password":owner.password})),
                ..Default::default()
            },
        )
        .await
        .map_err(|e| { if std::env::var_os("PHAROS_BOOTSTRAP_TRACE").is_some() { eprintln!("sign_up error: {e:?}"); } fail("sign_up") })?;
    let body = response
        .body
        .json()
        .map_err(|_| fail("sign_up_body"))?
        .ok_or_else(|| fail("sign_up_body"))?;
    let owner_id = body
        .get("user")
        .and_then(|x| x.get("id"))
        .and_then(|x| x.as_str())
        .ok_or(BootstrapError::Failed)?
        .to_owned();
    let cookie = response
        .headers
        .get_all("set-cookie")
        .find_map(|s| s.split(';').next().filter(|v| v.contains("session_token=")))
        .ok_or_else(|| fail("sign_up_user"))?
        .to_owned();
    // The provisioning proof must come from this live framework session.
    let mut headers = axum::http::HeaderMap::new();
    headers.insert(
        "cookie",
        axum::http::HeaderValue::from_str(&cookie).map_err(|_| fail("cookie_header"))?,
    );
    let proof = authority
        .authenticate(&headers)
        .await
        .map_err(|_| fail("session_proof"))?
        .ok_or_else(|| fail("session_proof"))?;
    let response = auth
        .call_endpoint(
            HttpMethod::Post,
            "/organization/create",
            EndpointInput {
                headers: Some(HashMap::from([("cookie".into(), cookie.clone())])),
                body: Some(serde_json::json!({"name":owner.organization_name,"slug":owner.organization_slug})),
                ..Default::default()
            },
        )
        .await
        .map_err(|e| { if std::env::var_os("PHAROS_BOOTSTRAP_TRACE").is_some() { eprintln!("organization_create error: {e:?}"); } fail("organization_create") })?;
    let body = response
        .body
        .json()
        .map_err(|_| fail("organization_body"))?
        .ok_or_else(|| fail("organization_body"))?;
    let org = body
        .get("id")
        .and_then(|x| x.as_str())
        .ok_or_else(|| fail("organization_id"))?
        .to_owned();
    let checked = CheckedIdentity::from(identity.clone());
    if !checked
        .organization_exists(&org)
        .await
        .map_err(|_| fail("organization_exists"))?
        || !IdentityMembership::new(&checked)
            .is_member(&owner_id, &org)
            .await
            .map_err(|_| fail("membership"))?
    {
        return Err(BootstrapError::Failed);
    }
    let ledger = crate::business::BusinessLedger::open_postgres(identity)
        .await
        .map_err(|_| fail("business_open"))?;
    let tenant = ledger
        .provision_postgres(&proof, &org, "bootstrap-pg-owner-v1")
        .await
        .map_err(|_| fail("tenant_provision"))?;
    drop(proof);
    auth.call_endpoint(
        HttpMethod::Post,
        "/sign-out",
        EndpointInput {
            headers: Some(HashMap::from([("cookie".into(), cookie)])),
            ..Default::default()
        },
    )
    .await
    .map_err(|_| fail("sign_out"))?;
    let ready = crate::business::ready_tenants(identity, &owner_id)
        .await
        .map_err(|_| fail("ready_tenants"))?;
    if !ready.iter().any(|(o, t)| o == &org && t == tenant.as_str()) {
        return Err(fail("verify_ready"));
    }
    Ok(BootstrapStatus {
        version: 1,
        phase: "ready".into(),
        owner_id: Some(owner_id),
        organization_id: Some(org),
        tenant_id: Some(tenant.as_str().to_owned()),
    })
}

/// Open a completed bootstrap and validate its persisted organization mapping.
pub async fn open_ready(root: &Path) -> Result<BootstrapHandles> {
    crate::directory(root).map_err(|_| BootstrapError::Incomplete)?;
    let state = inspect(root)?;
    if state.version != 1 || state.phase != "ready" {
        return Err(BootstrapError::Incomplete);
    }
    state
        .owner_id
        .as_deref()
        .ok_or(BootstrapError::Incomplete)?;
    let org = state
        .organization_id
        .as_deref()
        .ok_or(BootstrapError::Incomplete)?;
    let tenant = TenantId::parse(
        state
            .tenant_id
            .as_deref()
            .ok_or(BootstrapError::Incomplete)?,
    )
    .map_err(|_| BootstrapError::Incomplete)?;
    let identity = CheckedIdentity::from(
        IdentityStore::open(root.join("identity.sqlite"))
            .await
            .map_err(|_| BootstrapError::Incomplete)?,
    );
    let nodes = crate::nodes::NodeStore::open(root.join("nodes.sqlite"))
        .map_err(|_| BootstrapError::Incomplete)?;
    let catalog =
        TenantCatalog::open(root.join("catalog")).map_err(|_| BootstrapError::Incomplete)?;
    let tenants = TenantAccess::open(
        catalog,
        root.join("mapping.sqlite"),
        IdentityMembership::new(&identity),
    )
    .map_err(|_| BootstrapError::Incomplete)?;
    if !identity
        .organization_exists(org)
        .await
        .map_err(|_| BootstrapError::Incomplete)?
    {
        return Err(BootstrapError::Incomplete);
    }
    tenants
        .validate_mapping(org, &tenant)
        .map_err(|_| BootstrapError::Incomplete)?;
    Ok(BootstrapHandles {
        identity,
        nodes,
        tenants,
        status: state,
    })
}

/// Exposes only stage and non-secret identifiers for operator inspection.
pub fn inspect(root: &Path) -> Result<BootstrapStatus> {
    crate::directory(root).map_err(|_| BootstrapError::Incomplete)?;
    let path = root.join("bootstrap.json");
    crate::regular_file(&path).map_err(|_| BootstrapError::Incomplete)?;
    let bytes = fs::read(path).map_err(|_| BootstrapError::Incomplete)?;
    if bytes.len() > 8192 {
        return Err(BootstrapError::Incomplete);
    }
    serde_json::from_slice(&bytes).map_err(|_| BootstrapError::Incomplete)
}
fn save(root: &Path, state: &BootstrapStatus) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let temp = root.join(format!(".bootstrap-{}", uuid::Uuid::new_v4()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temp)
        .map_err(|_| BootstrapError::Failed)?;
    file.write_all(&serde_json::to_vec(state).map_err(|_| BootstrapError::Failed)?)
        .map_err(|_| BootstrapError::Failed)?;
    file.sync_all().map_err(|_| BootstrapError::Failed)?;
    fs::rename(temp, root.join("bootstrap.json")).map_err(|_| BootstrapError::Failed)?;
    fs::File::open(root)
        .and_then(|f| f.sync_all())
        .map_err(|_| BootstrapError::Failed)?;
    Ok(())
}
