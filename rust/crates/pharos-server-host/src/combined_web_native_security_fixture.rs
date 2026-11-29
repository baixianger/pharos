//! Candidate: mount as child of feedback::product_feedback_fullchain_test.
//! Uncompiled/unrun. Only synthetic fixture credentials; no production route changes.
#[path = "web_native_security_trace.rs"]
mod web_native_security_trace;
use super::{verify_browser_manifest, CanonicalTaskScript};
use crate::{HostConfig, host_lifecycle::{HostLifecycle, serve_host_test_control}, worker::{WorkerConfig, TestModel}};
use axum::http::header;
use ed25519_dalek::{Signer, SigningKey};
use pharos_protocol::node_enrollment::EnrollmentProof;
use pharos_server::{TenantId, bootstrap::{BootstrapOwner, initialize_new, open_ready}, collaboration::{ChatActor, ChatActorKind}, agents::{Authority, Registry, User}, tenant_directory::{Directory, PublishedSession}};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{io::{Read, Write}, os::unix::fs::{OpenOptionsExt, PermissionsExt}, path::{Path, PathBuf}, sync::{Arc, atomic::{AtomicUsize, Ordering}}, time::{Duration, SystemTime, UNIX_EPOCH}};

struct Live { tenant:String, owner:String, membership:String }
impl Authority for Live {
    fn membership_current(&self, t:&str, p:&str, m:&str)->bool { t==self.tenant && p==self.owner && m==self.membership }
    fn is_admin(&self, t:&str, p:&str, m:&str)->bool { self.membership_current(t,p,m) }
}
fn private(path:&Path, data:&[u8]) {
    let mut f=std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path).unwrap();
    f.write_all(data).unwrap(); f.sync_all().unwrap();
}
fn atomic_json(path:&Path, value:&Value) {
    let tmp=path.with_extension("pending"); private(&tmp,serde_json::to_vec(value).unwrap().as_slice()); std::fs::rename(tmp,path).unwrap();
}
fn random()->String { let mut b=[0u8;32]; std::fs::File::open("/dev/urandom").unwrap().read_exact(&mut b).unwrap(); hex::encode(b) }
fn required_path(name:&str)->PathBuf { let p=PathBuf::from(std::env::var_os(name).expect("required fixture path")); assert!(p.is_absolute()); p }
async fn body(response:reqwest::Response, expected:u16)->Value {
    assert_eq!(response.status().as_u16(),expected,"fixture HTTP status"); response.json().await.unwrap()
}

