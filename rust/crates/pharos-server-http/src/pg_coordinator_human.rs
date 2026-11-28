//! Checked reviewer HTTP adapter for coordinator-origin HumanRequests.
use axum::{body::{to_bytes,Body},extract::{Path,State},http::{header,HeaderMap,StatusCode},response::{IntoResponse,Response},routing::{get,post},Json,Router};
use pharos_server::{business::{BusinessError,BusinessLedger,BusinessScope},human_requests::Answer,identity::PgSessionAuthority,TenantId};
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
pub async fn postgres_coordinator_human_router(authority:PgSessionAuthority,origins:HashSet<String>)->Result<Router,&'static str>{
 let ledger=BusinessLedger::open_postgres(&authority.checked_store()).await.map_err(|_|"business unavailable")?;
 Ok(Router::new().route("/api/v1/tenants/{tenant}/channels/{channel}/superagent-human-requests",get(list)).route("/api/v1/tenants/{tenant}/channels/{channel}/superagent-human-requests/{id}/view",post(view)).route("/api/v1/tenants/{tenant}/channels/{channel}/superagent-human-requests/{id}/decisions",post(decide)).with_state(Arc::new(App{authority,ledger,origins})))
}
#[derive(Deserialize)] #[serde(rename_all="camelCase",deny_unknown_fields)] struct View {revision:i64,source_hash:String}
#[derive(Deserialize)] #[serde(rename_all="camelCase",deny_unknown_fields)] struct Decision {revision:i64,source_hash:String,answer:Answer}
async fn list(State(s):State<Arc<App>>,Path((t,c)):Path<(String,String)>,h:HeaderMap)->Response{
 let actor=match scope(&s,&h,&t).await{Ok(x)=>x,Err(e)=>return e};
 match actor.pg_coordinator_human_list(&c).await {Ok(requests)=>response(StatusCode::OK,json!({"requests":requests})),Err(e)=>failure(e)}
}
async fn view(State(s):State<Arc<App>>,Path((t,c,id)):Path<(String,String,String)>,h:HeaderMap,b:Body)->Response{
 if let Err(e)=request_key(&h,&s.origins){return e} let actor=match scope(&s,&h,&t).await{Ok(x)=>x,Err(e)=>return e};
 let v:View=match parse(&h,b).await{Ok(x)=>x,Err(e)=>return e};
 match actor.pg_coordinator_human_view(&c,&id,v.revision,&v.source_hash).await{Ok(())=>response(StatusCode::OK,json!({"viewed":true})),Err(e)=>failure(e)}
}
async fn decide(State(s):State<Arc<App>>,Path((t,c,id)):Path<(String,String,String)>,h:HeaderMap,b:Body)->Response{
 let key=match request_key(&h,&s.origins){Ok(x)=>x.to_owned(),Err(e)=>return e}; let actor=match scope(&s,&h,&t).await{Ok(x)=>x,Err(e)=>return e};
 let v:Decision=match parse(&h,b).await{Ok(x)=>x,Err(e)=>return e};
 match actor.pg_coordinator_human_decide(&c,&id,v.revision,&v.source_hash,&key,&v.answer).await{Ok(id)=>response(StatusCode::OK,json!({"decisionId":id})),Err(e)=>failure(e)}
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reviewer_mutations_require_one_exact_origin_and_key() {
        let origins=HashSet::from(["https://fixture.example".to_owned()]);
        let mut headers=HeaderMap::new();
        assert!(request_key(&headers,&origins).is_err());
        headers.append(header::ORIGIN,"https://fixture.example".parse().unwrap());
        headers.append("idempotency-key","fixture-key".parse().unwrap());
        assert_eq!(request_key(&headers,&origins).unwrap(),"fixture-key");
        headers.append(header::ORIGIN,"https://foreign.example".parse().unwrap());
        assert!(request_key(&headers,&origins).is_err());
    }
    #[test]
    fn reviewer_payload_is_strict_and_machine_bearer_is_rejected() {
        assert!(serde_json::from_str::<View>(r#"{"revision":1,"sourceHash":"x","extra":true}"#).is_err());
        assert!(serde_json::from_str::<Decision>(r#"{"revision":1,"sourceHash":"x","answer":{"optionId":"yes","text":null,"extra":true}}"#).is_err());
        let mut headers=HeaderMap::new(); headers.append(header::AUTHORIZATION,"Bearer pha1_fixture".parse().unwrap());
        assert_eq!(human_header_check(&headers).err().unwrap().status(),StatusCode::UNAUTHORIZED);
    }
}
