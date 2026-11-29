//! Test-only BetterAuth fixture; include as a private pharos-server test module.
//! All trace output is intercepted before auth starts. Never derive Debug or print values.
use crate::identity::{
    build_auth_with_policy, CheckedIdentity, PgAuthenticatedSession, PgIdentityStore,
    PgSessionAuthority, SignupPolicy,
};
use axum::http::{header, HeaderMap};
use better_auth::seaorm::sea_orm::{ConnectionTrait, DbBackend, Statement};
use better_auth::{prelude::HttpMethod, server_api::EndpointInput, AuthConfig};
use std::{
    collections::HashMap,
    fmt,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};
use tracing::{
    field::{Field, Visit},
    instrument::WithSubscriber,
    span::{Attributes, Id, Record},
    Event, Subscriber,
};
use tracing_subscriber::{
    filter::LevelFilter,
    layer::{Context, SubscriberExt},
    Layer,
};

// Private, no Debug/Serialize. Header accessor is for in-process requests only.
pub(super) struct Person {
    pub principal: String,
    pub session_id: String,
    pub org: String,
    pub member: String,
    cookie: String,
    pub proof: PgAuthenticatedSession,
}
impl Person {
    pub(super) fn cookie(&self) -> &str {
        &self.cookie
    }
    pub(super) fn headers(&self) -> Result<HeaderMap, ()> {
        let mut h = HeaderMap::new();
        h.insert(header::COOKIE, self.cookie.parse().map_err(|_| ())?);
        Ok(h)
    }
}
pub(super) struct Identities {
    pub first: Person,
    pub second: Person,
    pub second_member_in_first_org: String,
}

fn hdr(cookie: &str) -> HashMap<String, String> {
    HashMap::from([("cookie".to_owned(), cookie.to_owned())])
}

async fn member(store: &PgIdentityStore, org: &str, principal: &str) -> Result<String, ()> {
    let rows=store.database().query_all_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT id FROM pharos_identity.member WHERE \"organizationId\"=$1 AND \"userId\"=$2 ORDER BY id LIMIT 2",vec![org.into(),principal.into()])).await.map_err(|_|())?;
    if rows.len() != 1 {
        return Err(());
    }
    rows[0].try_get("", "id").map_err(|_| ())
}
/// Fresh synthetic PG only. `needles` includes original URLs and encoded/decoded passwords.
/// The caller must also use an equally non-outputting subscriber for subsequent work.
pub(super) fn create<'a>(
    store: &'a PgIdentityStore,
    config: AuthConfig,
    needles: Vec<String>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Identities, ()>> + Send + 'a>> {
    Box::pin(async move {
        let guard = super::super::receipt_trace::Guard::new(Vec::new());
        for n in needles {
            guard.add(&n)
        }
        let password = "synthetic-fixture-password-903875";
        guard.add(password);
        let outcome=async {
  let checked=CheckedIdentity::from(store.clone());let trusted=build_auth_with_policy(config.clone(),&checked,SignupPolicy::BootstrapOnly).await.map_err(|_|())?;
  let authority=PgSessionAuthority::new(config,store).await.map_err(|_|())?;
  let signup=|email:&'static str,name:&'static str| trusted.call_endpoint(HttpMethod::Post,"/sign-up/email",EndpointInput{body:Some(serde_json::json!({"email":email,"name":name,"password":password})),..Default::default()});
  let first=signup("first@fixture.invalid","First").await.map_err(|_|())?;
  let first_cookie=first.headers.get_all("set-cookie").find_map(|s|s.split(';').next().filter(|v|v.contains("session_token=")).map(str::to_owned)).ok_or(())?;guard.add(&first_cookie);if let Some((_,v))=first_cookie.split_once('='){guard.add(v)}
  let fbody=first.body.json().map_err(|_|())?.ok_or(())?;if let Some(t)=fbody["token"].as_str(){guard.add(t)}let first_id=fbody["user"]["id"].as_str().ok_or(())?.to_owned();
  let organization=|c:&str,name:&str,slug:&str| trusted.call_endpoint(HttpMethod::Post,"/organization/create",EndpointInput{headers:Some(hdr(c)),body:Some(serde_json::json!({"name":name,"slug":slug})),..Default::default()});
  let org_a=organization(&first_cookie,"Fixture A","fixture-a").await.map_err(|_|())?.body.json().map_err(|_|())?.ok_or(())?["id"].as_str().ok_or(())?.to_owned();
  let invite=trusted.call_endpoint(HttpMethod::Post,"/organization/invite-member",EndpointInput{headers:Some(hdr(&first_cookie)),body:Some(serde_json::json!({"organizationId":org_a,"email":"second@fixture.invalid","role":"member"})),..Default::default()}).await.map_err(|_|())?.body.json().map_err(|_|())?.ok_or(())?;
  let invitation=invite["id"].as_str().ok_or(())?.to_owned();
  let second=signup("second@fixture.invalid","Second").await.map_err(|_|())?;let second_cookie=second.headers.get_all("set-cookie").find_map(|s|s.split(';').next().filter(|v|v.contains("session_token=")).map(str::to_owned)).ok_or(())?;guard.add(&second_cookie);if let Some((_,v))=second_cookie.split_once('='){guard.add(v)}
  let second_body=second.body.json().map_err(|_|())?.ok_or(())?;if let Some(t)=second_body["token"].as_str(){guard.add(t)}let second_id=second_body["user"]["id"].as_str().ok_or(())?.to_owned();
  let accepted=trusted.call_endpoint(HttpMethod::Post,"/organization/accept-invitation",EndpointInput{headers:Some(hdr(&second_cookie)),body:Some(serde_json::json!({"invitationId":invitation})),..Default::default()}).await.map_err(|_|())?.body.json().map_err(|_|())?.ok_or(())?;
  let second_in_first=accepted["member"]["id"].as_str().ok_or(())?.to_owned();
  let org_b=organization(&second_cookie,"Fixture B","fixture-b").await.map_err(|_|())?.body.json().map_err(|_|())?.ok_or(())?["id"].as_str().ok_or(())?.to_owned();
  let get=|c:&str|->Result<HeaderMap,()>{let mut h=HeaderMap::new();h.insert(header::COOKIE,c.parse().map_err(|_|())?);Ok(h)};
  let pa=authority.authenticate(&get(&first_cookie)?).await.map_err(|_|())?.ok_or(())?;let pb=authority.authenticate(&get(&second_cookie)?).await.map_err(|_|())?.ok_or(())?;
  guard.add(pa.session_id());guard.add(pb.session_id());
  if pa.principal()!=first_id||pb.principal()!=second_id||first_id==second_id||org_a==org_b{return Err(())}
  let ma=member(store,&org_a,&first_id).await?;let mb=member(store,&org_b,&second_id).await?;
  if member(store,&org_a,&second_id).await?!=second_in_first{return Err(())}
  let first=Person{principal:first_id,session_id:pa.session_id().to_owned(),org:org_a,member:ma,cookie:first_cookie,proof:pa};
  let second=Person{principal:second_id,session_id:pb.session_id().to_owned(),org:org_b,member:mb,cookie:second_cookie,proof:pb};
  Ok(Identities{first,second,second_member_in_first_org:second_in_first})
 }.with_subscriber(guard.subscriber()).await;
        if !guard.safe_and_observed() {
            return Err(());
        }
        outcome
    })
}
