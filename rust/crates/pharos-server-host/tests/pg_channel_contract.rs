//! Real HTTP contract control; requires disposable, initialized PG and an existing synthetic user.
use better_auth::{AuthConfig,integrations::axum::AxumIntegration};
use serde_json::{json,Value};
use tracing::instrument::WithSubscriber;
use std::{collections::HashSet,io::Read,os::unix::fs::{MetadataExt,OpenOptionsExt},path::PathBuf};

#[tokio::test]
#[ignore = "requires an owned PG business fixture and synthetic email/password"]
async fn pg_channel_router_returns_user_and_rejects_unknown_query() {
 let passed=run().await; assert!(passed,"PG Channel HTTP contract failed");
}
async fn run()->bool {
 let dispatch=tracing::Dispatch::new(tracing_subscriber::registry());
 let child_dispatch=dispatch.clone();
 let result=async {
  let path=PathBuf::from(std::env::var_os("PHAROS_PG_CHANNEL_CONTRACT_CONFIG").ok_or(())?);
  if !path.is_absolute(){return Err(())}
  let mut f=std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(path).map_err(|_|())?;
  let m=f.metadata().map_err(|_|())?;if !m.is_file()||m.uid()!=unsafe{libc::geteuid()}||m.mode()&0o7777!=0o600||m.len()>65536{return Err(())}
  let mut bytes=Vec::new();Read::by_ref(&mut f).take(65537).read_to_end(&mut bytes).map_err(|_|())?;if bytes.len()>65536{return Err(())}
  let cfg:Value=serde_json::from_slice(&bytes).map_err(|_|())?;
  let field=|k:&str|cfg.get(k).and_then(Value::as_str).map(str::to_owned).ok_or(());
  let db=field("app_url")?;let email=field("email")?;let password=field("password")?;let tenant=field("tenant")?;let channel=field("channel")?;
  let pg=pharos_server::identity::PgIdentityStore::open(&db).await.map_err(|_|())?;
  let listener=tokio::net::TcpListener::bind("127.0.0.1:0").await.map_err(|_|())?;let origin=format!("http://{}",listener.local_addr().map_err(|_|())?);
  let authority=pharos_server::identity::PgSessionAuthority::new(AuthConfig::new("synthetic-fixture-secret-0123456789abcdef").base_url(origin.clone()).base_path("/auth").trusted_origins(vec![origin.clone()]),&pg).await.map_err(|_|())?;
  let auth=authority.auth();let routes=pharos_server_http::pg_channel_stream::postgres_channel_stream_router(authority,HashSet::from([origin.clone()])).await.map_err(|_|())?;
  let app=axum::Router::new().nest("/auth",auth.clone().axum_router()).with_state(auth).merge(routes);
  let (stop,stopped)=tokio::sync::oneshot::channel::<()>();let mut server=tokio::spawn(async move {axum::serve(listener,app).with_graceful_shutdown(async{let _=stopped.await;}).await}.with_subscriber(child_dispatch));
  let scenario=async {
   let client=reqwest::Client::builder().timeout(std::time::Duration::from_secs(10)).build().map_err(|_|())?;
   let login=client.post(format!("{origin}/auth/sign-in/email")).header("Origin",&origin).json(&json!({"email":email,"password":password})).send().await.map_err(|_|())?;
   if !login.status().is_success(){return Err(())}let cookie=login.headers().get(reqwest::header::SET_COOKIE).and_then(|v|v.to_str().ok()).and_then(|s|s.split(';').next()).ok_or(())?.to_owned();
   let endpoint=format!("{origin}/api/v1/tenants/{tenant}/channels/{channel}/messages");
   let rejected=client.get(format!("{endpoint}?unknown=1")).header("Cookie",&cookie).send().await.map_err(|_|())?;
   if rejected.status()!=400||rejected.headers().get("cache-control").and_then(|v|v.to_str().ok())!=Some("no-store"){return Err(())}
   let error:Value=rejected.json().await.map_err(|_|())?;if error["error"]["code"]!="invalidRequest"{return Err(())}
   let sent=client.post(&endpoint).header("Cookie",&cookie).header("Origin",&origin).header("Idempotency-Key",format!("contract-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|_|())?.as_nanos())).json(&json!({"body":"synthetic contract message"})).send().await.map_err(|_|())?;
   if sent.status()!=200||sent.headers().get("cache-control").and_then(|v|v.to_str().ok())!=Some("no-store"){return Err(())}
   let body:Value=sent.json().await.map_err(|_|())?;if body["author"]["kind"]!="user"||body["author"]["origin"]!="local"||!body["author"]["homeTenantId"].is_null(){return Err(())}
   Ok(())
  }.await;
  let _=stop.send(());let stopped=match tokio::time::timeout(std::time::Duration::from_secs(10),&mut server).await {Ok(Ok(Ok(())))=>true,_=>{server.abort();let _=server.await;false}};
  if stopped {scenario} else {Err(())}
 }.with_subscriber(dispatch).await;
 result.is_ok()
}
