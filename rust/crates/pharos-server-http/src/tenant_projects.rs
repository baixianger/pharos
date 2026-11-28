//! Tenant Project HTTP adapter; no legacy owner router is mounted here.
use async_trait::async_trait;
use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, put},
};
use pharos_api::{
    CONTRACTS_VERSION,
    identity::ServerPrincipal,
    tenant_project::{CreateTenantProject, TenantProject, TenantProjectLocation, TenantProjects},
};
use serde_json::json;
use std::{collections::HashSet, sync::Arc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectHttpError {
    Unauthenticated,
    Forbidden,
    Invalid,
    NotFound,
    LocationConflict,
    IdempotencyConflict,
    Unavailable,
}
#[async_trait]
pub trait TenantProjectAccess: Send + Sync + 'static {
    async fn principal(&self, headers: &HeaderMap) -> Result<ServerPrincipal, ProjectHttpError>;
    async fn list(
        &self,
        principal: &ServerPrincipal,
        tenant: &str,
    ) -> Result<Vec<TenantProject>, ProjectHttpError>;
    async fn create(
        &self,
        principal: &ServerPrincipal,
        tenant: &str,
        key: &str,
        request: CreateTenantProject,
    ) -> Result<TenantProject, ProjectHttpError>;
    async fn attach(
        &self,
        principal: &ServerPrincipal,
        tenant: &str,
        project: &str,
        location: TenantProjectLocation,
    ) -> Result<TenantProject, ProjectHttpError>;
}
struct ProjectState {
    access: Arc<dyn TenantProjectAccess>,
    origins: HashSet<String>,
}
/// `origins` must be exact trusted origins also configured for the identity host.
pub fn tenant_projects_router(
    access: Arc<dyn TenantProjectAccess>,
    origins: HashSet<String>,
) -> Router {
    Router::new()
        .route(
            "/api/v1/tenants/{tenant_id}/projects",
            get(list).post(create),
        )
        .route(
            "/api/v1/tenants/{tenant_id}/projects/{project_id}/locations",
            put(attach),
        )
        .with_state(Arc::new(ProjectState { access, origins }))
}
fn error(e: ProjectHttpError) -> Response {
    let (status, code, message) = match e {
        ProjectHttpError::Unauthenticated => (
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "Authentication required",
        ),
        ProjectHttpError::Forbidden => (StatusCode::FORBIDDEN, "forbidden", "Access denied"),
        ProjectHttpError::Invalid => (StatusCode::BAD_REQUEST, "invalidRequest", "Invalid request"),
        ProjectHttpError::NotFound => (StatusCode::NOT_FOUND, "notFound", "Project not found"),
        ProjectHttpError::LocationConflict => (
            StatusCode::CONFLICT,
            "locationConflict",
            "Location already belongs to another Project",
        ),
        ProjectHttpError::IdempotencyConflict => (
            StatusCode::CONFLICT,
            "idempotencyConflict",
            "Idempotency key was used for a different request",
        ),
        ProjectHttpError::Unavailable => (
            StatusCode::SERVICE_UNAVAILABLE,
            "unavailable",
            "Identity or Project service unavailable",
        ),
    };
    (
        status,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({"error":{"code":code,"message":message},"contractsVersion":CONTRACTS_VERSION})),
    )
        .into_response()
}
fn success<T: serde::Serialize>(status: StatusCode, value: T) -> Response {
    (status, [(header::CACHE_CONTROL, "no-store")], Json(value)).into_response()
}
fn trusted_origin(headers: &HeaderMap, origins: &HashSet<String>) -> bool {
    let mut all = headers.get_all(header::ORIGIN).iter();
    match (all.next(), all.next()) {
        (Some(value), None) => value
            .to_str()
            .ok()
            .filter(|s| s.is_ascii() && *s != "null")
            .is_some_and(|s| origins.contains(s)),
        _ => false,
    }
}
async fn json_body<T: serde::de::DeserializeOwned>(
    headers: &HeaderMap,
    body: Body,
) -> Result<T, ProjectHttpError> {
    if headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .map(str::trim)
        != Some("application/json")
    {
        return Err(ProjectHttpError::Invalid);
    }
    let bytes = to_bytes(body, 16 * 1024)
        .await
        .map_err(|_| ProjectHttpError::Invalid)?;
    serde_json::from_slice(&bytes).map_err(|_| ProjectHttpError::Invalid)
}
fn idempotency_key(headers: &HeaderMap) -> Result<&str, ProjectHttpError> {
    let mut all = headers.get_all("idempotency-key").iter();
    match (all.next(), all.next()) {
        (Some(v), None) => v.to_str().map_err(|_| ProjectHttpError::Invalid),
        _ => Err(ProjectHttpError::Invalid),
    }
}
async fn list(
    State(state): State<Arc<ProjectState>>,
    Path(tenant): Path<String>,
    headers: HeaderMap,
) -> Response {
    let p = match state.access.principal(&headers).await {
        Ok(v) => v,
        Err(e) => return error(e),
    };
    match state.access.list(&p, &tenant).await {
        Ok(projects) => success(StatusCode::OK, TenantProjects { projects }),
        Err(e) => error(e),
    }
}
async fn create(
    State(state): State<Arc<ProjectState>>,
    Path(tenant): Path<String>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let p = match state.access.principal(&headers).await {
        Ok(v) => v,
        Err(e) => return error(e),
    };
    if !trusted_origin(&headers, &state.origins) {
        return error(ProjectHttpError::Forbidden);
    }
    let key = match idempotency_key(&headers) {
        Ok(v) => v,
        Err(e) => return error(e),
    };
    let req = match json_body(&headers, body).await {
        Ok(v) => v,
        Err(e) => return error(e),
    };
    match state.access.create(&p, &tenant, key, req).await {
        Ok(project) => success(StatusCode::CREATED, project),
        Err(e) => error(e),
    }
}
async fn attach(
    State(state): State<Arc<ProjectState>>,
    Path((tenant, project)): Path<(String, String)>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let p = match state.access.principal(&headers).await {
        Ok(v) => v,
        Err(e) => return error(e),
    };
    if !trusted_origin(&headers, &state.origins) {
        return error(ProjectHttpError::Forbidden);
    }
    let location = match json_body(&headers, body).await {
        Ok(v) => v,
        Err(e) => return error(e),
    };
    match state.access.attach(&p, &tenant, &project, location).await {
        Ok(project) => success(StatusCode::OK, project),
        Err(e) => error(e),
    }
}

