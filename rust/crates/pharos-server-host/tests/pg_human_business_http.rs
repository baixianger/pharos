//! Real BetterAuth session + PG business over a disposable loopback router only.
use better_auth::{AuthConfig, integrations::axum::AxumIntegration};
use pharos_server::identity::PgIdentityStore;
use serde_json::{json,Value};
use std::{collections::HashSet,os::unix::fs::{MetadataExt,PermissionsExt},path::PathBuf,fmt,sync::{Arc,atomic::{AtomicBool,AtomicUsize,Ordering}}};
use tracing::{Subscriber,Event,field::{Field,Visit},span::{Attributes,Id,Record},instrument::WithSubscriber};
use tracing_subscriber::{Layer,filter::LevelFilter,layer::{Context,SubscriberExt}};
// Test-only migration connection; never place the real URL in SeaORM Debug.
async fn fixture_owner(raw:&str)->Result<better_auth::seaorm::sea_orm::DatabaseConnection,()> {
 use better_auth::seaorm::sea_orm::{ConnectOptions,Database,sqlx::{ConnectOptions as _,postgres::PgConnectOptions}};
 let url=url::Url::parse(raw).map_err(|_|())?;
 if !matches!(url.scheme(),"postgres"|"postgresql")||url.host_str().is_none_or(str::is_empty)||url.username().is_empty()||url.password().is_none_or(str::is_empty)||url.path().trim_start_matches('/').is_empty()||url.fragment().is_some(){return Err(())}
 let mut seen=HashSet::new();for (k,v) in url.query_pairs(){if !matches!(k.as_ref(),"sslmode"|"sslrootcert"|"sslcert"|"sslkey")||v.is_empty()||!seen.insert(k.into_owned()){return Err(())}}
 let pg=raw.parse::<PgConnectOptions>().map_err(|_|())?.disable_statement_logging().options([("statement_timeout","15000"),("lock_timeout","5000")]);
 let mut options=ConnectOptions::new("postgres://placeholder:placeholder@127.0.0.1:1/placeholder".to_owned());
 options.max_connections(1).min_connections(1).sqlx_logging(false).record_stmt_in_spans(false).connect_timeout(std::time::Duration::from_secs(10)).acquire_timeout(std::time::Duration::from_secs(10)).map_sqlx_postgres_opts(move |_|pg.clone());
 Database::connect(options).await.map_err(|_|())
}
/// Keeps the same private fixture file descriptor for input and output.
struct PrivateFixtureFile { path: PathBuf, file: std::fs::File, dev:u64, ino:u64, original:[u8;32] }
impl PrivateFixtureFile {
 fn open(path:PathBuf)->Result<(Self,Value),()> {
  use std::io::Read;use std::os::unix::fs::OpenOptionsExt;use sha2::{Digest,Sha256};
  if !path.is_absolute(){return Err(())}
  let mut file=std::fs::OpenOptions::new().read(true).write(true).custom_flags(libc::O_NOFOLLOW).open(&path).map_err(|_|())?;
  let fd=file.metadata().map_err(|_|())?;let pm=std::fs::symlink_metadata(&path).map_err(|_|())?;
  if !fd.is_file()||!pm.is_file()||fd.uid()!=unsafe{libc::geteuid()}||fd.permissions().mode()&0o777!=0o600||fd.dev()!=pm.dev()||fd.ino()!=pm.ino()||fd.len()>65536{return Err(())}
  let mut bytes=Vec::new();Read::by_ref(&mut file).take(65537).read_to_end(&mut bytes).map_err(|_|())?;
  if bytes.len()>65536{return Err(())}let original=Sha256::digest(&bytes).into();let value=serde_json::from_slice(&bytes).map_err(|_|())?;
  Ok((Self{path,file,dev:fd.dev(),ino:fd.ino(),original},value))
 }
 fn path_matches(&self)->bool {
  let Ok(fd)=self.file.metadata() else{return false};let Ok(pm)=std::fs::symlink_metadata(&self.path) else{return false};
  fd.is_file()&&pm.is_file()&&fd.dev()==self.dev&&fd.ino()==self.ino&&pm.dev()==self.dev&&pm.ino()==self.ino&&fd.uid()==unsafe{libc::geteuid()}&&fd.permissions().mode()&0o777==0o600
 }
 fn write_result(&mut self,value:&Value)->Result<(),()> {
  use std::io::{Read,Seek,SeekFrom,Write};use sha2::{Digest,Sha256};
  if !self.path_matches(){return Err(())}
  self.file.seek(SeekFrom::Start(0)).map_err(|_|())?;let mut current=Vec::new();Read::by_ref(&mut self.file).take(65537).read_to_end(&mut current).map_err(|_|())?;
  let current_hash:[u8;32]=Sha256::digest(&current).into();
  if current.len()>65536 || current_hash!=self.original || !self.path_matches(){return Err(())}
  let output=serde_json::to_vec(value).map_err(|_|())?;if output.len()>65536{return Err(())}
  self.file.seek(SeekFrom::Start(0)).map_err(|_|())?;self.file.set_len(0).map_err(|_|())?;self.file.write_all(&output).map_err(|_|())?;self.file.sync_all().map_err(|_|())?;
  if !self.path_matches(){return Err(())}Ok(())
 }
}
#[derive(Default)] struct Findings { needles:Vec<String>, leaked:AtomicBool, spans:AtomicUsize }
struct Detector(Arc<Findings>);
struct Visitor<'a>(&'a Findings);
impl Visit for Visitor<'_> { fn record_debug(&mut self,_:&Field,value:&dyn fmt::Debug) {let text=format!("{value:?}"); if self.0.needles.iter().any(|n|!n.is_empty()&&text.contains(n)){self.0.leaked.store(true,Ordering::Relaxed)} } }
impl<S:Subscriber> Layer<S> for Detector {
 fn on_new_span(&self,a:&Attributes<'_>,_:&Id,_:Context<'_,S>){self.0.spans.fetch_add(1,Ordering::Relaxed);a.record(&mut Visitor(&self.0));}
 fn on_record(&self,_:&Id,r:&Record<'_>,_:Context<'_,S>){r.record(&mut Visitor(&self.0));}
 fn on_event(&self,e:&Event<'_>,_:Context<'_,S>){e.record(&mut Visitor(&self.0));}
}
struct Server(Option<tokio::sync::oneshot::Sender<()>>,Option<tokio::task::JoinHandle<()>>);
// Explicit finish retains and awaits the actual server handle, even after a
// deadline; timeout is reported only after the owned task reaches terminal.
impl Drop for Server { fn drop(&mut self){if let Some(stop)=self.0.take(){let _=stop.send(());}} }
impl Server {async fn finish(mut self) {if let Some(stop)=self.0.take(){let _=stop.send(());}let mut h=self.1.take().expect("owned server handle");match tokio::time::timeout(std::time::Duration::from_secs(10),&mut h).await {Ok(Ok(()))=>{},Ok(Err(_))=>panic!("fixture server failed"),Err(_)=>{let result=h.await;assert!(result.is_ok(),"fixture server failed after shutdown deadline");panic!("fixture shutdown exceeded deadline")}}}}
// Catch a test assertion panic while preserving ownership of the server so
// the explicit shutdown and join still occur before reporting the failure.
struct CatchFixture<F:std::future::Future>(std::pin::Pin<Box<F>>);
impl<F:std::future::Future> CatchFixture<F> {fn new(f:F)->Self {Self(Box::pin(f))}}
impl<F:std::future::Future> std::future::Future for CatchFixture<F> {
 type Output=Result<F::Output,()>;
 fn poll(mut self:std::pin::Pin<&mut Self>,cx:&mut std::task::Context<'_>)->std::task::Poll<Self::Output>{
  match std::panic::catch_unwind(std::panic::AssertUnwindSafe(||self.0.as_mut().poll(cx))) {Ok(std::task::Poll::Ready(v))=>std::task::Poll::Ready(Ok(v)),Ok(std::task::Poll::Pending)=>std::task::Poll::Pending,Err(_)=>std::task::Poll::Ready(Err(()))}
 }
}
#[tokio::test]
async fn fixture_panic_still_drains_owned_server() {
 let listener=tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();let addr=listener.local_addr().unwrap();
 let (stop,stopped)=tokio::sync::oneshot::channel();
 let handle=tokio::spawn(async move {axum::serve(listener,axum::Router::new()).with_graceful_shutdown(async {let _=stopped.await;}).await.unwrap();});
 let server=Server(Some(stop),Some(handle));
 let outcome=CatchFixture::new(async {panic!("synthetic fixture assertion")}).await;
 server.finish().await;
 assert!(outcome.is_err());assert!(tokio::net::TcpStream::connect(addr).await.is_err());
}
#[tokio::test]
#[ignore = "requires seeded disposable PG business and BetterAuth session fixture"]
async fn authenticated_pg_human_writes_reject_revocation_and_cross_tenant() {
 let path=PathBuf::from(std::env::var_os("PHAROS_PG_BUSINESS_CONFIG").expect("fixture config"));
 let (mut fixture_file,mut cfg)=PrivateFixtureFile::open(path).map_err(|_|()).expect("private fixture config");
 let field=|key:&str|cfg.get(key).and_then(Value::as_str).expect("fixture field").to_owned();
 let app_url=field("app_url");let migration_url=field("migration_url");let ta=field("tenant_a");let tb=field("tenant_b");
 // A separate held 0600 manifest pins the task-owned target before connecting.
 let target_path=PathBuf::from(std::env::var_os("PHAROS_PG_FIXTURE_TARGET").expect("fixture target manifest"));
 let (target_file,target)=PrivateFixtureFile::open(target_path).map_err(|_|()).expect("private target manifest");assert!((target_file.dev,target_file.ino)!=(fixture_file.dev,fixture_file.ino));
 let target_field=|key:&str|target.get(key).and_then(Value::as_str).ok_or(());
 let expected_host=target_field("host").unwrap();let expected_db=target_field("database").unwrap();let expected_app=target_field("app_role").unwrap();let expected_owner=target_field("owner_role").unwrap();let expected_nonce=target_field("identity_nonce").unwrap();
 let expected_port=target.get("port").and_then(Value::as_u64).filter(|p|*p>0 && *p<=65535).ok_or(()).unwrap() as u16;
 assert!(matches!(expected_host,"127.0.0.1"|"::1"));
 for (raw,role) in [(&app_url,expected_app),(&migration_url,expected_owner)] {let u=url::Url::parse(raw).map_err(|_|()).unwrap();assert!(u.host_str()==Some(expected_host)&&u.port_or_known_default()==Some(expected_port)&&u.path().trim_start_matches('/')==expected_db&&u.username()==role&&u.password().is_some());}

 let a=field("session_a");let b=field("session_b");let c=field("session_c");let expired=field("session_expired");
 let synthetic_node_token=format!("phn1_{}","a".repeat(64));
 let mut needles=vec![app_url.clone(),migration_url.clone(),a.clone(),b.clone(),c.clone(),expired.clone(),synthetic_node_token.clone()];
 for raw in [&app_url,&migration_url] {let u=url::Url::parse(raw).map_err(|_|()).expect("fixture URL");let p=u.password().filter(|s|!s.is_empty()).expect("fixture password");needles.push(p.to_owned());let q=format!("p={}",p.replace('+',"%2B"));needles.push(url::form_urlencoded::parse(q.as_bytes()).next().unwrap().1.into_owned());}
 let found=Arc::new(Findings{needles,..Default::default()});let subscriber=tracing_subscriber::registry().with(Detector(found.clone())).with(LevelFilter::TRACE);let dispatch=tracing::Dispatch::new(subscriber);
 tracing::dispatcher::set_global_default(dispatch.clone()).map_err(|_|()).expect("fixture trace subscriber unavailable");
 async {
 let owner=fixture_owner(&migration_url).await.expect("fixture owner unavailable");
 use better_auth::seaorm::sea_orm::{ConnectionTrait,DbBackend,Statement};
 let target_row=owner.query_one_raw(Statement::from_string(DbBackend::Postgres,"SELECT current_database() AS db,current_user AS role,instance_nonce AS nonce FROM pharos_identity.pharos_identity_manifest".to_owned())).await.map_err(|_|()).unwrap().ok_or(()).unwrap();
 let db_name:String=target_row.try_get("","db").map_err(|_|()).unwrap();let role:String=target_row.try_get("","role").map_err(|_|()).unwrap();let nonce:String=target_row.try_get("","nonce").map_err(|_|()).unwrap();assert!(db_name==expected_db&&role==expected_owner&&nonce==expected_nonce);
 let pg=PgIdentityStore::open(&app_url).await.map_err(|_|()).expect("checked PG identity");
 let listener=tokio::net::TcpListener::bind("127.0.0.1:0").await.map_err(|_|()).expect("fixture listener");
 let origin=format!("http://{}",listener.local_addr().map_err(|_|()).unwrap());
 let authority=pharos_server::identity::PgSessionAuthority::new(AuthConfig::new("synthetic-fixture-secret-0123456789abcdef").base_url(origin.clone()).base_path("/auth").trusted_origins(vec![origin.clone()]),&pg).await.map_err(|_|()).expect("checked auth authority");
 let auth=authority.auth();
 let write=pharos_server_http::collaboration::postgres_human_write_router(authority.clone(),HashSet::from([origin.clone()])).await.map_err(|_|()).expect("checked write router");
 let receipt=pharos_server_http::pg_human_worker::pg_human_worker_router(authority.clone(),HashSet::from([origin.clone()]));
 let app=axum::Router::new().nest("/auth",auth.clone().axum_router()).with_state(auth).merge(write).merge(receipt);
 let (stop,stopped)=tokio::sync::oneshot::channel::<()>();
 let addr=listener.local_addr().map_err(|_|()).unwrap();let child_dispatch=dispatch.clone();
 let server=Server(Some(stop),Some(tokio::spawn(async move {let result=axum::serve(listener,app).with_graceful_shutdown(async {let _=stopped.await;}).await;assert!(result.is_ok());}.with_subscriber(child_dispatch))));
 let outcome=CatchFixture::new(async {
 let client=reqwest::Client::builder().timeout(std::time::Duration::from_secs(45)).build().unwrap();
 let root=format!("{origin}/api/v1/tenants/{ta}");
 let post=|path:String,token:&str,key:&str,value:Value| client.post(path).header("origin",&origin).bearer_auth(token).header("idempotency-key",key).json(&value);
 let anon=client.post(format!("{root}/channels")).header("origin",&origin).header("idempotency-key","anon").json(&json!({"name":"no"})).send().await.map_err(|_|()).unwrap();assert_eq!(anon.status(),401);
 let expired_response=post(format!("{root}/channels"),&expired,"expired",json!({"name":"no"})).send().await.map_err(|_|()).unwrap();assert_eq!(expired_response.status(),401);
 let wrong=client.post(format!("{root}/channels")).header("origin","https://invalid.fixture").bearer_auth(&a).header("idempotency-key","wrong").json(&json!({"name":"no"})).send().await.map_err(|_|()).unwrap();assert_eq!(wrong.status(),403);
 let duplicate_origin=client.post(format!("{root}/channels")).header("origin",&origin).header("origin",&origin).bearer_auth(&a).header("idempotency-key","dup-origin").json(&json!({"name":"no"})).send().await.map_err(|_|()).unwrap();assert_eq!(duplicate_origin.status(),403);
 let missing=client.post(format!("{root}/channels")).header("origin",&origin).bearer_auth(&a).json(&json!({"name":"no"})).send().await.map_err(|_|()).unwrap();assert_eq!(missing.status(),400);
 let duplicate=post(format!("{root}/channels"),&a,"duplicate",json!({"name":"no"})).header("idempotency-key","duplicate2").send().await.map_err(|_|()).unwrap();assert_eq!(duplicate.status(),400);
 let bad_type=client.post(format!("{root}/channels")).header("origin",&origin).bearer_auth(&a).header("idempotency-key","type").header("content-type","text/plain").body("{}").send().await.map_err(|_|()).unwrap();assert_eq!(bad_type.status(),400);
 let oversized=client.post(format!("{root}/channels")).header("origin",&origin).bearer_auth(&a).header("idempotency-key","big").header("content-type","application/json").body("x".repeat(16385)).send().await.map_err(|_|()).unwrap();assert_eq!(oversized.status(),400);
 let empty=client.get(format!("{root}/channels")).bearer_auth(&a).send().await.map_err(|_|()).unwrap();assert_eq!(empty.status(),200);assert_eq!(empty.json::<Value>().await.map_err(|_|()).unwrap()["channels"],json!([]));
 let created=post(format!("{root}/channels"),&a,"one",json!({"name":" Project "})).send().await.map_err(|_|()).unwrap();assert_eq!(created.status(),200);let channel=created.json::<Value>().await.map_err(|_|()).unwrap();assert_eq!(channel["name"],"Project");let id=channel["id"].as_str().unwrap().to_owned();
 let replay=post(format!("{root}/channels"),&a,"one",json!({"name":"Project"})).send().await.map_err(|_|()).unwrap();assert_eq!(replay.status(),200);assert_eq!(replay.json::<Value>().await.map_err(|_|()).unwrap()["id"],id);
 let changed=post(format!("{root}/channels"),&a,"one",json!({"name":"changed"})).send().await.map_err(|_|()).unwrap();assert_eq!(changed.status(),409);
 let thread=post(format!("{root}/channels/{id}/threads"),&a,"two",json!({"title":" Work "})).send().await.map_err(|_|()).unwrap();assert_eq!(thread.status(),200);let thread=thread.json::<Value>().await.map_err(|_|()).unwrap();assert_eq!(thread["title"],"Work");let thread_id=thread["id"].as_str().unwrap().to_owned();
 let listed=client.get(format!("{root}/channels/{id}/threads")).bearer_auth(&a).send().await.map_err(|_|()).unwrap();assert_eq!(listed.status(),200);assert_eq!(listed.json::<Value>().await.map_err(|_|()).unwrap()["threads"][0]["id"],thread_id);
 let foreign_read=client.get(format!("{origin}/api/v1/tenants/{tb}/threads/{thread_id}/messages")).bearer_auth(&b).send().await.map_err(|_|()).unwrap();assert_eq!(foreign_read.status(),404);
 let foreign_thread=post(format!("{origin}/api/v1/tenants/{tb}/threads/{thread_id}/messages"),&b,"foreign-thread",json!({"body":"no"})).send().await.map_err(|_|()).unwrap();assert_eq!(foreign_thread.status(),404);
 let message=post(format!("{root}/threads/{thread_id}/messages"),&a,"three",json!({"body":" hello "})).send().await.map_err(|_|()).unwrap();assert_eq!(message.status(),200);let message=message.json::<Value>().await.map_err(|_|()).unwrap();assert_eq!(message["body"],"hello");assert_eq!(message["threadId"],thread_id);assert_eq!(message["author"],json!({"kind":"user","actorId":"fixture-user-a","ownerPrincipalId":"fixture-user-a","sessionRef":null,"origin":"local","homeTenantId":null}));let message_id=message["id"].as_str().unwrap().to_owned();
 let listed_messages=client.get(format!("{root}/threads/{thread_id}/messages")).bearer_auth(&a).send().await.map_err(|_|()).unwrap();assert_eq!(listed_messages.status(),200);let messages=listed_messages.json::<Value>().await.map_err(|_|()).unwrap();assert_eq!(messages["messages"][0]["id"],message_id);assert_eq!(messages["messages"][0]["body"],"hello");assert_eq!(messages["messages"][0]["threadId"],thread_id);assert_eq!(messages["messages"][0]["author"],json!({"kind":"user","actorId":"fixture-user-a","ownerPrincipalId":"fixture-user-a","sessionRef":null,"origin":"local","homeTenantId":null}));
 owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"UPDATE pharos_business.threads SET status='archived' WHERE tenant_id=$1 AND channel_id=$2 AND thread_id=$3",[ta.clone().into(),id.clone().into(),thread_id.clone().into()])).await.map_err(|_|()).unwrap();
 let archived=post(format!("{root}/tasks/{thread_id}"),&a,"archived-task",json!({"objective":"Denied","reviewPolicy":"required"})).send().await.map_err(|_|()).unwrap();assert_eq!(archived.status(),404);
 owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"UPDATE pharos_business.threads SET status='open' WHERE tenant_id=$1 AND channel_id=$2 AND thread_id=$3",[ta.clone().into(),id.clone().into(),thread_id.clone().into()])).await.map_err(|_|()).unwrap();
 let task_url=format!("{root}/tasks/{thread_id}");
 let task_body=json!({"objective":"Fixture objective","reviewPolicy":"required"});
 let made=post(task_url.clone(),&a,"task-key",task_body.clone()).send().await.map_err(|_|()).unwrap();assert_eq!(made.status(),200);let made=made.json::<Value>().await.map_err(|_|()).unwrap();

 let replay=post(task_url.clone(),&a,"task-key",task_body).send().await.map_err(|_|()).unwrap();assert_eq!(replay.status(),200);assert_eq!(replay.json::<Value>().await.map_err(|_|()).unwrap(),made);
 let changed=post(task_url.clone(),&a,"task-key",json!({"objective":"Different","reviewPolicy":"required"})).send().await.map_err(|_|()).unwrap();assert_eq!(changed.status(),409);
 let fetched=client.get(&task_url).bearer_auth(&a).send().await.map_err(|_|()).unwrap();assert_eq!(fetched.status(),200);assert_eq!(fetched.json::<Value>().await.map_err(|_|()).unwrap(),made);
 let list=client.get(format!("{root}/channels/{id}/tasks")).bearer_auth(&a).send().await.map_err(|_|()).unwrap();assert_eq!(list.status(),200);assert_eq!(list.json::<Value>().await.map_err(|_|()).unwrap()["tasks"],json!([made]));
 let foreign=client.get(format!("{origin}/api/v1/tenants/{tb}/tasks/{thread_id}")).bearer_auth(&b).send().await.map_err(|_|()).unwrap();assert_eq!(foreign.status(),404);

 // Fixture owner grants the exact current membership access to A's channel.
 owner.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"INSERT INTO pharos_business.channel_members(tenant_id,channel_id,principal_id,membership_id,role) VALUES($1,$2,'fixture-user-c','fixture-member-c','member')",[ta.clone().into(),id.clone().into()])).await.map_err(|_|()).unwrap();
 let granted_read=client.get(&task_url).bearer_auth(&c).send().await.map_err(|_|()).unwrap();assert_eq!(granted_read.status(),200);assert_eq!(granted_read.json::<Value>().await.map_err(|_|()).unwrap(),made);
 let c_thread=post(format!("{root}/channels/{id}/threads"),&c,"member-thread",json!({"title":"Member work"})).send().await.map_err(|_|()).unwrap();assert_eq!(c_thread.status(),200);let c_thread=c_thread.json::<Value>().await.map_err(|_|()).unwrap()["id"].as_str().unwrap().to_owned();
 let c_task_url=format!("{root}/tasks/{c_thread}");let c_task=post(c_task_url.clone(),&c,"member-task",json!({"objective":"Member objective","reviewPolicy":"required"})).send().await.map_err(|_|()).unwrap();assert_eq!(c_task.status(),200);
 let foreign=post(format!("{origin}/api/v1/tenants/{tb}/channels"),&a,"foreign",json!({"name":"no"})).send().await.map_err(|_|()).unwrap();assert_eq!(foreign.status(),403);
 let other=post(format!("{origin}/api/v1/tenants/{tb}/channels"),&b,"other",json!({"name":"Other"})).send().await.map_err(|_|()).unwrap();assert_eq!(other.status(),200);let other_id=other.json::<Value>().await.map_err(|_|()).unwrap()["id"].as_str().unwrap().to_owned();
 let before=post(format!("{root}/channels"),&c,"before",json!({"name":"Member"})).send().await.map_err(|_|()).unwrap();assert_eq!(before.status(),200);let member_id=before.json::<Value>().await.map_err(|_|()).unwrap()["id"].as_str().unwrap().to_owned();
 let revoked=client.post(format!("{origin}/auth/organization/remove-member")).header("origin",&origin).bearer_auth(&a).json(&json!({"organizationId":"fixture-org-a","memberIdOrEmail":"fixture-c@fixture.invalid"})).send().await.map_err(|_|()).unwrap();assert_eq!(revoked.status(),200);
 let after=post(format!("{root}/channels"),&c,"after",json!({"name":"Denied"})).send().await.map_err(|_|()).unwrap();assert_eq!(after.status(),403);
 let after_read=client.get(format!("{root}/channels")).bearer_auth(&c).send().await.map_err(|_|()).unwrap();assert_eq!(after_read.status(),403);
 let revoked_task=post(c_task_url.clone(),&c,"revoked-task",json!({"objective":"Denied","reviewPolicy":"required"})).send().await.map_err(|_|()).unwrap();assert_eq!(revoked_task.status(),403);
 let revoked_task_read=client.get(&task_url).bearer_auth(&c).send().await.map_err(|_|()).unwrap();assert_eq!(revoked_task_read.status(),403);
 // A receipt lookup is read-only and cannot create an operation.
 let receipt_url=format!("{root}/tasks/{thread_id}/dispatch/receipt");
 let request_body=json!({"nodeId":"fixture-node","grantId":"fixture-grant","expectedRevision":1});
 let missing=post(receipt_url.clone(),&a,"receipt-not-yet",request_body.clone()).send().await.map_err(|_|()).unwrap();assert_eq!(missing.status(),404);assert_eq!(missing.headers().get("cache-control").unwrap(),"no-store");
 let anonymous=client.post(receipt_url.clone()).header("origin",&origin).header("idempotency-key","receipt-not-yet").json(&request_body).send().await.map_err(|_|()).unwrap();assert_eq!(anonymous.status(),401);
 // The token is known to the trace guard before enrollment; the feature-only
 // hook still performs the real challenge, signature and Node authorization.
 use ed25519_dalek::{Signer,SigningKey};
 let mut headers=axum::http::HeaderMap::new();headers.insert(axum::http::header::AUTHORIZATION,format!("Bearer {a}").parse().map_err(|_|()).unwrap());
 let session=authority.authenticate(&headers).await.map_err(|_|()).unwrap().ok_or(()).unwrap();
 let tid=pharos_server::TenantId::parse(&ta).map_err(|_|()).unwrap();
 let nodes=pharos_server::nodes::PgNodeStore::open(&pg).await.map_err(|_|()).unwrap();
 let challenge=nodes.challenge(&session,&tid,&origin).await.map_err(|_|()).unwrap();
 let signing=SigningKey::from_bytes(&[43;32]);
 let enrollment=pharos_protocol::node_enrollment::EnrollmentProof{version:1,server_origin:origin.clone(),tenant:ta.clone(),principal:session.principal().into(),challenge_id:challenge.id,nonce:challenge.nonce,expires_at:challenge.expires_at,local_node_id:"receipt-fixture-node".into(),public_key:hex::encode(signing.verifying_key().as_bytes())};
 let signature=hex::encode(signing.sign(&enrollment.canonical_bytes().map_err(|_|()).unwrap()).to_bytes());
 let (binding,token)=nodes.enroll_fixture(&session,&tid,&origin,&enrollment,&signature).await.map_err(|_|()).unwrap();assert!(token==synthetic_node_token);
 pharos_server::business::receipt_test_support::publish_fixture_grant(&pg,&tid,&token,&id,"receipt-grant","synthetic-session",challenge.expires_at+3600).await.map_err(|_|()).unwrap();
 let actual_body=json!({"nodeId":binding.node_id,"grantId":"receipt-grant","expectedRevision":1});
 let dispatch_url=format!("{root}/tasks/{thread_id}/dispatch");
 let committed=post(dispatch_url,&a,"receipt-committed",actual_body.clone()).send().await.map_err(|_|()).unwrap();assert_eq!(committed.status(),200);let committed=committed.json::<Value>().await.map_err(|_|()).unwrap();
 let snapshot_sql="SELECT jsonb_build_object('attempts',(SELECT count(*) FROM pharos_business.worker_attempts WHERE tenant_id=$1),'receipts',(SELECT count(*) FROM pharos_business.receipts WHERE tenant_id=$1),'outbox',(SELECT count(*) FROM pharos_business.outbox WHERE tenant_id=$1),'task',(SELECT to_jsonb(t) FROM pharos_business.tasks t WHERE tenant_id=$1 AND thread_id=$2))::text AS snapshot";
 let before_receipt:String=owner.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,snapshot_sql,[ta.clone().into(),thread_id.clone().into()])).await.map_err(|_|()).unwrap().ok_or(()).unwrap().try_get("","snapshot").map_err(|_|()).unwrap();
 let recovered=post(receipt_url.clone(),&a,"receipt-committed",actual_body.clone()).send().await.map_err(|_|()).unwrap();assert_eq!(recovered.status(),200);assert_eq!(recovered.headers().get("cache-control").unwrap(),"no-store");assert_eq!(recovered.json::<Value>().await.map_err(|_|()).unwrap(),committed);
 let changed=json!({"nodeId":binding.node_id,"grantId":"receipt-grant","expectedRevision":2});
 let conflict=post(receipt_url.clone(),&a,"receipt-committed",changed).send().await.map_err(|_|()).unwrap();assert_eq!(conflict.status(),409);
 let cross=post(format!("{origin}/api/v1/tenants/{tb}/tasks/{thread_id}/dispatch/receipt"),&b,"receipt-committed",actual_body.clone()).send().await.map_err(|_|()).unwrap();assert_eq!(cross.status(),403);
 let revoked_receipt=post(receipt_url.clone(),&c,"receipt-committed",actual_body.clone()).send().await.map_err(|_|()).unwrap();assert_eq!(revoked_receipt.status(),403);

 let after_receipt:String=owner.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,snapshot_sql,[ta.clone().into(),thread_id.clone().into()])).await.map_err(|_|()).unwrap().ok_or(()).unwrap().try_get("","snapshot").map_err(|_|()).unwrap();assert!(before_receipt==after_receipt);



 {
  let obj=cfg.as_object_mut().unwrap();
  for (key,value) in [("http_channel_a",id),("http_channel_b",other_id),("http_channel_c",member_id),("http_thread_a",thread_id),("http_thread_c",c_thread),("http_message_a",message_id)] {obj.insert(key.into(),value.into());}
  fixture_file.write_result(&cfg).map_err(|_|()).expect("fixture config changed during test");
 }
 }).await;
 server.finish().await;
 assert!(tokio::net::TcpStream::connect(addr).await.is_err(),"fixture port still open");
 assert!(outcome.is_ok(),"fixture assertion failed; details suppressed");
 }.with_subscriber(dispatch.clone()).await;
 assert!(!found.leaked.load(Ordering::Relaxed) && found.spans.load(Ordering::Relaxed)>0,"trace guard failed");
}