#[tokio::test(flavor="multi_thread", worker_threads=4)]
#[ignore = "explicit synthetic browser fixture; cooperative shutdown"]
async fn combined_web_native_security_fixture() {
    // Retain the private root and diagnostics on failure; never use a TempDir.
    let parent=required_path("PHAROS_BROWSER_FIXTURE_ROOT");
    let meta=std::fs::symlink_metadata(&parent).unwrap();
    assert!(meta.is_dir() && !meta.file_type().is_symlink() && meta.permissions().mode() & 0o077 == 0);
    assert_eq!(std::fs::read_dir(&parent).unwrap().count(),0,"private root must be empty");
    let parent=parent.canonicalize().unwrap();
    let root=parent.join("host-root");
    let web=required_path("PHAROS_BROWSER_DIST").canonicalize().unwrap();
    assert!(web.join("index.html").is_file());
    let source_manifest=required_path("PHAROS_BROWSER_SOURCE_MANIFEST");
    let dist_manifest=required_path("PHAROS_BROWSER_DIST_MANIFEST");
    let source_hash=verify_browser_manifest(&source_manifest,None);
    let dist_hash=verify_browser_manifest(&dist_manifest,Some(&web));
    let executable_hash=format!("{:x}",Sha256::digest(std::fs::read(std::env::current_exe().unwrap()).unwrap()));
    assert_eq!(source_hash,std::env::var("PHAROS_EXPECT_SOURCE_MANIFEST_SHA256").expect("source manifest pin required"));
    assert_eq!(dist_hash,std::env::var("PHAROS_EXPECT_DIST_MANIFEST_SHA256").expect("dist manifest pin required"));
    assert_eq!(executable_hash,std::env::var("PHAROS_EXPECT_TEST_BINARY_SHA256").expect("test binary pin required"));
    let listener=tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host_address=listener.local_addr().unwrap();
    let origin=format!("http://{}",host_address);
    let mut config=HostConfig::local_loopback(&origin).unwrap();
    config.native_human_enabled=true;
    assert!(!config.native_human_ephemeral_enabled);
    let secret=random(); let password=random();
    private(&parent.join("owner-password"),password.as_bytes());
    let status=initialize_new(&root,crate::auth_config(secret.clone(),&config), BootstrapOwner{email:"owner@fixture.invalid",name:"Synthetic Owner",password:&password,organization_name:"Synthetic",organization_slug:"fixture"}).await.unwrap();
    let tenant=status.tenant_id.unwrap(); let principal=status.owner_id.unwrap();
    let handles=open_ready(&root).await.unwrap();
    let tid=TenantId::parse(&tenant).unwrap();
    let membership=handles.tenants.membership_id(&principal,&tid).await.unwrap();
    let (_,rt)=handles.tenants.resolve(&principal,&tid).await.unwrap();
    rt.native_human_queue_v2().unwrap();
    let chat=rt.collaboration().unwrap();
    let owner=ChatActor{kind:ChatActorKind::User,actor_id:principal.clone(),owner_principal_id:principal.clone(),membership_instance:membership.clone(),session_ref:None};
    let channel=chat.create_channel(&owner,"synthetic-human","Synthetic Human").unwrap().channel_id;
    let thread=chat.create_thread(&owner,"synthetic-review",&channel,"Security review").unwrap().thread_id;
    let key=SigningKey::from_bytes(&[41;32]);
    let challenge=handles.nodes.challenge(&tenant,&principal,&origin).unwrap();
    let proof=EnrollmentProof{version:1,server_origin:origin.clone(),tenant:tenant.clone(),principal:principal.clone(),challenge_id:challenge.id,nonce:challenge.nonce,expires_at:challenge.expires_at,local_node_id:"synthetic-node".into(),public_key:hex::encode(key.verifying_key().as_bytes())};
    let signature=hex::encode(key.sign(&proof.canonical_bytes().unwrap()).to_bytes());
    let (binding,node_token)=handles.nodes.enroll(&tenant,&principal,&origin,&proof,&signature,&membership).unwrap();
    let node=binding.node_id;
    Directory::open(&rt).unwrap().upsert(&PublishedSession{node_id:node.clone(),session_ref:"shared".into(),owner:principal.clone(),membership:membership.clone(),name:"Synthetic session".into(),provider:None,project:None,channels:vec![channel.clone()]}).unwrap();
    let expires=SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64+3600;
    let mut registry=Registry::open(&rt).unwrap();
    let (agent,agent_token)=registry.register(&Live{tenant:tenant.clone(),owner:principal.clone(),membership:membership.clone()},&User{principal:&principal,membership:&membership},"Synthetic Agent",None,None,expires,&["feedback.submit".into(),"channel.read".into(),"channel.post".into()]).unwrap();
    let agent_actor=ChatActor{kind:ChatActorKind::Agent,actor_id:agent.id.clone(),owner_principal_id:principal.clone(),membership_instance:membership.clone(),session_ref:None};
    chat.set_member(&owner,&channel,&agent_actor,"member",true).unwrap();
    drop(registry); drop(handles);
    let node_path=parent.join("node-token"); let agent_path=parent.join("agent-token");
    let model_path=parent.join("model-token"); let github_path=parent.join("github-token"); let webhook_path=parent.join("webhook-token");
    private(&node_path,node_token.as_bytes()); private(&agent_path,agent_token.as_bytes());
    private(&model_path,b"synthetic-model"); private(&github_path,b"synthetic-github"); private(&webhook_path,b"synthetic-webhook");
    let cfg=json!({"version":1,"enabled":true,"pollSeconds":1,
      "bindings":[{"tenant":tenant,"channel":channel,"principal":principal,"memberInstance":membership,"agent":agent.id,"modelRef":"opencode-go","model":"synthetic","instructions":"synthetic","maxSteps":1,"maxTools":0,"budgetMs":30000,"agentSecret":{"kind":"file","path":agent_path},"modelSecret":{"kind":"file","path":model_path}}],
      "subscriptions":[{"id":"fixture","tenant":tenant,"channel":channel,"principal":principal,"provider":"github","repositoryId":42,"installationId":null,"organizationId":null,"teamId":null,"secret":{"kind":"file","path":webhook_path}}],
      "feedbackBindings":[{"tenant":tenant,"channel":channel,"repositoryOwner":"synthetic-owner","repositoryName":"synthetic-repo","repositoryId":42,"revision":"1","reviewRequired":true,"githubSecret":{"kind":"file","path":github_path}}]});
    let cfg_path=parent.join("worker.json"); private(&cfg_path,serde_json::to_vec(&cfg).unwrap().as_slice());
    config.worker=Some(WorkerConfig::load(&cfg_path).unwrap());
    config.test_model_factory=Some(Arc::new(|_,_|Ok(TestModel(Box::new(CanonicalTaskScript)))));
    // This local sink counts every request; the publisher cannot reach GitHub.
    let effect_count=Arc::new(AtomicUsize::new(0)); let observed=effect_count.clone();
    let probe_count=Arc::new(AtomicUsize::new(0)); let observed_probes=probe_count.clone();
    let sink=axum::Router::new().fallback(move |uri:axum::http::Uri| { let observed=observed.clone(); let observed_probes=observed_probes.clone(); async move { if uri.path()=="/fixture-probe" { observed_probes.fetch_add(1,Ordering::SeqCst); } else { observed.fetch_add(1,Ordering::SeqCst); } axum::http::StatusCode::FORBIDDEN } });
    let sink_listener=tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let sink_address=sink_listener.local_addr().unwrap();
    let sink_origin=format!("http://{}",sink_address);
    let (sink_stop,sink_done)=tokio::sync::oneshot::channel::<()>();
    let sink_task=tokio::spawn(async move { axum::serve(sink_listener,sink).with_graceful_shutdown(async { let _=sink_done.await; }).await.unwrap(); });
    let publisher=Arc::new(crate::feedback::GithubPublisher::test_endpoint(sink_origin));
    publisher.probe_transport().await.unwrap();
    assert_eq!(probe_count.load(Ordering::SeqCst),1);
    let polls=publisher.poll_counter(); config.test_feedback_publisher=Some(publisher);
    let lifecycle=HostLifecycle::from_config(&config);
    let trace=web_native_security_trace::Trace::new(&parent);
    let app=crate::router(root.clone(),web.clone(),secret,config).await.unwrap()
        .layer(axum::middleware::from_fn_with_state(trace.clone(),web_native_security_trace::observe));
    let lifecycle_for_failure=lifecycle.clone();
    let (host_stop,host_control)=tokio::sync::oneshot::channel();
    let server=tokio::spawn(serve_host_test_control(listener,app,lifecycle,host_control));
    // Hold all owned service handles outside the task that can assert/panic.
    let run_parent=parent.clone(); let run_origin=origin.clone();
    let run_polls=polls.clone(); let run_effects=effect_count.clone();
    let run_root=root.clone(); let run_source_manifest=source_manifest.clone(); let run_source_hash=source_hash.clone();
    let run_dist_manifest=dist_manifest.clone(); let run_dist_hash=dist_hash.clone();
    let interaction=tokio::spawn(async move {
    let parent=run_parent; let origin=run_origin; let polls=run_polls; let effect_count=run_effects;
    let root=run_root; let source_manifest=run_source_manifest; let source_hash=run_source_hash;
    let dist_manifest=run_dist_manifest; let dist_hash=run_dist_hash;
    let client=reqwest::Client::builder().timeout(Duration::from_secs(5)).build().unwrap();
    let health=client.get(format!("{origin}/health")).send().await.unwrap(); assert_eq!(health.status(),200);
    let login=client.post(format!("{origin}/auth/sign-in/email")).header(header::ORIGIN,&origin).json(&json!({"email":"owner@fixture.invalid","password":password})).send().await.unwrap();
    assert_eq!(login.status(),200); let cookie=login.headers()[header::SET_COOKIE].to_str().unwrap().split(';').next().unwrap().to_owned();
    let prefix=format!("{origin}/api/v1/tenants/{tenant}/channels/{channel}");
    let submitted=body(client.post(format!("{prefix}/agent-feedback")).bearer_auth(&agent_token).header("Idempotency-Key","synthetic-submit").json(&json!({"title":"Synthetic security title","body":"Synthetic security content","securityClass":"private_security","configRevision":"1","returnToThread":false})).send().await.unwrap(),202).await;
    let receipt=submitted["receipt"].as_str().unwrap().to_owned();
    body(client.post(format!("{prefix}/feedback/{receipt}/security-releases")).header(header::ORIGIN,&origin).header(header::COOKIE,&cookie).header("Idempotency-Key","synthetic-release").json(&json!({"reviewThreadId":thread})).send().await.unwrap(),200).await;
    let requests=rt.human_requests(&owner,&channel,None).unwrap();
    assert_eq!(requests.len(),1); let request=requests[0].id.clone();
    let adapter_config=parent.join("adapter.json");
    atomic_json(&adapter_config,&json!({"origin":origin,"tenantId":tenant,"channelId":channel,"nodeId":node,"expectedQuestionAnswer":"Synthetic browser answer","tokenFile":node_path,"evidenceFile":parent.join("adapter-events.jsonl"),"stopFile":parent.join("stop-adapter")}));
    atomic_json(&parent.join("setup.json"),&json!({"origin":origin,"tenantId":tenant,"channelId":channel,"nodeId":node,"reviewThreadId":thread,"receiptId":receipt,"securityRequestId":request,"ownerEmail":"owner@fixture.invalid","ownerPasswordFile":parent.join("owner-password"),"adapterConfig":adapter_config,"hostRoot":root,"sourceManifest":source_manifest,"sourceManifestSha256":source_hash,"distManifest":dist_manifest,"distManifestSha256":dist_hash,"testBinarySha256":executable_hash,"pid":std::process::id()}));
    // Parent starts synthetic owner using setup.json; wait for actual card listing.
    let board=format!("{origin}/api/v1/tenants/{tenant}/human-board/native?channelId={channel}");
    let until=tokio::time::Instant::now()+Duration::from_secs(60);
    loop {
        assert!(!parent.join("stop-host").exists(),"parent reported failure before readiness");
        let response=client.get(&board).header(header::COOKIE,&cookie).send().await.unwrap();
        let value=body(response,200).await; let s=value.to_string();
        if s.contains("fixture-approval") && s.contains("fixture-question") && polls.load(Ordering::SeqCst)>0 { break; }
        assert!(tokio::time::Instant::now()<until,"adapter or scheduler readiness timed out"); tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert_eq!(effect_count.load(Ordering::SeqCst),0);
    atomic_json(&parent.join("ready.json"),&json!({"ready":true,"pendingSecurityRequestId":request,"publisherEffects":0}));
    // Parent stops/awaits adapter and writes stop-host; it also writes stop-host
    // on browser/adapter failure. A bounded deadline covers a vanished parent.
    let until=tokio::time::Instant::now()+Duration::from_secs(900);
    loop {
        if parent.join("stop-host").exists() {break;}
        assert!(tokio::time::Instant::now()<until,"fixture control timeout");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    });
    let interaction_result=interaction.await;
    let interaction_ok=interaction_result.is_ok();
    // A panic/timeout in the interaction task still reaches the same stop and
    // drain path; no OS signal or test API endpoint is involved.
    atomic_json(&parent.join("cleanup-start.json"),&json!({"interactionCompleted":interaction_ok,"shutdownMode":"test-cooperative"}));
    let _=host_stop.send(());
    let server_result=server.await;
    // Even if the server task panicked, run the lifecycle's shared coordinator.
    let drain_ok=lifecycle_for_failure.cancel_and_wait().await.is_ok();
    let server_ok=matches!(server_result,Ok(Ok(())));
    let _=sink_stop.send(());
    let sink_ok=matches!(sink_task.await,Ok(()));
    let host_port_closed=tokio::net::TcpListener::bind(host_address).await.is_ok();
    let sink_port_closed=tokio::net::TcpListener::bind(sink_address).await.is_ok();
    let lease_ok=crate::worker_lease::WorkerLease::acquire(&root).map(|lease|drop(lease)).is_ok();
    let publisher_effects=effect_count.load(Ordering::SeqCst);
    let publisher_polls=polls.load(Ordering::SeqCst);
    let positive_probes=probe_count.load(Ordering::SeqCst);
    let trace_ok=trace.clean();
    let source_ok=std::panic::catch_unwind(||verify_browser_manifest(&source_manifest,None)==source_hash).unwrap_or(false);
    let dist_ok=std::panic::catch_unwind(||verify_browser_manifest(&dist_manifest,Some(&web))==dist_hash).unwrap_or(false);
    // Never assert cleanup success before publishing explicit failure state.
    atomic_json(&parent.join("shutdown.json"),&json!({"hostStopped":server_ok,"workersDrained":drain_ok,"hostPortClosed":host_port_closed,"sinkStopped":sink_ok,"sinkPortClosed":sink_port_closed,"workerLeaseReacquired":lease_ok,"interactionCompleted":interaction_ok,"traceValid":trace_ok,"sourceManifestUnchanged":source_ok,"distManifestUnchanged":dist_ok,"publisherEffects":publisher_effects,"publisherPolls":publisher_polls,"positiveControlProbes":positive_probes,"shutdownMode":"test-cooperative"}));
    assert!(interaction_ok && server_ok && drain_ok && sink_ok && host_port_closed && sink_port_closed && lease_ok && trace_ok && source_ok && dist_ok && publisher_effects==0 && publisher_polls>0 && positive_probes==1,"fixture or cleanup failed; inspect private artifacts");
}
