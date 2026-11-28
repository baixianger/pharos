//! Same-pool authenticated PG Project routes. Not mounted until catalogs validate.
use axum::{body::{Body,to_bytes},extract::{Path,State},http::{header,HeaderMap,StatusCode},response::{IntoResponse,Response},routing::{get,put},Json,Router};
use pharos_api::{CONTRACTS_VERSION,tenant_project::{CreateTenantProject,TenantProject,TenantProjectLocation,TenantProjects}};
use pharos_server::{TenantId,business::{PgTenantRegistry,ProjectRegistryError,ProjectCheckout,ProjectView},identity::PgSessionAuthority};
use serde_json::json;
use std::{collections::HashSet,sync::Arc};
struct StatePg {auth:PgSessionAuthority,registry:PgTenantRegistry,origins:HashSet<String>}
pub fn pg_tenant_projects_router(auth:PgSessionAuthority,origins:HashSet<String>)->Router {
 let registry=PgTenantRegistry::new(&auth.checked_store());let state=Arc::new(StatePg{auth,registry,origins});
 Router::new().route("/api/v1/tenants/{tenant_id}/projects",get(list).post(create)).route("/api/v1/tenants/{tenant_id}/projects/{project_id}/locations",put(attach)).with_state(state)
}
fn response(status:StatusCode,code:&str)->Response {(status,[(header::CACHE_CONTROL,"no-store")],Json(json!({"error":{"code":code},"contractsVersion":CONTRACTS_VERSION}))).into_response()}
fn error(e:ProjectRegistryError)->Response {match e {
 ProjectRegistryError::Invalid=>response(StatusCode::BAD_REQUEST,"invalidRequest"),ProjectRegistryError::Denied=>response(StatusCode::FORBIDDEN,"forbidden"),ProjectRegistryError::NotFound=>response(StatusCode::NOT_FOUND,"notFound"),ProjectRegistryError::LocationConflict=>response(StatusCode::CONFLICT,"locationConflict"),ProjectRegistryError::IdempotencyConflict=>response(StatusCode::CONFLICT,"idempotencyConflict"),ProjectRegistryError::Unavailable=>response(StatusCode::SERVICE_UNAVAILABLE,"unavailable"),ProjectRegistryError::UnknownCommit=>response(StatusCode::SERVICE_UNAVAILABLE,"unknownCommit")}}
fn origin(headers:&HeaderMap,allowed:&HashSet<String>)->bool {let mut all=headers.get_all(header::ORIGIN).iter();match(all.next(),all.next()){(Some(v),None)=>v.to_str().ok().filter(|s|s.is_ascii()&&*s!="null").is_some_and(|s|allowed.contains(s)),_=>false}}
fn wire(p:ProjectView)->TenantProject {TenantProject{project_id:p.project_id,name:p.name,locations:p.locations.into_iter().map(|l|TenantProjectLocation{host_id:l.host_id,path:l.path}).collect()}}
fn success<T:serde::Serialize>(status:StatusCode,value:T)->Response {(status,[(header::CACHE_CONTROL,"no-store")],Json(value)).into_response()}
async fn authenticate(s:&StatePg,h:&HeaderMap)->Result<pharos_server::identity::PgAuthenticatedSession,Response>{
 if h.contains_key(header::AUTHORIZATION)||h.get_all(header::COOKIE).iter().count()!=1{return Err(response(StatusCode::UNAUTHORIZED,"unauthorized"))}
 match s.auth.authenticate(h).await {Ok(Some(p))=>Ok(p),Ok(None)=>Err(response(StatusCode::UNAUTHORIZED,"unauthorized")),Err(status)=>Err(response(status,"authenticationFailed"))}
}
async fn body<T:serde::de::DeserializeOwned>(h:&HeaderMap,b:Body)->Result<T,Response>{
 if h.get_all(header::CONTENT_TYPE).iter().count()!=1||h.get(header::CONTENT_TYPE).and_then(|v|v.to_str().ok()).and_then(|v|v.split(';').next()).map(str::trim)!=Some("application/json"){return Err(response(StatusCode::BAD_REQUEST,"invalidRequest"))}
 let b=to_bytes(b,16384).await.map_err(|_|response(StatusCode::BAD_REQUEST,"invalidRequest"))?;serde_json::from_slice(&b).map_err(|_|response(StatusCode::BAD_REQUEST,"invalidRequest"))
}
async fn list(State(s):State<Arc<StatePg>>,Path(t):Path<String>,h:HeaderMap)->Response {
 let p=match authenticate(&s,&h).await{Ok(p)=>p,Err(e)=>return e};let t=match TenantId::parse(&t){Ok(t)=>t,Err(_)=>return response(StatusCode::FORBIDDEN,"forbidden")};
 let scope=match s.registry.projects(&t,&p).await{Ok(v)=>v,Err(e)=>return error(e)};
 match scope.list().await{Ok(v)=>success(StatusCode::OK,TenantProjects{projects:v.into_iter().map(wire).collect()}),Err(e)=>error(e)}
}
async fn create(State(s):State<Arc<StatePg>>,Path(t):Path<String>,h:HeaderMap,b:Body)->Response {
 let p=match authenticate(&s,&h).await{Ok(p)=>p,Err(e)=>return e};if !origin(&h,&s.origins){return response(StatusCode::FORBIDDEN,"forbidden")}
 let mut values=h.get_all("idempotency-key").iter();let key=match(values.next(),values.next()){(Some(v),None)=>match v.to_str(){Ok(v)=>v,Err(_)=>return response(StatusCode::BAD_REQUEST,"invalidRequest")},_=>return response(StatusCode::BAD_REQUEST,"invalidRequest")};
 let req:CreateTenantProject=match body(&h,b).await{Ok(v)=>v,Err(e)=>return e};let t=match TenantId::parse(&t){Ok(t)=>t,Err(_)=>return response(StatusCode::FORBIDDEN,"forbidden")};
 let scope=match s.registry.projects(&t,&p).await{Ok(v)=>v,Err(e)=>return error(e)};
 match scope.create(key,&req.name,ProjectCheckout{host_id:req.location.host_id,path:req.location.path}).await{Ok((v,_))=>success(StatusCode::CREATED,wire(v)),Err(e)=>error(e)}
}
async fn attach(State(s):State<Arc<StatePg>>,Path((t,id)):Path<(String,String)>,h:HeaderMap,b:Body)->Response {
 let p=match authenticate(&s,&h).await{Ok(p)=>p,Err(e)=>return e};if !origin(&h,&s.origins){return response(StatusCode::FORBIDDEN,"forbidden")}
 let req:TenantProjectLocation=match body(&h,b).await{Ok(v)=>v,Err(e)=>return e};let t=match TenantId::parse(&t){Ok(t)=>t,Err(_)=>return response(StatusCode::FORBIDDEN,"forbidden")};
 let scope=match s.registry.projects(&t,&p).await{Ok(v)=>v,Err(e)=>return error(e)};
 match scope.attach(&id,ProjectCheckout{host_id:req.host_id,path:req.path}).await{Ok(v)=>success(StatusCode::OK,wire(v)),Err(e)=>error(e)}
}