#[tokio::test]
async fn fixture_trace_guard_detects_event_and_requires_spans() {
 let found=Arc::new(Findings{needles:vec!["fixture-synthetic-secret".to_owned()],..Default::default()});
 let dispatch=tracing::Dispatch::new(tracing_subscriber::registry().with(Detector(found.clone())).with(LevelFilter::TRACE));
 async {let _span=tracing::trace_span!("fixture_guard_control");tracing::trace!(value="fixture-synthetic-secret");}.with_subscriber(dispatch).await;
 assert!(found.leaked.load(Ordering::Relaxed));assert!(found.spans.load(Ordering::Relaxed)>0);
}

#[test]
fn private_fixture_rejects_replaced_path_without_writing_replacement() {
 use std::os::unix::fs::PermissionsExt;
 let dir=tempfile::tempdir().unwrap();let path=dir.path().join("fixture.json");
 std::fs::write(&path,br#"{"input":"synthetic"}"#).unwrap();std::fs::set_permissions(&path,std::fs::Permissions::from_mode(0o600)).unwrap();
 let (mut held,_)=PrivateFixtureFile::open(path.clone()).unwrap();
 let moved=dir.path().join("original.json");std::fs::rename(&path,&moved).unwrap();
 std::fs::write(&path,br#"{"replacement":true}"#).unwrap();std::fs::set_permissions(&path,std::fs::Permissions::from_mode(0o600)).unwrap();
 assert!(held.write_result(&json!({"result":"must-not-write"})).is_err());
 assert_eq!(std::fs::read(&path).unwrap(),br#"{"replacement":true}"#);
 assert_eq!(std::fs::read(&moved).unwrap(),br#"{"input":"synthetic"}"#);
}
#[test]
fn private_fixture_rejects_in_place_content_change_without_overwrite() {
 use std::os::unix::fs::PermissionsExt;
 let dir=tempfile::tempdir().unwrap();let path=dir.path().join("fixture.json");
 std::fs::write(&path,br#"{"input":"synthetic"}"#).unwrap();std::fs::set_permissions(&path,std::fs::Permissions::from_mode(0o600)).unwrap();
 let (mut held,_)=PrivateFixtureFile::open(path.clone()).unwrap();
 std::fs::write(&path,br#"{"edited":true}"#).unwrap();
 assert!(held.write_result(&json!({"result":"must-not-write"})).is_err());
 assert_eq!(std::fs::read(&path).unwrap(),br#"{"edited":true}"#);
}
