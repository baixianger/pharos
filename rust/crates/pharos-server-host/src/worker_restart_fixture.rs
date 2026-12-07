// Test-only candidate. Included inside worker::runtime_tests; no production endpoints.
mod restart_acceptance {
    use super::*;
    use std::{io::Write, os::unix::fs::OpenOptionsExt, process::{Child, Command, Stdio}, time::{Duration, Instant}};
    const CHILD: &str = "worker::runtime_tests::restart_acceptance::owned_host_child";
    const SECRET: &str = "synthetic-test-secret-32-bytes-long";
    fn private_write(path: &Path, bytes: &[u8]) {
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path).expect("private fixture create");
        f.write_all(bytes).expect("private fixture write"); f.sync_all().expect("private fixture sync");
    }
    struct OwnedChild(Option<Child>);
    impl OwnedChild {
        fn stop(&mut self) {
            if let Some(mut c) = self.0.take() {
                match c.try_wait() { Ok(Some(_)) => return, Ok(None) => {}, Err(_) => {} }
                let _ = c.kill();
                // Never lose ownership while terminal status is unknown.
                loop { match c.wait() { Ok(_) => break, Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue, Err(_) => std::thread::sleep(Duration::from_millis(100)) } }
            }
        }
    }
    impl Drop for OwnedChild { fn drop(&mut self) { self.stop(); } }
    fn launch(root: &Path, web: &Path, config: &Path, address: &Path, marker: &Path, mode: &str) -> OwnedChild {
        let mut cmd = Command::new(std::env::current_exe().expect("current test executable"));
        cmd.arg("--exact").arg(CHILD).arg("--ignored").arg("--nocapture").env_clear();
        for k in ["HOME", "TMPDIR", "PATH"] { if let Some(v) = std::env::var_os(k) { cmd.env(k,v); } }
        cmd.env("DYLD_LIBRARY_PATH","/opt/homebrew/opt/icu4c/lib");
        cmd.env("PHAROS_RESTART_ROOT",root).env("PHAROS_RESTART_WEB",web).env("PHAROS_RESTART_CONFIG",config)
            .env("PHAROS_RESTART_ADDR",address).env("PHAROS_RESTART_MARKER",marker).env("PHAROS_RESTART_BLOCK",if mode == "model" {"1"} else {"0"})
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        if mode == "effect" { cmd.env("PHAROS_TEST_WEBHOOK_EFFECT_BARRIER",marker); }
        OwnedChild(Some(cmd.spawn().expect("spawn owned test Host")))
    }
    async fn file_ready(path: &Path, child: &mut OwnedChild) {
        let until = Instant::now()+Duration::from_secs(20);
        loop {
            if path.is_file() { return; }
            assert!(child.0.as_mut().unwrap().try_wait().expect("child status").is_none(), "child exited before fixture marker");
            assert!(Instant::now()<until, "fixture marker timeout: {}", path.file_name().and_then(|v|v.to_str()).unwrap_or("unknown"));
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    }
    async fn send_action(client: &reqwest::Client, address: &str, delivery: &str, action: &str) {
        use hmac::{Hmac,Mac};
        let body=serde_json::json!({"action":action,"repository":{"id":42},"installation":{"id":7}}).to_string();
        let mut mac=Hmac::<Sha256>::new_from_slice(b"synthetic-webhook-secret-for-fixture").unwrap(); mac.update(body.as_bytes());
        let sig=format!("sha256={}",hex::encode(mac.finalize().into_bytes()));
        assert_eq!(client.post(format!("http://{address}/webhooks/github/restart-subscription")).header("host","pharos.constpi.com").header("x-github-delivery",delivery).header("x-github-event","issues").header("x-hub-signature-256",sig).body(body).send().await.expect("signed fixture HTTP").status(),200);
    }
    fn state(runtime: &pharos_server::TenantRuntime, delivery: &str) -> (String,i64,i64) {
        let db=runtime.open_database().unwrap();
        db.query_row("SELECT r.status,r.steps,r.deadline_ms FROM sa_delivery d JOIN sa_run r ON r.id=d.run WHERE d.subscription='restart-subscription' AND d.delivery=?1",[delivery],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap()
    }
    async fn await_terminal(child: &mut OwnedChild) -> std::process::ExitStatus {
        let until=Instant::now()+Duration::from_secs(20);
        loop { if let Some(v)=child.0.as_mut().unwrap().try_wait().unwrap() { return v; } assert!(Instant::now()<until,"Host did not fail closed"); tokio::time::sleep(Duration::from_millis(40)).await; }
    }
    async fn await_state(runtime: &pharos_server::TenantRuntime, delivery: &str, expected: &str) {
        let until=Instant::now()+Duration::from_secs(20);
        loop { let actual=state(runtime,delivery).0; if actual==expected { break; } assert!(Instant::now()<until,"fixture delivery {delivery} expected {expected}, got {actual}"); tokio::time::sleep(Duration::from_millis(40)).await; }
    }
    struct BlockingModel { marker: std::path::PathBuf }
    impl ModelPort for BlockingModel {
        fn set_run(&mut self, _: &str) -> Result<(),String> {
            private_write(&self.marker,b"acquired\n");
            let until=Instant::now()+Duration::from_secs(45);
            while Instant::now()<until { std::thread::sleep(Duration::from_millis(50)); }
            Err("fixture barrier expired".into())
        }
        fn turn(&mut self, _: &Scope, _: &[String]) -> Result<Turn,String> { Err("unexpected fixture turn".into()) }
    }
    #[tokio::test(flavor="multi_thread", worker_threads=2)]
    #[ignore]
    async fn owned_host_child() {
        let root=std::path::PathBuf::from(std::env::var_os("PHAROS_RESTART_ROOT").expect("fixture root"));
        let web=std::path::PathBuf::from(std::env::var_os("PHAROS_RESTART_WEB").expect("fixture web"));
        let path=std::path::PathBuf::from(std::env::var_os("PHAROS_RESTART_CONFIG").expect("fixture config"));
        let address=std::path::PathBuf::from(std::env::var_os("PHAROS_RESTART_ADDR").expect("fixture address"));
        let marker=std::path::PathBuf::from(std::env::var_os("PHAROS_RESTART_MARKER").expect("fixture marker"));
        let block=std::env::var_os("PHAROS_RESTART_BLOCK").as_deref()==Some(std::ffi::OsStr::new("1"));
        let worker: WorkerConfig=serde_json::from_slice(&std::fs::read(path).expect("fixture config read")).expect("fixture config parse");
        let mut host=crate::HostConfig::new("https://pharos.constpi.com").expect("fixture origin"); host.worker=Some(worker);
        if block { host.test_model_factory=Some(Arc::new(move |_,_| Ok(TestModel(Box::new(BlockingModel { marker: marker.clone() }))))); }
        else { host.scripted_worker=true; }
        let lifecycle=crate::host_lifecycle::HostLifecycle::from_config(&host);
        let router=crate::router(root,web,SECRET.into(),host).await.expect("fixture Host start");
        let listener=tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("fixture loopback bind");
        private_write(&address,listener.local_addr().expect("fixture address").to_string().as_bytes());
        let server=tokio::spawn(async move { axum::serve(listener,router).await });
        tokio::time::sleep(Duration::from_secs(120)).await;
        server.abort(); let _=server.await; let _=lifecycle.cancel_and_wait().await;
    }
    #[tokio::test(flavor="multi_thread", worker_threads=2)]
    async fn signed_webhook_owned_host_restart_once() {
        struct OwnedServer {
            task: Option<tokio::task::JoinHandle<()>>,
            cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
        }
        impl Drop for OwnedServer {
            fn drop(&mut self) {
                if let Some(cancel) = &self.cancel {
                    cancel.store(true, std::sync::atomic::Ordering::Release);
                }
                if let Some(task) = &self.task {
                    task.abort();
                }
            }
        }
        let real_model = false;
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let root = dir.path().join("root");
        let config = crate::HostConfig::new("https://pharos.constpi.com").unwrap();
        let secret = "synthetic-test-secret-32-bytes-long";
        let status = initialize_new(
            &root,
            crate::auth_config(secret.into(), &config),
            BootstrapOwner {
                email: "owner@example.test",
                name: "Owner",
                password: "SyntheticPassword123!",
                organization_name: "Fixture",
                organization_slug: "fixture",
            },
        )
        .await
        .unwrap();
        // Bootstrap a second real organization through BetterAuth before starting the worker Host.
        let web = dir.path().join("web");
        std::fs::create_dir(&web).unwrap();
        std::fs::write(web.join("index.html"), "fixture").unwrap();
        let bootstrap = crate::router(
            root.clone(),
            web.clone(),
            secret.into(),
            crate::HostConfig::new(&config.origin).unwrap(),
        )
        .await
        .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let bootstrap_base = format!("http://{}", listener.local_addr().unwrap());
        let mut bootstrap_server = OwnedServer {
            task: Some(tokio::spawn(async move {
                axum::serve(listener, bootstrap).await.unwrap()
            })),
            cancel: None,
        };
        let bootstrap_client = reqwest::Client::builder()
            .no_proxy()
            .timeout(std::time::Duration::from_secs(5))
            .build()
            .unwrap();
        let login = bootstrap_client.post(format!("{bootstrap_base}/auth/sign-in/email"))
            .header("host", "pharos.constpi.com").header("origin", &config.origin)
            .json(&serde_json::json!({"email":"owner@example.test","password":"SyntheticPassword123!"})).send().await.unwrap();
        assert_eq!(login.status(), 200);
        let cookie = login.headers()["set-cookie"]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned();
        let org = bootstrap_client
            .post(format!("{bootstrap_base}/auth/organization/create"))
            .header("host", "pharos.constpi.com")
            .header("origin", &config.origin)
            .header("cookie", &cookie)
            .json(&serde_json::json!({"name":"Fixture Second","slug":"fixture-second"}))
            .send()
            .await
            .unwrap();
        assert_eq!(org.status(), 200);
        let org: serde_json::Value = org.json().await.unwrap();
        let second = bootstrap_client
            .post(format!(
                "{bootstrap_base}/api/v1/organizations/{}/tenant",
                org["id"].as_str().unwrap()
            ))
            .header("host", "pharos.constpi.com")
            .header("origin", &config.origin)
            .header("cookie", &cookie)
            .json(&serde_json::json!({}))
            .send()
            .await
            .unwrap();
        assert_eq!(second.status(), 200);
        let second: serde_json::Value = second.json().await.unwrap();
        let second_tenant = second["tenantId"].as_str().unwrap().to_owned();
        let bootstrap_task = bootstrap_server.task.take().unwrap();
        bootstrap_task.abort();
        assert!(bootstrap_task.await.is_err_and(|e| e.is_cancelled()));
        let h = open_ready(&root).await.unwrap();
        let tenant = status.tenant_id.unwrap();
        let owner = status.owner_id.unwrap();
        let id = TenantId::parse(&tenant).unwrap();
        let membership = h.tenants.membership_id(&owner, &id).await.unwrap();
        let (_, runtime) = h.tenants.resolve(&owner, &id).await.unwrap();
        let store = runtime.collaboration().unwrap();
        let mut registry = Registry::open(&runtime).unwrap();
        let authority = FixtureAuthority {
            tenant: tenant.clone(),
            owner: owner.clone(),
            membership: membership.clone(),
        };
        let expiry = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
            + 600;
        let (agent, token) = registry
            .register(
                &authority,
                &User {
                    principal: &owner,
                    membership: &membership,
                },
                "Worker",
                None,
                None,
                expiry,
                &[
                    "channel.read".into(),
                    "channel.post".into(),
                    "task.create".into(),
                ],
            )
            .unwrap();
        let user = ChatActor {
            kind: ChatActorKind::User,
            actor_id: owner.clone(),
            owner_principal_id: owner.clone(),
            membership_instance: membership.clone(),
            session_ref: None,
        };
        let actor = ChatActor {
            kind: ChatActorKind::Agent,
            actor_id: agent.id.clone(),
            owner_principal_id: owner.clone(),
            membership_instance: membership.clone(),
            session_ref: None,
        };
        let channel = store.create_channel(&user, "channel", "Fixture").unwrap();
        store
            .set_member(&user, &channel.channel_id, &actor, "member", true)
            .unwrap();
        // A second Channel in tenant A and a separately authorized tenant B.
        let channel2 = store
            .create_channel(&user, "channel-two", "Fixture Two")
            .unwrap();
        store
            .set_member(&user, &channel2.channel_id, &actor, "member", true)
            .unwrap();
        let second_id = TenantId::parse(&second_tenant).unwrap();
        let second_membership = h.tenants.membership_id(&owner, &second_id).await.unwrap();
        let (_, second_runtime) = h.tenants.resolve(&owner, &second_id).await.unwrap();
        let second_store = second_runtime.collaboration().unwrap();
        let mut second_registry = Registry::open(&second_runtime).unwrap();
        let second_authority = FixtureAuthority {
            tenant: second_tenant.clone(),
            owner: owner.clone(),
            membership: second_membership.clone(),
        };
        let (second_agent, second_token) = second_registry
            .register(
                &second_authority,
                &User {
                    principal: &owner,
                    membership: &second_membership,
                },
                "Worker B",
                None,
                None,
                expiry,
                &[
                    "channel.read".into(),
                    "channel.post".into(),
                    "task.create".into(),
                ],
            )
            .unwrap();
        let second_user = ChatActor {
            kind: ChatActorKind::User,
            actor_id: owner.clone(),
            owner_principal_id: owner.clone(),
            membership_instance: second_membership.clone(),
            session_ref: None,
        };
        let second_actor = ChatActor {
            kind: ChatActorKind::Agent,
            actor_id: second_agent.id.clone(),
            owner_principal_id: owner.clone(),
            membership_instance: second_membership.clone(),
            session_ref: None,
        };
        let second_channel = second_store
            .create_channel(&second_user, "channel-b", "Fixture B")
            .unwrap();
        second_store
            .set_member(
                &second_user,
                &second_channel.channel_id,
                &second_actor,
                "member",
                true,
            )
            .unwrap();
        let second_token_file = dir.path().join("agent-token-b");
        std::fs::write(&second_token_file, second_token).unwrap();
        std::fs::set_permissions(&second_token_file, std::fs::Permissions::from_mode(0o600))
            .unwrap();
        let read_thread = if real_model {
            Some(
                store
                    .create_thread(
                        &user,
                        "fixture-read-thread",
                        &channel.channel_id,
                        "Synthetic read-only context",
                    )
                    .unwrap()
                    .thread_id,
            )
        } else {
            None
        };
        let token_file = dir.path().join("agent-token");
        std::fs::write(&token_file, token).unwrap();
        std::fs::set_permissions(&token_file, std::fs::Permissions::from_mode(0o600)).unwrap();
        let model_file = dir.path().join("model-token");
        std::fs::write(&model_file, "synthetic-model-key").unwrap();
        std::fs::set_permissions(&model_file, std::fs::Permissions::from_mode(0o600)).unwrap();
        let binding = WorkerBinding { allowed_models: Vec::new(),
            tenant: tenant.clone(),
            channel: channel.channel_id,
            principal: owner.clone(),
            member_instance: membership,
            agent: agent.id,
            model_ref: "opencode-go".into(),
            model: "glm-5.3-flash".into(),
            instructions: if let Some(thread) = &read_thread {
                format!(
                    "Read the synthetic thread {thread} using the read_thread tool. After receiving its result, answer briefly."
                )
            } else {
                "For this synthetic event, call create_thread with title Synthetic webhook issue, then create_task for that thread with objective Inspect synthetic issue, then respond done.".into()
            },
            max_steps: if real_model { 3 } else { 4 },
            max_tools: if real_model { 1 } else { 2 },
            budget_ms: 60000,
            human_input_allow_members: false,
            human_input_max_wait_seconds: 86_400,
            agent_secret: SecretRef::File {
                path: token_file.to_str().unwrap().into(),
            },
            model_secret: if real_model {
                SecretRef::Environment {
                    name: "OPENCODE_API_KEY".into(),
                }
            } else {
                SecretRef::File {
                    path: model_file.to_str().unwrap().into(),
                }
            },
        };
        let mut binding2 = binding.clone();
        binding2.channel = channel2.channel_id.clone();
        let mut binding_b = binding.clone();
        binding_b.tenant = second_tenant.clone();
        binding_b.channel = second_channel.channel_id.clone();
        binding_b.member_instance = second_membership;
        binding_b.agent = second_agent.id;
        binding_b.agent_secret = SecretRef::File {
            path: second_token_file.to_str().unwrap().into(),
        };
        drop(second_registry);
        drop(second_store);
        drop(registry); drop(store);
        let webhook_file=dir.path().join("restart-webhook-secret"); private_write(&webhook_file,b"synthetic-webhook-secret-for-fixture");
        let config_file=dir.path().join("restart-config.json");
        let worker_json=serde_json::json!({"version":1,"enabled":true,"pollSeconds":1,"bindings":[{
            "tenant":binding.tenant,"channel":binding.channel,"principal":binding.principal,"memberInstance":binding.member_instance,"agent":binding.agent,
            "modelRef":binding.model_ref,"model":binding.model,"instructions":binding.instructions,"maxSteps":binding.max_steps,"maxTools":binding.max_tools,"budgetMs":binding.budget_ms,
            "humanInputAllowMembers":false,"humanInputMaxWaitSeconds":86400,
            "agentSecret":{"kind":"file","path":token_file},"modelSecret":{"kind":"file","path":model_file}}, {
            "tenant":binding2.tenant,"channel":binding2.channel,"principal":binding2.principal,"memberInstance":binding2.member_instance,"agent":binding2.agent,
            "modelRef":binding2.model_ref,"model":binding2.model,"instructions":binding2.instructions,"maxSteps":binding2.max_steps,"maxTools":binding2.max_tools,"budgetMs":binding2.budget_ms,
            "humanInputAllowMembers":false,"humanInputMaxWaitSeconds":86400,
            "agentSecret":{"kind":"file","path":token_file},"modelSecret":{"kind":"file","path":model_file}}],
            "subscriptions":[{"id":"restart-subscription","tenant":tenant,"channel":binding.channel,"principal":owner,"provider":"github","repositoryId":42,"installationId":7,"secret":{"kind":"file","path":webhook_file}}, {"id":"linear-restart-subscription","tenant":tenant,"channel":binding2.channel,"principal":owner,"provider":"linear","organizationId":"org-fixture","teamId":"team-fixture","projectId":"project-fixture","secret":{"kind":"file","path":webhook_file}}]});
        private_write(&config_file,&serde_json::to_vec(&worker_json).unwrap());
        let marker=dir.path().join("acquired"); let addr1=dir.path().join("addr-one"); let addr2=dir.path().join("addr-two");
        let mut first=launch(&root,&web,&config_file,&addr1,&marker,"model"); file_ready(&addr1,&mut first).await;
        let address=std::fs::read_to_string(&addr1).unwrap();
        let client=reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(5)).build().unwrap();
        let payload=serde_json::json!({"action":"opened","repository":{"id":42},"installation":{"id":7}}).to_string();
        use hmac::{Hmac,Mac}; let mut mac=Hmac::<Sha256>::new_from_slice(b"synthetic-webhook-secret-for-fixture").unwrap(); mac.update(payload.as_bytes());
        let signature=format!("sha256={}",hex::encode(mac.finalize().into_bytes()));
        let send=|address: &str| client.post(format!("http://{address}/webhooks/github/restart-subscription")).header("host","pharos.constpi.com").header("x-github-delivery","restart-delivery").header("x-github-event","issues").header("x-hub-signature-256",&signature).body(payload.clone());
        assert_eq!(send(&address).send().await.expect("signed webhook request").status(),200);
        file_ready(&marker,&mut first).await;
        let db=runtime.open_database().unwrap(); let (steps,deadline):(i64,i64)=db.query_row("SELECT r.steps,r.deadline_ms FROM sa_delivery d JOIN sa_run r ON r.id=d.run WHERE d.subscription='restart-subscription' AND d.delivery='restart-delivery'",[],|r|Ok((r.get(0)?,r.get(1)?))).unwrap(); assert_eq!(steps,1); drop(db);
        first.stop(); drop(first);
        let mut second=launch(&root,&web,&config_file,&addr2,&marker,"normal"); file_ready(&addr2,&mut second).await;
        let address=std::fs::read_to_string(&addr2).unwrap(); assert_eq!(send(&address).send().await.expect("duplicate webhook request").status(),200);
        await_state(&runtime,"restart-delivery","unknown").await;
        let db=runtime.open_database().unwrap();
        let (count,run,final_steps,stored_deadline):(i64,String,i64,i64)=db.query_row("SELECT count(*),max(r.id),max(r.steps),max(r.deadline_ms) FROM sa_delivery d JOIN sa_run r ON r.id=d.run WHERE d.subscription='restart-subscription' AND d.delivery='restart-delivery'",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
        assert_eq!((count,final_steps,stored_deadline),(1,steps,deadline)); drop(db);
        assert!(runtime.collaboration().unwrap().tasks(&user,&binding.channel).unwrap().is_empty());
        // Explicitly abandon the unknown run; a new delivery is a new request.
        Coordinator::open(&runtime).unwrap().cancel(&run).unwrap();
        // A different delivery ID with the same body is deliberately deduplicated.
        let next_payload=serde_json::json!({"action":"opened","repository":{"id":42},"installation":{"id":7},"issue":{"id":2}}).to_string();
        let mut next_mac=Hmac::<Sha256>::new_from_slice(b"synthetic-webhook-secret-for-fixture").unwrap(); next_mac.update(next_payload.as_bytes());
        let next_signature=format!("sha256={}",hex::encode(next_mac.finalize().into_bytes()));
        assert_eq!(client.post(format!("http://{address}/webhooks/github/restart-subscription")).header("host","pharos.constpi.com").header("x-github-delivery","post-recovery-delivery").header("x-github-event","issues").header("x-hub-signature-256",&next_signature).body(next_payload).send().await.unwrap().status(),200);
        let until=Instant::now()+Duration::from_secs(20);
        loop {
            let db=runtime.open_database().unwrap();
            let exists:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM sa_delivery WHERE subscription='restart-subscription' AND delivery='post-recovery-delivery')",[],|r|r.get(0)).unwrap();
            drop(db);
            if exists { break; }
            if Instant::now()>=until {
                let db=runtime.open_database().unwrap();
                let mut q=db.prepare("SELECT delivery FROM sa_delivery WHERE subscription='restart-subscription' ORDER BY delivery").unwrap();
                let ids=q.query_map([],|r|r.get::<_,String>(0)).unwrap().collect::<std::result::Result<Vec<_>,_>>().unwrap();
                panic!("synthetic new delivery not admitted; fixture deliveries: {ids:?}");
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
        await_state(&runtime,"post-recovery-delivery","complete").await;
        let tasks=runtime.collaboration().unwrap().tasks(&user,&binding.channel).unwrap();
        assert_eq!(tasks.len(),1); assert_eq!(tasks[0].objective,"Inspect synthetic issue");
        second.stop(); drop(second);
        // Hold a real Host after its canonical thread commit but before it records
        // the tool receipt. Terminating this process must preserve unknown.
        let effect_marker=dir.path().join("effect-committed"); let addr3=dir.path().join("addr-three"); let addr4=dir.path().join("addr-four");
        let mut third=launch(&root,&web,&config_file,&addr3,&effect_marker,"effect"); file_ready(&addr3,&mut third).await;
        let address=std::fs::read_to_string(&addr3).unwrap();
        let now=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;
        let body=serde_json::json!({"organizationId":"org-fixture","data":{"teamId":"team-fixture","projectId":"project-fixture"},"webhookTimestamp":now,"type":"Issue","action":"create"}).to_string();
        let mut mac=Hmac::<Sha256>::new_from_slice(b"synthetic-webhook-secret-for-fixture").unwrap(); mac.update(body.as_bytes());
        let sig=hex::encode(mac.finalize().into_bytes());
        let unknown_send=|address: &str| client.post(format!("http://{address}/webhooks/linear/linear-restart-subscription")).header("host","pharos.constpi.com").header("linear-delivery","unknown-delivery").header("linear-signature",&sig).body(body.clone());
        assert_eq!(unknown_send(&address).send().await.expect("signed unknown webhook").status(),200);
        file_ready(&effect_marker,&mut third).await;
        let db=runtime.open_database().unwrap();
        let tool_state:String=db.query_row("SELECT t.state FROM sa_delivery d JOIN sa_tool t ON t.run=d.run WHERE d.subscription='linear-restart-subscription' AND d.delivery='unknown-delivery'",[],|r|r.get(0)).unwrap();
        assert_eq!(tool_state,"unknown"); drop(db);
        assert_eq!(runtime.collaboration().unwrap().threads(&user,&binding2.channel).unwrap().len(),1);
        third.stop(); drop(third);
        let mut fourth=launch(&root,&web,&config_file,&addr4,&effect_marker,"normal"); file_ready(&addr4,&mut fourth).await;
        let address=std::fs::read_to_string(&addr4).unwrap(); assert_eq!(unknown_send(&address).send().await.expect("unknown duplicate request").status(),200);
        let db=runtime.open_database().unwrap();
        let (count,run_state):(i64,String)=db.query_row("SELECT count(*),coalesce(max(r.status),'') FROM sa_delivery d JOIN sa_run r ON r.id=d.run WHERE d.subscription='linear-restart-subscription' AND d.delivery='unknown-delivery'",[],|r|Ok((r.get(0)?,r.get(1)?))).unwrap();
        assert_eq!(count,1); assert_eq!(run_state,"unknown"); drop(db);
        let db=runtime.open_database().unwrap();
        let fenced:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM sa_channel c JOIN sa_delivery d ON d.run=c.active_run WHERE c.channel=?1 AND d.subscription='linear-restart-subscription' AND d.delivery='unknown-delivery')",[&binding2.channel],|r|r.get(0)).unwrap();
        assert!(fenced); drop(db);
        assert_eq!(runtime.collaboration().unwrap().threads(&user,&binding2.channel).unwrap().len(),1);
        assert_eq!(runtime.collaboration().unwrap().tasks(&user,&binding.channel).unwrap().len(),1);
        fourth.stop(); drop(fourth);
        // Real elapsed budget: restart may serve other traffic, but it must not invoke
        // a model or produce an effect for this expired run.
        let mut short=worker_json.clone(); short["bindings"][0]["budgetMs"]=serde_json::json!(10000);
        let short_file=dir.path().join("short-config.json"); private_write(&short_file,&serde_json::to_vec(&short).unwrap());
        let short_marker=dir.path().join("short-model"); let short_addr=dir.path().join("short-addr");
        let mut short_host=launch(&root,&web,&short_file,&short_addr,&short_marker,"model"); file_ready(&short_addr,&mut short_host).await;
        send_action(&client,&std::fs::read_to_string(&short_addr).unwrap(),"expired-delivery","closed").await;
        file_ready(&short_marker,&mut short_host).await; let expired_before=state(&runtime,"expired-delivery"); assert_eq!(expired_before.0,"modeling");
        short_host.stop(); drop(short_host);
        let expiry_bound=Instant::now()+Duration::from_secs(15);
        loop { let now=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64; if now>expired_before.2 { break; } assert!(Instant::now()<expiry_bound,"fixture expiry wait exceeded bound"); tokio::time::sleep(Duration::from_millis(50)).await; }
        let expired_addr=dir.path().join("expired-addr"); let no_model=dir.path().join("expired-model-must-not-run");
        let mut expired_host=launch(&root,&web,&short_file,&expired_addr,&no_model,"model"); file_ready(&expired_addr,&mut expired_host).await;
        await_state(&runtime,"expired-delivery","unknown").await;
        let db=runtime.open_database().unwrap(); let expired_run:String=db.query_row("SELECT run FROM sa_delivery WHERE subscription='restart-subscription' AND delivery='expired-delivery'",[],|r|r.get(0)).unwrap(); drop(db);
        assert!(Coordinator::open(&runtime).unwrap().expire_if_due(&expired_run).unwrap());
        let expired_after=state(&runtime,"expired-delivery"); assert_eq!(expired_after.0,"expired");
        assert_eq!((expired_after.1,expired_after.2),(expired_before.1,expired_before.2)); assert!(!no_model.exists());
        assert_eq!(runtime.collaboration().unwrap().threads(&user,&binding.channel).unwrap().len(),1);
        expired_host.stop(); drop(expired_host);
        // A different model config cannot recover another model's in-flight run.
        let model_marker=dir.path().join("model-before-change"); let model_addr=dir.path().join("model-before-addr");
        let mut model_host=launch(&root,&web,&config_file,&model_addr,&model_marker,"model"); file_ready(&model_addr,&mut model_host).await;
        send_action(&client,&std::fs::read_to_string(&model_addr).unwrap(),"model-changed","assigned").await;
        file_ready(&model_marker,&mut model_host).await; let model_before=state(&runtime,"model-changed"); model_host.stop(); drop(model_host);
        let mut changed=worker_json.clone(); changed["bindings"][0]["model"]=serde_json::json!("synthetic-other-model");
        let changed_file=dir.path().join("changed-model-config.json"); private_write(&changed_file,&serde_json::to_vec(&changed).unwrap());
        let changed_addr=dir.path().join("changed-model-addr"); let mut changed_host=launch(&root,&web,&changed_file,&changed_addr,&model_marker,"normal");
        file_ready(&changed_addr,&mut changed_host).await; await_state(&runtime,"model-changed","unknown").await;
        let changed_state=state(&runtime,"model-changed"); assert_eq!((changed_state.1,changed_state.2),(model_before.1,model_before.2));
        assert_eq!(runtime.collaboration().unwrap().threads(&user,&binding.channel).unwrap().len(),1); changed_host.stop(); drop(changed_host);
        // Restore the original model to release this synthetic stale run before
        // the independently fenced live Channel-membership scenario.
        let restored_addr=dir.path().join("original-model-addr"); let mut restored=launch(&root,&web,&config_file,&restored_addr,&model_marker,"normal");
        file_ready(&restored_addr,&mut restored).await; await_state(&runtime,"model-changed","unknown").await; restored.stop(); drop(restored);
        let db=runtime.open_database().unwrap(); let model_run:String=db.query_row("SELECT run FROM sa_delivery WHERE subscription='restart-subscription' AND delivery='model-changed'",[],|r|r.get(0)).unwrap(); drop(db);
        Coordinator::open(&runtime).unwrap().cancel(&model_run).unwrap();
        let member_marker=dir.path().join("member-before-change"); let member_addr=dir.path().join("member-before-addr");
        let mut member_host=launch(&root,&web,&config_file,&member_addr,&member_marker,"model"); file_ready(&member_addr,&mut member_host).await;
        send_action(&client,&std::fs::read_to_string(&member_addr).unwrap(),"membership-changed","unassigned").await;
        file_ready(&member_marker,&mut member_host).await; let member_before=state(&runtime,"membership-changed"); member_host.stop(); drop(member_host);
        let store=runtime.collaboration().unwrap(); let threads_before=store.threads(&user,&binding.channel).unwrap().len();
        store.set_member(&user,&binding.channel,&actor,"member",false).unwrap(); drop(store);
        let denied_addr=dir.path().join("member-denied-addr"); let mut denied=launch(&root,&web,&config_file,&denied_addr,&member_marker,"normal");
        assert!(!await_terminal(&mut denied).await.success()); assert!(!denied_addr.exists()); denied.stop(); drop(denied);
        assert_eq!(state(&runtime,"membership-changed"),member_before); assert_eq!(runtime.collaboration().unwrap().threads(&user,&binding.channel).unwrap().len(),threads_before);
        let store=runtime.collaboration().unwrap(); store.set_member(&user,&binding.channel,&actor,"member",true).unwrap(); drop(store);
        let restored_addr=dir.path().join("member-restored-addr"); let mut restored=launch(&root,&web,&config_file,&restored_addr,&member_marker,"normal");
        file_ready(&restored_addr,&mut restored).await; await_state(&runtime,"membership-changed","unknown").await; restored.stop(); drop(restored);
        let db=runtime.open_database().unwrap(); let member_run:String=db.query_row("SELECT run FROM sa_delivery WHERE subscription='restart-subscription' AND delivery='membership-changed'",[],|r|r.get(0)).unwrap(); drop(db);
        Coordinator::open(&runtime).unwrap().cancel(&member_run).unwrap();
        let threads_before_revoke=runtime.collaboration().unwrap().threads(&user,&binding.channel).unwrap().len();
        // A revoked Agent cannot use startup recovery to reacquire its old run.
        let revoked_marker=dir.path().join("revoked-acquired"); let addr5=dir.path().join("addr-five"); let addr6=dir.path().join("addr-six");
        let mut fifth=launch(&root,&web,&config_file,&addr5,&revoked_marker,"model"); file_ready(&addr5,&mut fifth).await;
        let address=std::fs::read_to_string(&addr5).unwrap();
        let body=serde_json::json!({"action":"reopened","repository":{"id":42},"installation":{"id":7}}).to_string();
        let mut mac=Hmac::<Sha256>::new_from_slice(b"synthetic-webhook-secret-for-fixture").unwrap(); mac.update(body.as_bytes());
        let sig=format!("sha256={}",hex::encode(mac.finalize().into_bytes()));
        assert_eq!(client.post(format!("http://{address}/webhooks/github/restart-subscription")).header("host","pharos.constpi.com").header("x-github-delivery","revoked-delivery").header("x-github-event","issues").header("x-hub-signature-256",sig).body(body).send().await.expect("signed revocation fixture").status(),200);
        file_ready(&revoked_marker,&mut fifth).await; fifth.stop(); drop(fifth);
        let db=runtime.open_database().unwrap();
        let before:(String,i64,i64)=db.query_row("SELECT r.status,r.steps,r.deadline_ms FROM sa_delivery d JOIN sa_run r ON r.id=d.run WHERE d.subscription='restart-subscription' AND d.delivery='revoked-delivery'",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap(); drop(db);
        assert_eq!(before.0,"modeling");
        let authority=FixtureAuthority { tenant:binding.tenant.clone(), owner:binding.principal.clone(), membership:binding.member_instance.clone() };
        let mut registry=Registry::open(&runtime).unwrap();
        registry.revoke(&authority,&User { principal:&binding.principal, membership:&binding.member_instance },&binding.agent).unwrap();
        assert!(registry.candidate_by_id(&binding.agent).is_err()); drop(registry);
        let mut sixth=launch(&root,&web,&config_file,&addr6,&revoked_marker,"normal");
        let until=Instant::now()+Duration::from_secs(20);
        let exit=loop { if let Some(status)=sixth.0.as_mut().unwrap().try_wait().unwrap() { break status; } assert!(Instant::now()<until,"revoked Host did not fail closed"); tokio::time::sleep(Duration::from_millis(40)).await; };
        assert!(!exit.success()); assert!(!addr6.exists()); sixth.stop(); drop(sixth);
        let db=runtime.open_database().unwrap();
        let after:(String,i64,i64)=db.query_row("SELECT r.status,r.steps,r.deadline_ms FROM sa_delivery d JOIN sa_run r ON r.id=d.run WHERE d.subscription='restart-subscription' AND d.delivery='revoked-delivery'",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
        assert_eq!(before,after); drop(db);
        assert_eq!(runtime.collaboration().unwrap().threads(&user,&binding.channel).unwrap().len(),threads_before_revoke);
    }
}
