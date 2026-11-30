//! Checked human-session callers for PostgreSQL execution targets and dispatch.
//! Domain capability owns all authorization, locks and operation receipts.
use axum::{body::{Body,to_bytes},extract::{Path,State},http::{HeaderMap,StatusCode,header},response::{IntoResponse,Response},routing::{get,post},Json,Router};
use pharos_api::hosted::DispatchTask;
use pharos_server::{TenantId,identity::PgSessionAuthority,business::{PgHumanWorker,HumanBusinessError}};
use serde_json::{json,Value};
use std::{collections::HashSet,sync::Arc};
struct Data {auth:PgSessionAuthority,origins:HashSet<String>}
fn err(status:StatusCode,code:&'static str)->Response {(status,[(header::CACHE_CONTROL,"no-store")],Json(json!({"error":{"code":code}}))).into_response()}
fn failure(e:HumanBusinessError)->Response {match e {HumanBusinessError::Invalid=>err(StatusCode::BAD_REQUEST,"invalidRequest"),HumanBusinessError::Denied=>err(StatusCode::FORBIDDEN,"forbidden"),HumanBusinessError::Conflict=>err(StatusCode::CONFLICT,"conflict"),HumanBusinessError::UnknownCommit=>err(StatusCode::SERVICE_UNAVAILABLE,"unavailable"),_=>err(StatusCode::SERVICE_UNAVAILABLE,"unavailable")}}
fn ok(v:Value)->Response {([(header::CACHE_CONTROL,"no-store")],Json(v)).into_response()}
fn auth_failure(status:StatusCode)->Response {match status {StatusCode::BAD_REQUEST=>err(status,"invalidRequest"),StatusCode::UNAUTHORIZED=>err(status,"unauthorized"),StatusCode::FORBIDDEN=>err(status,"forbidden"),_=>err(StatusCode::SERVICE_UNAVAILABLE,"unavailable")}}
async fn worker(s:&Data,h:&HeaderMap,raw:&str)->Result<PgHumanWorker,Response> {
 let tenant=TenantId::parse(raw).map_err(|_|err(StatusCode::FORBIDDEN,"forbidden"))?;
 let proof=match s.auth.authenticate(h).await {Ok(Some(v))=>v,Ok(None)=>return Err(err(StatusCode::UNAUTHORIZED,"unauthorized")),Err(status)=>return Err(auth_failure(status))};
 PgHumanWorker::open(&s.auth.checked_store(),&tenant,&proof).await.map_err(failure)
}
fn origin(h:&HeaderMap,origins:&HashSet<String>)->bool {let mut v=h.get_all(header::ORIGIN).iter();matches!((v.next(),v.next()),(Some(x),None) if x.to_str().ok().is_some_and(|s|s.is_ascii()&&s!="null"&&origins.contains(s)))}
fn key(h:&HeaderMap)->Option<&str>{let mut v=h.get_all("idempotency-key").iter();match(v.next(),v.next()){(Some(x),None)=>x.to_str().ok(),_=>None}}
async fn body(h:&HeaderMap,b:Body)->Result<DispatchTask,Response>{let mut v=h.get_all(header::CONTENT_TYPE).iter();let c=match(v.next(),v.next()){(Some(x),None)=>x.to_str().ok(),_=>None};if c.and_then(|s|s.split(';').next()).map(str::trim)!=Some("application/json"){return Err(err(StatusCode::BAD_REQUEST,"invalidRequest"))}let bytes=to_bytes(b,16384).await.map_err(|_|err(StatusCode::BAD_REQUEST,"invalidRequest"))?;serde_json::from_slice(&bytes).map_err(|_|err(StatusCode::BAD_REQUEST,"invalidRequest"))}
pub fn pg_human_worker_router(auth:PgSessionAuthority,origins:HashSet<String>)->Router {
 let state=Arc::new(Data{auth,origins});Router::new().route("/api/v1/tenants/{tenant}/channels/{channel}/execution-targets",get(targets)).route("/api/v1/tenants/{tenant}/tasks/{thread}/dispatch",post(dispatch)).route("/api/v1/tenants/{tenant}/tasks/{thread}/dispatch/receipt",post(dispatch_receipt)).with_state(state)
}
async fn targets(State(s):State<Arc<Data>>,Path((tenant,channel)):Path<(String,String)>,h:HeaderMap)->Response {
 let worker=match worker(&s,&h,&tenant).await{Ok(v)=>v,Err(e)=>return e};
 match worker.targets(&channel).await {Ok(values)=>ok(json!({"targets":values.into_iter().map(|v|json!({"nodeId":v.node_id,"grantId":v.grant_id,"sessionRef":v.session_ref,"projectRef":v.project_ref,"revision":v.revision,"expiresAt":v.expires_at})).collect::<Vec<_>>()})),Err(e)=>failure(e)}
}
// This POST is a read-only exact-request lookup; absence is not a noncommit proof.
async fn dispatch_receipt(State(s):State<Arc<Data>>,Path((tenant,thread)):Path<(String,String)>,h:HeaderMap,b:Body)->Response {
 let worker=match worker(&s,&h,&tenant).await{Ok(v)=>v,Err(e)=>return e};if !origin(&h,&s.origins){return err(StatusCode::FORBIDDEN,"forbidden")}
 let k=match key(&h){Some(v)=>v,None=>return err(StatusCode::BAD_REQUEST,"invalidRequest")};let v=match body(&h,b).await{Ok(v)=>v,Err(e)=>return e};
 match worker.dispatch_receipt(k,&thread,&v.node_id,&v.grant_id,v.expected_revision).await {Ok(Some(operation))=>ok(json!({"operationId":operation,"dispatchAcceptance":"accepted"})),Ok(None)=>err(StatusCode::NOT_FOUND,"notFound"),Err(e)=>failure(e)}
}
async fn dispatch(State(s):State<Arc<Data>>,Path((tenant,thread)):Path<(String,String)>,h:HeaderMap,b:Body)->Response {
 let worker=match worker(&s,&h,&tenant).await{Ok(v)=>v,Err(e)=>return e};if !origin(&h,&s.origins){return err(StatusCode::FORBIDDEN,"forbidden")}
 let k=match key(&h){Some(v)=>v,None=>return err(StatusCode::BAD_REQUEST,"invalidRequest")};let v=match body(&h,b).await{Ok(v)=>v,Err(e)=>return e};
 match worker.dispatch(k,&thread,&v.node_id,&v.grant_id,v.expected_revision).await {Ok(operation)=>ok(json!({"operationId":operation,"dispatchAcceptance":"accepted"})),Err(e)=>failure(e)}
}
#[cfg(test)]
mod tests {
 use super::*;
 use axum::http::HeaderValue;
 #[test] fn origin_and_idempotency_are_single_valued() {
  let mut h=HeaderMap::new();let allowed=HashSet::from(["https://fixture.invalid".to_owned()]);
  h.append(header::ORIGIN,HeaderValue::from_static("https://fixture.invalid"));h.append("idempotency-key",HeaderValue::from_static("one"));assert!(origin(&h,&allowed));assert_eq!(key(&h),Some("one"));
  h.append(header::ORIGIN,HeaderValue::from_static("https://fixture.invalid"));h.append("idempotency-key",HeaderValue::from_static("two"));assert!(!origin(&h,&allowed));assert!(key(&h).is_none());
 }
 #[test] fn authentication_errors_keep_contract_status() {
  assert_eq!(auth_failure(StatusCode::BAD_REQUEST).status(),StatusCode::BAD_REQUEST);
  assert_eq!(auth_failure(StatusCode::UNAUTHORIZED).status(),StatusCode::UNAUTHORIZED);
  assert_eq!(auth_failure(StatusCode::FORBIDDEN).status(),StatusCode::FORBIDDEN);
  assert_eq!(auth_failure(StatusCode::INTERNAL_SERVER_ERROR).status(),StatusCode::SERVICE_UNAVAILABLE);
 }
 #[tokio::test] async fn unknown_commit_uses_contract_unavailable_without_retry() {
  let response=failure(HumanBusinessError::UnknownCommit);
  assert_eq!(response.status(),StatusCode::SERVICE_UNAVAILABLE);
  let bytes=to_bytes(response.into_body(),1024).await.unwrap();
  let value:Value=serde_json::from_slice(&bytes).unwrap();
  assert_eq!(value,json!({"error":{"code":"unavailable"}}));
 }
 #[tokio::test] async fn typed_dispatch_and_size_are_enforced() {
  let mut h=HeaderMap::new();h.insert(header::CONTENT_TYPE,HeaderValue::from_static("application/json"));
  assert!(body(&h,Body::from(r#"{"nodeId":"n","grantId":"g","expectedRevision":1}"#)).await.is_ok());
  assert!(body(&h,Body::from(r#"{"nodeId":"n","grantId":"g","expectedRevision":1,"unknown":true}"#)).await.is_err());
  assert!(body(&h,Body::from(vec![b' ';16385])).await.is_err());
 }
}
