//! Generic Thread-origin HumanRequests; no coordinator source is caller-supplied.
use axum::{body::{to_bytes,Body},extract::{Path,Query,State},http::{header,HeaderMap,StatusCode},response::{IntoResponse,Response},routing::{get,post},Json,Router};
use pharos_server::{business::{BusinessError,BusinessLedger,BusinessScope},human_requests::{Answer,OptionItem,Spec},identity::PgSessionAuthority,TenantId};
use serde::Deserialize;use serde_json::{json,Value};use std::{collections::HashSet,sync::Arc};
struct App {authority:PgSessionAuthority,ledger:BusinessLedger,origins:HashSet<String>}
fn response(status:StatusCode,value:Value)->Response {(status,[(header::CACHE_CONTROL,"no-store")],Json(value)).into_response()}
fn error(status:StatusCode,code:&str)->Response{response(status,json!({"error":{"code":code}}))}
fn failure(e:BusinessError)->Response{match e {BusinessError::Invalid=>error(StatusCode::BAD_REQUEST,"invalidRequest"),BusinessError::Denied|BusinessError::NotFound=>error(StatusCode::NOT_FOUND,"notFound"),BusinessError::Conflict=>error(StatusCode::CONFLICT,"conflict"),_=>error(StatusCode::SERVICE_UNAVAILABLE,"unavailable")}}
fn human_header_check(h:&HeaderMap)->Result<(),Response>{
    let mut vals=h.get_all(header::AUTHORIZATION).iter();let first=vals.next();
    if vals.next().is_some()||(first.is_some()&&h.contains_key(header::COOKIE)){return Err(error(StatusCode::BAD_REQUEST,"invalidRequest"))}
    if let Some(value)=first {let text=value.to_str().map_err(|_|error(StatusCode::BAD_REQUEST,"invalidRequest"))?;let token=text.strip_prefix("Bearer ").ok_or_else(||error(StatusCode::BAD_REQUEST,"invalidRequest"))?;if token.is_empty()||token.bytes().any(|b|b.is_ascii_whitespace()||b.is_ascii_control()){return Err(error(StatusCode::BAD_REQUEST,"invalidRequest"))}if token.starts_with("phn1_")||token.starts_with("pha1_"){return Err(error(StatusCode::UNAUTHORIZED,"unauthorized"))}}
    Ok(())
}
async fn scope(s:&App,h:&HeaderMap,t:&str)->Result<BusinessScope,Response>{
    human_header_check(h)?;
    let proof=s.authority.authenticate(h).await.map_err(|status|if status==StatusCode::BAD_REQUEST{error(status,"invalidRequest")}else{error(StatusCode::SERVICE_UNAVAILABLE,"unavailable")})?.ok_or_else(||error(StatusCode::UNAUTHORIZED,"unauthorized"))?;
    let tenant=TenantId::parse(t).map_err(|_|error(StatusCode::FORBIDDEN,"forbidden"))?;s.ledger.bind_postgres(&tenant,proof).await.map_err(|e|match e{BusinessError::Denied=>error(StatusCode::FORBIDDEN,"forbidden"),other=>failure(other)})
}
fn request_key<'a>(h:&'a HeaderMap,origins:&HashSet<String>)->Result<&'a str,Response>{let mut os=h.get_all(header::ORIGIN).iter();if !matches!((os.next(),os.next()),(Some(v),None) if v.to_str().ok().is_some_and(|s|origins.contains(s))){return Err(error(StatusCode::FORBIDDEN,"forbidden"))}let mut ks=h.get_all("idempotency-key").iter();match (ks.next(),ks.next()){(Some(k),None)=>k.to_str().map_err(|_|error(StatusCode::BAD_REQUEST,"invalidRequest")),_=>Err(error(StatusCode::BAD_REQUEST,"invalidRequest"))}}
async fn parse<T:serde::de::DeserializeOwned>(h:&HeaderMap,b:Body)->Result<T,Response>{if h.get(header::CONTENT_TYPE).and_then(|v|v.to_str().ok()).and_then(|v|v.split(';').next()).map(str::trim)!=Some("application/json"){return Err(error(StatusCode::BAD_REQUEST,"invalidRequest"))}let bytes=to_bytes(b,16384).await.map_err(|_|error(StatusCode::BAD_REQUEST,"invalidRequest"))?;serde_json::from_slice(&bytes).map_err(|_|error(StatusCode::BAD_REQUEST,"invalidRequest"))}
pub async fn postgres_human_requests_router(authority:PgSessionAuthority,origins:HashSet<String>)->Result<Router,&'static str>{let ledger=BusinessLedger::open_postgres(&authority.checked_store()).await.map_err(|_|"business unavailable")?;Ok(Router::new().route("/api/v1/tenants/{tenant}/channels/{channel}/threads/{thread}/human-requests",post(create)).route("/api/v1/tenants/{tenant}/channels/{channel}/human-requests",get(list)).route("/api/v1/tenants/{tenant}/channels/{channel}/human-requests/{id}/decisions",post(decide)).with_state(Arc::new(App{authority,ledger,origins})))}
async fn create(State(s):State<Arc<App>>,Path((t,c,thread)):Path<(String,String,String)>,h:HeaderMap,b:Body)->Response{let k=match request_key(&h,&s.origins){Ok(x)=>x.to_owned(),Err(e)=>return e};let actor=match scope(&s,&h,&t).await{Ok(x)=>x,Err(e)=>return e};let v:pharos_api::human_requests::CreateRequest=match parse(&h,b).await{Ok(x)=>x,Err(e)=>return e};let spec=Spec{kind:v.kind,question:v.question,options:v.options.into_iter().map(|o|OptionItem{id:o.id,label:o.label}).collect(),eligible:v.eligible,expires_at:v.expires_at};match actor.pg_human_create(&c,&thread,&k,&spec).await{Ok(x)=>response(StatusCode::OK,json!({"request":x})),Err(e)=>failure(e)}}
#[derive(Deserialize)] #[serde(rename_all="camelCase",deny_unknown_fields)] struct Filter{thread_id:Option<String>}
async fn list(State(s):State<Arc<App>>,Path((t,c)):Path<(String,String)>,query:Result<Query<Filter>,axum::extract::rejection::QueryRejection>,h:HeaderMap)->Response{let Query(f)=match query{Ok(q)=>q,Err(_)=>return error(StatusCode::BAD_REQUEST,"invalidRequest")};let actor=match scope(&s,&h,&t).await{Ok(x)=>x,Err(e)=>return e};match actor.pg_human_list(&c,f.thread_id.as_deref()).await{Ok(x)=>response(StatusCode::OK,json!({"requests":x})),Err(e)=>failure(e)}}
async fn decide(State(s):State<Arc<App>>,Path((t,c,id)):Path<(String,String,String)>,h:HeaderMap,b:Body)->Response{let k=match request_key(&h,&s.origins){Ok(x)=>x.to_owned(),Err(e)=>return e};let actor=match scope(&s,&h,&t).await{Ok(x)=>x,Err(e)=>return e};let v:pharos_api::human_requests::DecideRequest=match parse(&h,b).await{Ok(x)=>x,Err(e)=>return e};let answer=Answer{option_id:v.answer.option_id,text:v.answer.text};match actor.pg_human_decide(&c,&id,v.revision,&k,&answer).await{Ok(x)=>response(StatusCode::OK,json!({"decision":x})),Err(e)=>failure(e)}}
#[cfg(test)]
mod tests {
 use super::*;
 #[test] fn mixed_duplicate_and_machine_auth_are_rejected_before_session_verification() {
  let mut h=HeaderMap::new();h.append(header::AUTHORIZATION,"Bearer synthetic".parse().unwrap());assert!(human_header_check(&h).is_ok());
  h.append(header::COOKIE,"synthetic=1".parse().unwrap());assert_eq!(human_header_check(&h).err().unwrap().status(),StatusCode::BAD_REQUEST);
  h.remove(header::COOKIE);h.append(header::AUTHORIZATION,"Bearer second".parse().unwrap());assert_eq!(human_header_check(&h).err().unwrap().status(),StatusCode::BAD_REQUEST);
  h.remove(header::AUTHORIZATION);h.append(header::AUTHORIZATION,"Bearer phn1_synthetic".parse().unwrap());assert_eq!(human_header_check(&h).err().unwrap().status(),StatusCode::UNAUTHORIZED);
 }
 #[test] fn key_requires_exact_origin_and_single_key() {
  let origins=HashSet::from(["https://fixture.example".to_owned()]);let mut h=HeaderMap::new();
  h.append(header::ORIGIN,"https://fixture.example".parse().unwrap());h.append("idempotency-key","key".parse().unwrap());
  assert_eq!(request_key(&h,&origins).ok(),Some("key"));
  h.append("idempotency-key","second".parse().unwrap());assert!(request_key(&h,&origins).is_err());
 }
}
