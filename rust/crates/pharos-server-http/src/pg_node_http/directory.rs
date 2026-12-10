//! PG directory HTTP routes. Backed only by the same-pool checked registry.
use super::boundary::{bearer,json_body};
use axum::{body::Body,extract::{Path,State},http::{HeaderMap,StatusCode,header},response::{IntoResponse,Response},routing::{get,put},Json,Router};
use pharos_api::directory::{DirectoryNode,DirectorySession,PresenceInput,SessionInput};
use pharos_server::{TenantId,identity::PgSessionAuthority,business::{PgTenantRegistry,DirectoryError,DirectoryPublish,DirectorySessionView},nodes::{PgNodeAuthority,NodeCredentialError}};
use serde_json::json;
use std::sync::Arc;
struct Data {auth:PgSessionAuthority,registry:PgTenantRegistry,nodes:PgNodeAuthority}
fn err(status:StatusCode,code:&'static str)->Response {(status,[(header::CACHE_CONTROL,"no-store")],Json(json!({"error":{"code":code}}))).into_response()}
fn unauthorized()->Response {err(StatusCode::UNAUTHORIZED,"unauthorized")}
fn failure(e:DirectoryError)->Response {match e {DirectoryError::Invalid=>err(StatusCode::BAD_REQUEST,"invalidRequest"),DirectoryError::Denied=>err(StatusCode::FORBIDDEN,"forbidden"),DirectoryError::Unavailable|DirectoryError::UnknownCommit=>err(StatusCode::SERVICE_UNAVAILABLE,"unavailable")}}
fn ok(v:serde_json::Value)->Response {([(header::CACHE_CONTROL,"no-store")],Json(v)).into_response()}
fn t(s:&str)->Result<TenantId,Response> {TenantId::parse(s).map_err(|_|failure(DirectoryError::Denied))}
async fn human(s:&Data,h:&HeaderMap,tenant:&TenantId)->Result<pharos_server::business::PgDirectoryScope,Response> {
 if !crate::human_client::human_headers(h){return Err(unauthorized())}
 let proof=match s.auth.authenticate(h).await {Ok(Some(v))=>v,Ok(None)=>return Err(unauthorized()),Err(StatusCode::UNAUTHORIZED)=>return Err(unauthorized()),Err(_)=>return Err(failure(DirectoryError::Unavailable))};
 s.registry.directory_human(tenant,&proof).await.map_err(failure)
}
async fn node(s:&Data,h:&HeaderMap,tenant:&TenantId)->Result<pharos_server::business::PgDirectoryScope,Response> {
 let token=bearer(h).ok_or_else(unauthorized)?;
 match s.nodes.credential_in_tenant(token,tenant).await {Ok(_)=>{},Err(NodeCredentialError::InvalidCredential)=>return Err(unauthorized()),Err(NodeCredentialError::Denied)=>return Err(failure(DirectoryError::Denied)),Err(NodeCredentialError::Unavailable)=>return Err(failure(DirectoryError::Unavailable))};
 s.registry.directory_node(tenant,token).await.map_err(failure)
}
fn session_wire(v:DirectorySessionView)->DirectorySession {DirectorySession{node_id:v.node,session_ref:v.session,owner_principal_id:v.owner,name:v.name,provider_type:v.provider,project_ref:v.project,channel_ids:v.channels,presence:v.presence,last_seen_at:v.last_seen}}
/// The registry is derived from precisely the pool that authenticated sessions.
pub async fn pg_directory_router(auth:PgSessionAuthority)->Result<Router,pharos_server::nodes::NodeError> {
 let store=auth.checked_store();let registry=PgTenantRegistry::new(&store);let nodes=PgNodeAuthority::open(&store).await?;let state=Arc::new(Data{auth,registry,nodes});
 Ok(Router::new().route("/api/v1/tenants/{tenant}/nodes",get(list_nodes))
  .route("/api/v1/tenants/{tenant}/nodes/me/presence",put(heartbeat))
  .route("/api/v1/tenants/{tenant}/nodes/me/sessions/{session}",put(publish).delete(remove))
  .route("/api/v1/tenants/{tenant}/nodes/me/sessions",get(own_sessions))
  .route("/api/v1/tenants/{tenant}/sessions",get(list_sessions)).with_state(state))
}
async fn list_nodes(State(s):State<Arc<Data>>,Path(raw):Path<String>,h:HeaderMap)->Response {
 let tenant=match t(&raw){Ok(v)=>v,Err(e)=>return e};let scope=match human(&s,&h,&tenant).await{Ok(v)=>v,Err(e)=>return e};
 match scope.list_nodes().await {Ok(v)=>ok(json!({"nodes":v.into_iter().map(|n|DirectoryNode{node_id:n.id,display_name:n.display_name,owner_principal_id:n.owner,presence:n.presence,last_seen_at:n.last_seen}).collect::<Vec<_>>()})),Err(e)=>failure(e)}
}
async fn list_sessions(State(s):State<Arc<Data>>,Path(raw):Path<String>,h:HeaderMap)->Response {
 let tenant=match t(&raw){Ok(v)=>v,Err(e)=>return e};let scope=match human(&s,&h,&tenant).await{Ok(v)=>v,Err(e)=>return e};
 match scope.list_sessions().await {Ok(v)=>ok(json!({"sessions":v.into_iter().map(session_wire).collect::<Vec<_>>()})),Err(e)=>failure(e)}
}
async fn own_sessions(State(s):State<Arc<Data>>,Path(raw):Path<String>,h:HeaderMap)->Response {
 let tenant=match t(&raw){Ok(v)=>v,Err(e)=>return e};let scope=match node(&s,&h,&tenant).await{Ok(v)=>v,Err(e)=>return e};
 match scope.node_sessions().await{Ok(v)=>ok(json!({"sessions":v.into_iter().map(session_wire).collect::<Vec<_>>()})),Err(e)=>failure(e)}
}
async fn heartbeat(State(s):State<Arc<Data>>,Path(raw):Path<String>,h:HeaderMap,b:Body)->Response {
 let tenant=match t(&raw){Ok(v)=>v,Err(e)=>return e};let scope=match node(&s,&h,&tenant).await{Ok(v)=>v,Err(e)=>return e};
 let v:PresenceInput=match json_body(&h,b).await{Ok(v)=>v,Err(_)=>return failure(DirectoryError::Invalid)};
 match scope.heartbeat(&v.display_name).await {Ok(_)=>ok(json!({"ok":true})),Err(e)=>failure(e)}
}
async fn publish(State(s):State<Arc<Data>>,Path((raw,id)):Path<(String,String)>,h:HeaderMap,b:Body)->Response {
 let tenant=match t(&raw){Ok(v)=>v,Err(e)=>return e};let scope=match node(&s,&h,&tenant).await{Ok(v)=>v,Err(e)=>return e};
 let v:SessionInput=match json_body(&h,b).await{Ok(v)=>v,Err(_)=>return failure(DirectoryError::Invalid)};
 let p=DirectoryPublish{session:&id,name:&v.name,provider:v.provider_type.as_deref(),project:v.project_ref.as_deref(),channels:&v.channel_ids};
 match scope.publish(p).await {Ok(v)=>ok(json!({"session":session_wire(v)})),Err(e)=>failure(e)}
}
async fn remove(State(s):State<Arc<Data>>,Path((raw,id)):Path<(String,String)>,h:HeaderMap)->Response {
 let tenant=match t(&raw){Ok(v)=>v,Err(e)=>return e};let scope=match node(&s,&h,&tenant).await{Ok(v)=>v,Err(e)=>return e};
 match scope.remove(&id).await {Ok(())=>ok(json!({"removed":true})),Err(e)=>failure(e)}
}