#[cfg(feature = "server-identity")]
pub mod tenant_bridge {
    use super::*;
    use crate::server_identity::{
        ReadError,
        tenant_bridge::{IdentityTenantBridge, SessionAuthenticator},
    };
    use pharos_server::{
        TenantId,
        projects::{Project, ProjectError, ProjectLocation},
        tenant_access::{AccessError, MembershipAuthority},
    };

    pub struct ProjectTenantBridge<S, A>(pub Arc<IdentityTenantBridge<S, A>>);
    fn auth_error(e: ReadError) -> ProjectHttpError {
        match e {
            ReadError::Unauthenticated => ProjectHttpError::Unauthenticated,
            ReadError::Invalid => ProjectHttpError::Invalid,
            ReadError::Denied => ProjectHttpError::Forbidden,
            ReadError::Unavailable => ProjectHttpError::Unavailable,
        }
    }
    fn access_error(e: AccessError) -> ProjectHttpError {
        match e {
            AccessError::Denied => ProjectHttpError::Forbidden,
            AccessError::Unavailable => ProjectHttpError::Unavailable,
        }
    }
    fn project_error(e: ProjectError) -> ProjectHttpError {
        match e {
            ProjectError::Invalid => ProjectHttpError::Invalid,
            ProjectError::NotFound => ProjectHttpError::NotFound,
            ProjectError::LocationConflict => ProjectHttpError::LocationConflict,
            ProjectError::IdempotencyConflict => ProjectHttpError::IdempotencyConflict,
            ProjectError::Unavailable => ProjectHttpError::Unavailable,
        }
    }
    fn wire(p: Project) -> TenantProject {
        TenantProject {
            project_id: p.project_id,
            name: p.name,
            locations: p
                .locations
                .into_iter()
                .map(|l| TenantProjectLocation {
                    host_id: l.host_id,
                    path: l.path,
                })
                .collect(),
        }
    }
    fn location(l: TenantProjectLocation) -> ProjectLocation {
        ProjectLocation {
            host_id: l.host_id,
            path: l.path,
        }
    }
    #[async_trait]
    impl<S, A> TenantProjectAccess for ProjectTenantBridge<S, A>
    where
        S: SessionAuthenticator,
        A: MembershipAuthority + Send + Sync + 'static,
    {
        async fn principal(
            &self,
            headers: &HeaderMap,
        ) -> Result<ServerPrincipal, ProjectHttpError> {
            self.0
                .sessions
                .authenticate(headers)
                .await
                .map_err(auth_error)
        }
        async fn list(
            &self,
            principal: &ServerPrincipal,
            tenant: &str,
        ) -> Result<Vec<TenantProject>, ProjectHttpError> {
            let id = TenantId::parse(tenant).map_err(|_| ProjectHttpError::Forbidden)?;
            let (_, runtime) = self
                .0
                .tenants
                .resolve(&principal.id, &id)
                .await
                .map_err(access_error)?;
            runtime
                .projects()
                .and_then(|s| s.list())
                .map(|v| v.into_iter().map(wire).collect())
                .map_err(project_error)
        }
        async fn create(
            &self,
            principal: &ServerPrincipal,
            tenant: &str,
            key: &str,
            request: CreateTenantProject,
        ) -> Result<TenantProject, ProjectHttpError> {
            let id = TenantId::parse(tenant).map_err(|_| ProjectHttpError::Forbidden)?;
            let (_, runtime) = self
                .0
                .tenants
                .resolve(&principal.id, &id)
                .await
                .map_err(access_error)?;
            runtime
                .projects()
                .and_then(|s| {
                    s.create(
                        &principal.id,
                        key,
                        &request.name,
                        location(request.location),
                    )
                })
                .map(|r| wire(r.project))
                .map_err(project_error)
        }
        async fn attach(
            &self,
            principal: &ServerPrincipal,
            tenant: &str,
            project: &str,
            value: TenantProjectLocation,
        ) -> Result<TenantProject, ProjectHttpError> {
            let id = TenantId::parse(tenant).map_err(|_| ProjectHttpError::Forbidden)?;
            let (_, runtime) = self
                .0
                .tenants
                .resolve(&principal.id, &id)
                .await
                .map_err(access_error)?;
            runtime
                .projects()
                .and_then(|s| s.attach(project, location(value)))
                .map(wire)
                .map_err(project_error)
        }
    }
}
