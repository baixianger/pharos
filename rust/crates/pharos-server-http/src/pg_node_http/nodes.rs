//! PostgreSQL Node enrollment HTTP adapter, source-only candidate.
//! Requires the checked `PgNodeAuthority` domain API; it must not be mounted
//! against raw PgNodeStore or a local TenantAccess fallback.
use super::boundary::{bearer,json_body,origin_allowed};
use axum::{body::Body,extract::{Path,State},http::{HeaderMap,StatusCode,header},response::{IntoResponse,Response},routing::{delete,get,post},Json,Router};
use pharos_api::CONTRACTS_VERSION;
use pharos_protocol::node_enrollment::EnrollmentProof;
use pharos_server::{TenantId,identity::{PgAuthenticatedSession,PgSessionAuthority},nodes::{NodeError,NodeCredentialError,PgNodeAuthority,PgNodePeerReader}};
use serde::Deserialize;
use serde_json::json;
use std::{collections::HashSet,sync::Arc};

struct StateData { auth:PgSessionAuthority, nodes:PgNodeAuthority, peers:PgNodePeerReader, origin:String, origins:HashSet<String> }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Enrollment {proof:EnrollmentProof,signature:String}
fn error(status:StatusCode,code:&'static str,message:&'static str)->Response {
    (status,[(header::CACHE_CONTROL,"no-store")],Json(json!({"error":{"code":code,"message":message},"contractsVersion":CONTRACTS_VERSION}))).into_response()
}
fn fail(e:NodeError)->Response {match e {
    NodeError::Invalid=>error(StatusCode::BAD_REQUEST,"invalidRequest","Invalid request"),
    NodeError::Denied=>error(StatusCode::FORBIDDEN,"forbidden","Access denied"),
    NodeError::Conflict=>error(StatusCode::CONFLICT,"conflict","Enrollment conflict"),
    NodeError::Unavailable=>error(StatusCode::SERVICE_UNAVAILABLE,"unavailable","Identity or Node service unavailable"),
}}
fn ok(value:serde_json::Value)->Response {(StatusCode::OK,[(header::CACHE_CONTROL,"no-store")],Json(value)).into_response()}
fn invalid()->Response {fail(NodeError::Invalid)}
fn denied()->Response {fail(NodeError::Denied)}
fn unauth()->Response {error(StatusCode::UNAUTHORIZED,"unauthorized","Authentication required")}
async fn session(s:&StateData,h:&HeaderMap)->Result<PgAuthenticatedSession,Response> {
    match s.auth.authenticate(h).await {Ok(Some(v))=>Ok(v),Ok(None)=>Err(unauth()),Err(StatusCode::UNAUTHORIZED)=>Err(unauth()),Err(StatusCode::BAD_REQUEST)=>Err(invalid()),Err(StatusCode::FORBIDDEN)=>Err(denied()),Err(_)=>Err(fail(NodeError::Unavailable))}
}
fn tenant(s:&str)->Result<TenantId,Response> {TenantId::parse(s).map_err(|_|denied())}
/// Construct both auth and Node capability from the same checked identity pool.
pub async fn pg_nodes_router(auth:PgSessionAuthority,origin:String,origins:HashSet<String>)->Result<Router,NodeError> {
    if !origins.contains(&origin) {return Err(NodeError::Invalid)}
    let nodes=PgNodeAuthority::open(&auth.checked_store()).await?;
    let peer_reader=PgNodePeerReader::open(&auth.checked_store()).await?;
    let state=Arc::new(StateData{auth,nodes,peers:peer_reader,origin,origins});
    Ok(Router::new()
        .route("/api/v1/tenants/{tenant}/nodes/challenges",post(challenge))
        .route("/api/v1/tenants/{tenant}/nodes/enrollments",post(enroll))
        .route("/api/v1/tenants/{tenant}/nodes/me",get(status))
        .route("/api/v1/tenants/{tenant}/nodes/me/peers",get(peers))
        .route("/api/v1/tenants/{tenant}/nodes/me/peers/{peer_node_id}",get(peer))
        .route("/api/v1/tenants/{tenant}/nodes/{node_id}",delete(revoke)).with_state(state))
}
async fn challenge(State(s):State<Arc<StateData>>,Path(raw):Path<String>,h:HeaderMap,b:Body)->Response {
    let session=match session(&s,&h).await {Ok(v)=>v,Err(e)=>return e};
    if !origin_allowed(&h,&s.origins){return denied()}
    let value:serde_json::Value=match json_body(&h,b).await {Ok(v)=>v,Err(_)=>return invalid()};if value!=json!({}){return invalid()}
    let tenant=match tenant(&raw){Ok(v)=>v,Err(e)=>return e};
    match s.nodes.challenge(&session,&tenant,&s.origin).await {Ok(v)=>ok(json!({"challengeId":v.id,"nonce":v.nonce,"expiresAt":v.expires_at})),Err(e)=>fail(e)}
}
async fn enroll(State(s):State<Arc<StateData>>,Path(raw):Path<String>,h:HeaderMap,b:Body)->Response {
    let session=match session(&s,&h).await {Ok(v)=>v,Err(e)=>return e};
    if !origin_allowed(&h,&s.origins){return denied()}
    let input:Enrollment=match json_body(&h,b).await {Ok(v)=>v,Err(_)=>return invalid()};
    let tenant=match tenant(&raw){Ok(v)=>v,Err(e)=>return e};
    match s.nodes.enroll(&session,&tenant,&s.origin,&input.proof,&input.signature).await {Ok((binding,credential))=>ok(json!({"nodeId":binding.node_id,"credential":credential})),Err(e)=>fail(e)}
}
async fn status(State(s):State<Arc<StateData>>,Path(raw):Path<String>,h:HeaderMap)->Response {
    let token=match bearer(&h){Some(v)=>v,None=>return unauth()};let tenant=match tenant(&raw){Ok(v)=>v,Err(e)=>return e};
    match s.nodes.credential_in_tenant(token,&tenant).await {Ok(v)=>{let b=v.binding();ok(json!({"nodeId":b.node_id,"localNodeId":b.local_node_id,"status":"active"}))},Err(NodeCredentialError::Unavailable)=>fail(NodeError::Unavailable),Err(NodeCredentialError::Denied)=>denied(),Err(NodeCredentialError::InvalidCredential)=>unauth()}
}
async fn peers(State(s):State<Arc<StateData>>,Path(raw):Path<String>,h:HeaderMap)->Response {
    let token=match bearer(&h){Some(v)=>v,None=>return unauth()};let tenant=match tenant(&raw){Ok(v)=>v,Err(e)=>return e};
    let (b,peers)=match s.peers.read(token,&tenant).await {Ok(v)=>v,Err(NodeCredentialError::Unavailable)=>return fail(NodeError::Unavailable),Err(NodeCredentialError::Denied)=>return denied(),Err(NodeCredentialError::InvalidCredential)=>return unauth()};
    ok(json!({"nodeId":b.node_id,"localNodeId":b.local_node_id,"ownerPrincipalId":b.principal,"serverOrigin":s.origin,"peers":peers.iter().map(|p|json!({"peerNodeId":p.node_id,"peerLocalNodeId":p.local_node_id})).collect::<Vec<_>>()}))
}
async fn peer(State(s):State<Arc<StateData>>,Path((raw,peer)):Path<(String,String)>,h:HeaderMap)->Response {
    let token=match bearer(&h){Some(v)=>v,None=>return unauth()};let tenant=match tenant(&raw){Ok(v)=>v,Err(e)=>return e};
    let (b,peers)=match s.peers.read(token,&tenant).await {Ok(v)=>v,Err(NodeCredentialError::Unavailable)=>return fail(NodeError::Unavailable),Err(NodeCredentialError::Denied)=>return denied(),Err(NodeCredentialError::InvalidCredential)=>return unauth()};
    let target=match peers.into_iter().find(|p|p.node_id==peer) {Some(v)=>v,None=>return denied()};
    ok(json!({"nodeId":b.node_id,"localNodeId":b.local_node_id,"ownerPrincipalId":b.principal,"serverOrigin":s.origin,"peerNodeId":target.node_id,"peerLocalNodeId":target.local_node_id}))
}
async fn revoke(State(s):State<Arc<StateData>>,Path((raw,node)):Path<(String,String)>,h:HeaderMap)->Response {
    let session=match session(&s,&h).await {Ok(v)=>v,Err(e)=>return e};if !origin_allowed(&h,&s.origins){return denied()}
    let tenant=match tenant(&raw){Ok(v)=>v,Err(e)=>return e};match s.nodes.revoke(&session,&tenant,&node).await {Ok(())=>ok(json!({"revoked":true})),Err(e)=>fail(e)}
}
