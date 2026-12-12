//! PostgreSQL Channel-main HTTP adapter; human session only, no SQLite fallback.
use axum::{body::{to_bytes,Body},extract::{Path,Query,State},http::{header,HeaderMap,StatusCode},response::{IntoResponse,Response},routing::get,Json,Router};
use pharos_server::{business::{BusinessChannelMessage,BusinessError,BusinessLedger,BusinessScope},identity::PgSessionAuthority,TenantId};
use serde::Deserialize;
use serde_json::{json,Value};
use std::{collections::HashSet,sync::Arc};
struct App {authority:PgSessionAuthority,ledger:BusinessLedger,origins:HashSet<String>}
fn response(status:StatusCode,value:Value)->Response {(status,[(header::CACHE_CONTROL,"no-store")],Json(value)).into_response()}
fn error(status:StatusCode,code:&str)->Response {response(status,json!({"error":{"code":code}}))}
fn failure(e:BusinessError)->Response {match e {BusinessError::Invalid=>error(StatusCode::BAD_REQUEST,"invalidRequest"),BusinessError::Denied=>error(StatusCode::FORBIDDEN,"forbidden"),BusinessError::NotFound=>error(StatusCode::NOT_FOUND,"notFound"),BusinessError::Conflict=>error(StatusCode::CONFLICT,"conflict"),_=>error(StatusCode::SERVICE_UNAVAILABLE,"unavailable")}}
fn valid_key(s:&str)->bool {!s.is_empty()&&s!="."&&s!=".."&&s.len()<=128&&s.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'-'|b'_'|b'.'|b'~'))}
fn agent_token(h:&HeaderMap)->Option<&str>{let mut v=h.get_all(header::AUTHORIZATION).iter();match (v.next(),v.next()){(Some(x),None)=>x.to_str().ok().and_then(|s|s.strip_prefix("Bearer ")).filter(|t|t.starts_with("pha1_")),_=>None}}
fn key(h:&HeaderMap)->Option<&str>{let mut v=h.get_all("idempotency-key").iter();match (v.next(),v.next()){(Some(x),None)=>x.to_str().ok().filter(|s|valid_key(s)),_=>None}}
fn origin(h:&HeaderMap,allowed:&HashSet<String>)->bool {
    crate::human_client::origin(h, allowed)
}
async fn scope(s:&App,h:&HeaderMap,tenant:&str)->Result<BusinessScope,Response>{
    // Match the currently mounted Channel stream contract: cookie only.
    if !crate::human_client::human_headers(h){return Err(error(StatusCode::UNAUTHORIZED,"unauthorized"))}
    let proof=s.authority.authenticate(h).await.map_err(|status|if status==StatusCode::BAD_REQUEST {error(status,"invalidRequest")}else{error(StatusCode::SERVICE_UNAVAILABLE,"unavailable")})?.ok_or_else(||error(StatusCode::UNAUTHORIZED,"unauthorized"))?;
    let id=TenantId::parse(tenant).map_err(|_|error(StatusCode::FORBIDDEN,"forbidden"))?;
    s.ledger.bind_postgres(&id,proof).await.map_err(failure)
}
fn message(x:BusinessChannelMessage,name:Option<&String>)->Value {let mut v=json!({"id":x.id,"channelId":x.channel_id,"author":{"kind":x.author.kind,"actorId":x.author.actor_id,"ownerPrincipalId":x.author.owner_principal_id,"sessionRef":x.author.session_ref,"origin":x.author.origin,"homeTenantId":x.author.home_tenant_id},"body":x.body,"replyToMessageId":x.reply_to_message_id,"createdAtMs":x.created_at_ms});if let Some(name)=name {v["author"]["displayName"]=json!(name)}v}
#[derive(Deserialize)] #[serde(deny_unknown_fields)] struct Page {window:Option<String>,before:Option<String>,after:Option<String>,limit:Option<u32>}
fn valid_cursor(s:&str)->bool {!s.is_empty()&&s.len()<=256&&!s.chars().any(char::is_control)}
pub async fn postgres_channel_stream_router(authority:PgSessionAuthority,origins:HashSet<String>)->Result<Router,&'static str>{
    let ledger=BusinessLedger::open_postgres(&authority.checked_store()).await.map_err(|_|"business unavailable")?;
    Ok(Router::new().route("/api/v1/tenants/{tenant}/channels/{channel}/messages",get(list).post(send)).route("/api/v1/tenants/{tenant}/channels/{channel}/messages/requests/{request}",get(request)).with_state(Arc::new(App{authority,ledger,origins})))
}
async fn list(State(s):State<Arc<App>>,Path((tenant,ch)):Path<(String,String)>,h:HeaderMap,query:Result<Query<Page>,axum::extract::rejection::QueryRejection>)->Response{
    let Query(page)=match query{Ok(q)=>q,Err(_)=>return failure(BusinessError::Invalid)};
    let scope=match scope(&s,&h,&tenant).await {Ok(x)=>x,Err(e)=>return e};let limit=page.limit.unwrap_or(50);
    if !(1..=100).contains(&limit)||page.before.as_ref().is_some_and(|v|!valid_cursor(v))||page.after.as_ref().is_some_and(|v|!valid_cursor(v)){return error(StatusCode::BAD_REQUEST,"invalidRequest")}
    let latest=match page.window.as_deref(){None if page.before.is_none()=>page.after.is_none(),Some("latest") if page.after.is_none()=>true,_=>return error(StatusCode::BAD_REQUEST,"invalidRequest")};
    match scope.pg_channel_page(&ch,page.before.as_deref(),page.after.as_deref(),limit).await {Err(e)=>failure(e),Ok(rows)=>{let cursor=if rows.len()==limit as usize {if latest{rows.first()}else{rows.last()}.map(|m|m.id.clone())}else{None};let ids=rows.iter().map(|m|m.id.clone()).collect::<Vec<_>>();let names=scope.message_author_names(&ids).await.unwrap_or_default();let messages:Vec<_>=rows.into_iter().map(|m|{let name=names.get(&m.id);message(m,name)}).collect();if latest{response(StatusCode::OK,json!({"messages":messages,"previousCursor":cursor}))}else{response(StatusCode::OK,json!({"messages":messages,"nextCursor":cursor}))}}}
}
fn client_origin(h:&HeaderMap)->Option<pharos_server::business::ClientOrigin>{
    let kind=h.get("x-pharos-client").and_then(|v|v.to_str().ok())?;
    pharos_server::business::ClientOrigin::parse(kind,h.get("x-pharos-client-instance").and_then(|v|v.to_str().ok()),h.get("x-pharos-node-id").and_then(|v|v.to_str().ok()))
}
async fn send(State(s):State<Arc<App>>,Path((tenant,ch)):Path<(String,String)>,h:HeaderMap,body:Body)->Response{
    if !origin(&h,&s.origins){return error(StatusCode::FORBIDDEN,"forbidden")}
    let Some(k)=key(&h).map(str::to_owned) else{return error(StatusCode::BAD_REQUEST,"invalidRequest")};
    if h.get(header::CONTENT_TYPE).and_then(|v|v.to_str().ok()).and_then(|v|v.split(';').next()).map(str::trim)!=Some("application/json"){return error(StatusCode::BAD_REQUEST,"invalidRequest")}
    let bytes=match to_bytes(body,17000).await{Ok(x)=>x,Err(_)=>return error(StatusCode::BAD_REQUEST,"invalidRequest")};
    let data:pharos_api::channel_stream::SendChannelMessage=match serde_json::from_slice(&bytes){Ok(x)=>x,Err(_)=>return error(StatusCode::BAD_REQUEST,"invalidRequest")};
    if !data.target_member_ids.is_empty(){return error(StatusCode::NOT_IMPLEMENTED,"unsupportedOperation")}
    if data.body.trim().is_empty()||data.body.len()>16384{return error(StatusCode::BAD_REQUEST,"invalidRequest")}
    // A pha1_ bearer is an Agent credential, never a human session.
    if let Some(token)=agent_token(&h) {
        let id=match TenantId::parse(&tenant){Ok(id)=>id,Err(_)=>return error(StatusCode::FORBIDDEN,"forbidden")};
        return match pharos_server::business::pg_agent_channel_send(&s.authority.checked_store(),&id,token,&ch,data.body.trim(),&k).await {Ok(x)=>response(StatusCode::OK,message(x,None)),Err(e)=>failure(e)};
    }
    let scope=match scope(&s,&h,&tenant).await{Ok(x)=>x,Err(e)=>return e};
    let origin=client_origin(&h);
    match scope.pg_channel_reply_with_origin(&ch,&data.body,&k,data.reply_to_message_id.as_deref(),origin.as_ref()).await{Ok(x)=>{let names=scope.message_author_names(&[x.id.clone()]).await.unwrap_or_default();let name=names.get(&x.id);response(StatusCode::OK,message(x,name))},Err(e)=>failure(e)}
}
async fn request(State(s):State<Arc<App>>,Path((tenant,ch,k)):Path<(String,String,String)>,h:HeaderMap)->Response{
    let scope=match scope(&s,&h,&tenant).await{Ok(x)=>x,Err(e)=>return e};if !valid_key(&k){return error(StatusCode::BAD_REQUEST,"invalidRequest")}
    match scope.pg_channel_request(&ch,&k).await{Ok(x)=>{let names=scope.message_author_names(&[x.id.clone()]).await.unwrap_or_default();let name=names.get(&x.id);response(StatusCode::OK,message(x,name))},Err(e)=>failure(e)}
}
#[cfg(test)]
mod tests {
 use super::*;
 #[test] fn display_name_is_optional_and_preserves_author_identity() {
  let row=BusinessChannelMessage{id:"message".into(),channel_id:"channel".into(),author:pharos_server::business::BusinessAuthor{kind:"user".into(),actor_id:"actor".into(),owner_principal_id:"actor".into(),session_ref:None,origin:"local".into(),home_tenant_id:None},body:"hello".into(),reply_to_message_id:None,created_at_ms:1};
  let unnamed=message(row.clone(),None);assert!(unnamed["author"].get("displayName").is_none());
  let named=message(row,Some(&"Alice".to_owned()));assert_eq!(named["author"]["displayName"],"Alice");assert_eq!(named["author"]["actorId"],"actor");assert_eq!(named["author"]["ownerPrincipalId"],"actor");
 }
 #[test] fn key_and_cursor_boundaries_are_closed() {
  assert!(valid_key("valid-1~x"));assert!(!valid_key("."));assert!(!valid_key("bad key"));assert!(!valid_key(&"x".repeat(129)));
  assert!(valid_cursor("id"));assert!(!valid_cursor(""));assert!(!valid_cursor("a\n"));assert!(!valid_cursor(&"x".repeat(257)));
 }
 #[test] fn origin_requires_one_exact_value() {
  let mut h=HeaderMap::new();let origins=HashSet::from(["https://fixture.example".to_owned()]);
  h.append(header::ORIGIN,"https://fixture.example".parse().unwrap());assert!(origin(&h,&origins));
  h.append(header::ORIGIN,"https://fixture.example".parse().unwrap());assert!(!origin(&h,&origins));
 }
}
