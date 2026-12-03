#![cfg(feature = "superagent")]
use hmac::{Hmac, Mac};
use pharos_server::{
    integrations::{self, Delivery, DurableInbox, Outcome, Rejection, Source, Subscription},
    orchestration::{self, Binding, ChannelBusiness},
    superagent::{Coordinator, ModelPort, Scope, Turn},
    TenantCatalog, TenantId,
};
use serde_json::{json, Value};
use sha2::Sha256;
use std::{
    collections::HashMap,
    sync::atomic::{AtomicUsize, Ordering},
};
#[derive(Default)]
struct Inbox {
    ids: HashMap<String, [u8; 32]>,
    hashes: Vec<[u8; 32]>,
}
impl DurableInbox for Inbox {
    fn record(
        &mut self,
        _: &Subscription,
        id: &str,
        hash: &[u8; 32],
        _: &str,
        _: &[u8],
    ) -> Result<Outcome, Rejection> {
        if let Some(old) = self.ids.get(id) {
            return if old == hash {
                Ok(Outcome::Duplicate)
            } else {
                Err(Rejection::Conflict)
            };
        }
        if self.hashes.contains(hash) {
            return Ok(Outcome::Duplicate);
        }
        self.ids.insert(id.into(), *hash);
        self.hashes.push(*hash);
        Ok(Outcome::Accepted)
    }
}
fn sign(body: &[u8], github: bool) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(b"fixture-secret-123456").unwrap();
    mac.update(body);
    let h = hex::encode(mac.finalize().into_bytes());
    if github {
        format!("sha256={h}")
    } else {
        h
    }
}
fn sub(source: Source) -> Subscription {
    Subscription {
        id: "sub".into(),
        tenant: "tenant".into(),
        channel: "channel".into(),
        principal: "person".into(),
        source,
        secret: b"fixture-secret-123456".to_vec(),
    }
}
#[test]
fn signed_webhook_rejects_invalid_foreign_and_replay() {
    let mut inbox = Inbox::default();
    let gh = sub(Source::Github {
        repository_id: 42,
        installation_id: Some(7),
    });
    let body = br#"{"repository":{"id":42},"installation":{"id":7}}"#;
    let sig = sign(body, true);
    let d = Delivery {
        delivery_id: "d1",
        signature: &sig,
        event: Some("push"),
        body,
    };
    assert_eq!(
        integrations::accept(&mut inbox, &gh, &d, 1000),
        Ok(Outcome::Accepted)
    );
    assert_eq!(
        integrations::accept(&mut inbox, &gh, &d, 1000),
        Ok(Outcome::Duplicate)
    );
    let d = Delivery {
        delivery_id: "d2",
        signature: &sig,
        event: Some("push"),
        body,
    };
    assert_eq!(
        integrations::accept(&mut inbox, &gh, &d, 1000),
        Ok(Outcome::Duplicate)
    );
    let foreign = sub(Source::Github {
        repository_id: 43,
        installation_id: Some(7),
    });
    assert_eq!(
        integrations::accept(&mut inbox, &foreign, &d, 1000),
        Err(Rejection::Forbidden)
    );
    let bad = Delivery {
        signature: "sha256=0000000000000000000000000000000000000000000000000000000000000000",
        ..d
    };
    assert_eq!(
        integrations::accept(&mut inbox, &gh, &bad, 1000),
        Err(Rejection::Forbidden)
    );
    assert_eq!(inbox.ids.len(), 1);
    let ci = br#"{"repository":{"id":42},"installation":{"id":7},"workflow_run":{"id":10}}"#;
    let ci_sig = sign(ci, true);
    let ci_delivery = Delivery {
        delivery_id: "ci",
        signature: &ci_sig,
        event: Some("workflow_run"),
        body: ci,
    };
    assert_eq!(
        integrations::accept(&mut inbox, &gh, &ci_delivery, 1000),
        Ok(Outcome::Accepted)
    );
    let linear = sub(Source::Linear {
        organization_id: "org".into(),
        team_id: None,
        project_id: None,
    });
    let body=br#"{"organizationId":"org","webhookTimestamp":100000,"type":"Comment","action":"create","data":{}}"#;
    let sig = sign(body, false);
    let d = Delivery {
        delivery_id: "l1",
        signature: &sig,
        event: None,
        body,
    };
    assert_eq!(
        integrations::accept(&mut inbox, &linear, &d, 100001),
        Ok(Outcome::Accepted)
    );
    assert_eq!(
        integrations::accept(&mut inbox, &linear, &d, 160001),
        Err(Rejection::Forbidden)
    );
}
struct Model(AtomicUsize);
impl ModelPort for Model {
    fn turn(&mut self, _: &Scope, _: &[String]) -> Result<Turn, String> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Err("must not be called".into())
    }
}
struct Business;
#[test]
fn guest_source_cannot_dispatch_node_even_with_local_agent_authority() {
    use pharos_server::superagent::{BusinessPort, Call, ToolOutcome};
    let b = Binding { tenant:"tenant-a".into(), channel:"channel".into(), principal:"principal".into(), member_instance:"member".into(), agent:"agent".into(), model_ref:"model".into(), model_config_revision:"v1".into(), max_steps:3, max_tools:3, budget_ms:60000, human_input_allow_members:false, human_input_max_wait_seconds:86400 };
    let scope = Scope { tenant:b.tenant.clone(), channel:b.channel.clone(), principal:b.principal.clone(), member_instance:b.member_instance.clone(), agent:b.agent.clone(), model_ref:"model\0v1".into() };
    let mut business = Business;
    let request = pharos_protocol::node_stream::NodeDesktopControlRequest { command:"version".into(), args:vec![], timeout_ms:None };
    assert_eq!(business.operate_desktop(&b, "default", "node", "grant", request), ToolOutcome::Complete(json!({"ok":false,"error":"desktop operation unavailable"}).to_string()));
    let mut port = orchestration::AuthorizedPort { binding:&b, business:&mut business, direct_owner:None, direct_consent:None, direct_created_threads:vec![], channel_main_source:None, guest_source:true };
    let call = Call { id:"call".into(), name:"dispatch_task".into(), arguments:json!({"threadId":"t","nodeId":"n","grantId":"g","revision":1}).to_string() };
    let ToolOutcome::Complete(receipt) = port.execute(&scope, "operation", &call) else { panic!("a definite refusal must complete without execution") };
    assert_eq!(serde_json::from_str::<Value>(&receipt).unwrap(), json!({"ok":false,"error":"guest execution unavailable"}));
    let effect = pharos_server::superagent_surface::Effect::from_record("operation".into(), call.name.clone(), "complete".into(), Some(receipt)).unwrap();
    assert_eq!(effect.outcome, "rejected");
    assert!(effect.references.as_object().unwrap().is_empty());
    let discovery = Call { id:"call3".into(), name:"list_execution_targets".into(), arguments:json!({}).to_string() };
    assert_eq!(port.execute(&scope, "operation3", &discovery), ToolOutcome::Complete(json!({"ok":false,"error":"guest execution unavailable"}).to_string()));
    let create = Call { id:"call2".into(), name:"create_task".into(), arguments:json!({"threadId":"t","objective":"start a node"}).to_string() };
    assert_eq!(port.execute(&scope, "operation2", &create), ToolOutcome::Complete(json!({"ok":false,"error":"guest execution unavailable"}).to_string()));
}
#[test]
fn guest_event_replay_persists_source_and_revocation_blocks_model() {
    use pharos_server::orchestration::{ChannelEvent,ChannelEventSource,GuestEventOrigin,consume_channel_events};
    struct GuestBusiness { allow: bool }
    impl ChannelBusiness for GuestBusiness {
        fn authorize_history(&mut self,_:&Binding)->bool { true }
        fn authorize_guest_source(&mut self,_:&Binding,_:&GuestEventOrigin)->orchestration::GuestAuthorization { if self.allow { orchestration::GuestAuthorization::Allowed } else { orchestration::GuestAuthorization::Denied } }
        fn read_thread(&mut self,_:&Binding,_:&str)->Result<Value,()> { Ok(json!({})) }
        fn create_task(&mut self,_:&Binding,_:&str,_:&str,_:&str)->Result<Value,()> { Err(()) }
        fn dispatch_task(&mut self,_:&Binding,_:&str,_:&str,_:&str,_:&str,_:i64)->Result<Value,()> { Err(()) }
        fn publish_message(&mut self,_:&Binding,_:&str,_:&str,_:&str)->Result<Value,()> { Err(()) }
        fn request_human_review(&mut self,_:&Binding,_:&str,_:&str)->Result<Value,()> { Err(()) }
    }
    struct Source { fail_ack:bool }
    impl ChannelEventSource for Source {
        fn pending(&mut self,_:&str,_:&str,_:usize)->pharos_server::Result<Vec<ChannelEvent>> { Ok(vec![ChannelEvent{id:"42".into(),channel:"channel".into(),kind:"guest_channel_message_posted".into(),entity:"msg".into()}]) }
        fn guest_origin(&mut self,_:&str,_:&str)->pharos_server::Result<orchestration::GuestOriginLookup> { Ok(orchestration::GuestOriginLookup::Found(GuestEventOrigin{sequence:42,channel:"channel".into(),kind:"guest_channel_message_posted".into(),entity:"msg".into(),subject_kind:"human".into(),grant_id:"grant".into(),grant_epoch:1})) }
        fn acknowledge(&mut self,_:&str,_:&str,_:&str)->pharos_server::Result<()> { if self.fail_ack {self.fail_ack=false;Err(pharos_server::Error::Conflict)} else {Ok(())} }
    }
    let root=std::env::temp_dir().join(format!("guest-wake-{}",uuid::Uuid::new_v4()));
    let cat=TenantCatalog::initialize(&root).unwrap(); let rt=cat.bootstrap(&TenantId::parse("tenant-a").unwrap()).unwrap();
    let mut c=Coordinator::initialize(&rt).unwrap();
    let b=Binding{tenant:"tenant-a".into(),channel:"channel".into(),principal:"principal".into(),member_instance:"member".into(),agent:"agent".into(),model_ref:"model".into(),model_config_revision:"v1".into(),max_steps:3,max_tools:3,budget_ms:60000,human_input_allow_members:false,human_input_max_wait_seconds:86400};
    let mut business=GuestBusiness{allow:true}; let mut source=Source{fail_ack:true};
    assert!(consume_channel_events(&mut c,&b,&mut business,&mut source,10).is_err());
    drop(c); let mut c=Coordinator::open(&rt).unwrap();
    assert_eq!(consume_channel_events(&mut c,&b,&mut business,&mut source,10).unwrap(),1);
    let runs=c.ready_runs("channel",10).unwrap(); assert_eq!(runs.len(),1);
    assert_eq!(c.channel_main_source(&runs[0],"agent").unwrap().as_deref(),Some("msg"));
    business.allow=false; let mut model=Model(AtomicUsize::new(0));
    assert!(orchestration::run(&mut c,&runs[0],&b,&mut model,&mut business).is_err());
    assert_eq!(model.0.load(Ordering::SeqCst),0);
    drop(c); std::fs::remove_dir_all(root).unwrap();
}
#[test]
fn guest_invalid_source_acknowledges_but_unavailable_retries() {
    use pharos_server::orchestration::{ChannelEvent,ChannelEventSource,GuestOriginLookup,consume_channel_events};
    struct Source { unavailable:bool, acked:Vec<String> }
    impl ChannelEventSource for Source {
        fn pending(&mut self,_:&str,_:&str,_:usize)->pharos_server::Result<Vec<ChannelEvent>> {
            Ok(vec![ChannelEvent{id:"1".into(),channel:"channel".into(),kind:"guest_message_posted".into(),entity:"thread:msg".into()},ChannelEvent{id:"2".into(),channel:"channel".into(),kind:"manual_wake".into(),entity:"thread:next".into()}].into_iter().filter(|e| !self.acked.contains(&e.id)).collect())
        }
        fn guest_origin(&mut self,_:&str,_:&str)->pharos_server::Result<GuestOriginLookup> { Ok(if self.unavailable {GuestOriginLookup::Unavailable} else {GuestOriginLookup::InvalidSource}) }
        fn acknowledge(&mut self,_:&str,_:&str,id:&str)->pharos_server::Result<()> {self.acked.push(id.into());Ok(())}
    }
    let root=std::env::temp_dir().join(format!("guest-denial-{}",uuid::Uuid::new_v4())); let cat=TenantCatalog::initialize(&root).unwrap(); let rt=cat.bootstrap(&TenantId::parse("tenant-a").unwrap()).unwrap(); let mut c=Coordinator::initialize(&rt).unwrap();
    let b=Binding{tenant:"tenant-a".into(),channel:"channel".into(),principal:"principal".into(),member_instance:"member".into(),agent:"agent".into(),model_ref:"model".into(),model_config_revision:"v1".into(),max_steps:3,max_tools:3,budget_ms:60000,human_input_allow_members:false,human_input_max_wait_seconds:86400};
    let mut s=Source{unavailable:true,acked:vec![]}; assert!(consume_channel_events(&mut c,&b,&mut Business,&mut s,10).is_err()); assert!(s.acked.is_empty());
    s.unavailable=false; assert_eq!(consume_channel_events(&mut c,&b,&mut Business,&mut s,10).unwrap(),1); assert_eq!(s.acked,vec!["1","2"]); assert_eq!(c.ready_runs("channel",10).unwrap().len(),1);
    drop(c); let c=Coordinator::open(&rt).unwrap(); assert!(c.notes("channel").unwrap().is_empty()); drop(c); std::fs::remove_dir_all(root).unwrap();
}
#[test]
fn guest_pending_tool_resumes_after_authority_outage() {
    use pharos_server::orchestration::{ChannelEvent,ChannelEventSource,GuestEventOrigin,GuestOriginLookup,GuestAuthorization,consume_channel_events};
    struct B { reads:usize, available:bool }
    impl ChannelBusiness for B {
        fn authorize_history(&mut self,_:&Binding)->bool {true}
        fn authorize_guest_source(&mut self,_:&Binding,_:&GuestEventOrigin)->GuestAuthorization {if self.available {GuestAuthorization::Allowed} else {GuestAuthorization::Unavailable}}
        fn read_thread(&mut self,_:&Binding,_:&str)->Result<Value,()> {self.reads+=1;Ok(json!({}))}
        fn create_task(&mut self,_:&Binding,_:&str,_:&str,_:&str)->Result<Value,()> {Err(())}
        fn dispatch_task(&mut self,_:&Binding,_:&str,_:&str,_:&str,_:&str,_:i64)->Result<Value,()> {Err(())}
        fn publish_message(&mut self,_:&Binding,_:&str,_:&str,_:&str)->Result<Value,()> {Err(())}
        fn request_human_review(&mut self,_:&Binding,_:&str,_:&str)->Result<Value,()> {Err(())}
    }
    struct S;
    impl ChannelEventSource for S {
        fn pending(&mut self,_:&str,_:&str,_:usize)->pharos_server::Result<Vec<ChannelEvent>> {Ok(vec![ChannelEvent{id:"42".into(),channel:"channel".into(),kind:"guest_message_posted".into(),entity:"thread:msg".into()}])}
        fn guest_origin(&mut self,_:&str,_:&str)->pharos_server::Result<GuestOriginLookup> {Ok(GuestOriginLookup::Found(GuestEventOrigin{sequence:42,channel:"channel".into(),kind:"guest_message_posted".into(),entity:"thread:msg".into(),subject_kind:"human".into(),grant_id:"grant".into(),grant_epoch:1}))}
        fn acknowledge(&mut self,_:&str,_:&str,_:&str)->pharos_server::Result<()> {Ok(())}
    }
    let root=std::env::temp_dir().join(format!("guest-pending-{}",uuid::Uuid::new_v4())); let cat=TenantCatalog::initialize(&root).unwrap(); let rt=cat.bootstrap(&TenantId::parse("tenant-a").unwrap()).unwrap(); let mut c=Coordinator::initialize(&rt).unwrap();
    let b=Binding{tenant:"tenant-a".into(),channel:"channel".into(),principal:"principal".into(),member_instance:"member".into(),agent:"agent".into(),model_ref:"model".into(),model_config_revision:"v1".into(),max_steps:3,max_tools:3,budget_ms:60000,human_input_allow_members:false,human_input_max_wait_seconds:86400};
    let mut business=B{reads:0,available:true}; consume_channel_events(&mut c,&b,&mut business,&mut S,10).unwrap(); let run=c.ready_runs("channel",10).unwrap().remove(0);
    let db=rt.open_database().unwrap(); let call=serde_json::to_string(&rig_core::completion::message::CallId::from_wire("call")).unwrap();
    db.execute("INSERT INTO sa_tool(operation,run,call_id,name,arguments,state) VALUES('op',?1,?2,'read_thread',?3,'pending')",rusqlite::params![run,call,json!({"threadId":"thread"}).to_string()]).unwrap(); drop(db);
    orchestration::block_ready_for_binding(&mut c,&b,10).unwrap();
    assert_eq!(c.status(&run).unwrap(), "blocked_retry");
    let mut model=Model(AtomicUsize::new(0)); business.available=false;
    orchestration::run_ready(&mut c,&b,&mut model,&mut business,10).unwrap();
    assert_eq!(c.status(&run).unwrap(), "blocked_retry"); assert_eq!(business.reads,0);
    drop(c); let mut c=Coordinator::open(&rt).unwrap();
    assert_eq!(c.status(&run).unwrap(), "blocked_retry");
    let mut changed=b.clone(); changed.model_config_revision="v2".into();
    orchestration::run_ready(&mut c,&changed,&mut model,&mut business,10).unwrap();
    assert_eq!(c.status(&run).unwrap(), "blocked_scope");
    assert_eq!(c.run_scope(&run).unwrap().model_ref, "model\0v1");
    business.available=true; orchestration::run_ready(&mut c,&b,&mut model,&mut business,10).unwrap(); assert_eq!(business.reads,1); assert_eq!(model.0.load(Ordering::SeqCst),1);
    assert_ne!(c.status(&run).unwrap(), "blocked_scope");
    drop(c); std::fs::remove_dir_all(root).unwrap();
}
impl ChannelBusiness for Business {
    fn authorize_history(&mut self, _: &Binding) -> bool {
        true
    }
    fn read_thread(&mut self, _: &Binding, _: &str) -> Result<Value, ()> {
        Ok(json!({}))
    }
    fn create_task(&mut self, _: &Binding, _: &str, _: &str, _: &str) -> Result<Value, ()> {
        Err(())
    }
    fn dispatch_task(
        &mut self,
        _: &Binding,
        _: &str,
        _: &str,
        _: &str,
        _: &str,
        _: i64,
    ) -> Result<Value, ()> {
        Err(())
    }
    fn publish_message(&mut self, _: &Binding, _: &str, _: &str, _: &str) -> Result<Value, ()> {
        Err(())
    }
    fn request_human_review(&mut self, _: &Binding, _: &str, _: &str) -> Result<Value, ()> {
        Err(())
    }
}

#[test]
fn authorized_port_validates_multiline_text_and_tool_arguments() {
    use pharos_server::superagent::{BusinessPort, Call, ToolOutcome};

    struct TextBusiness;
    impl ChannelBusiness for TextBusiness {
        fn authorize_history(&mut self, _: &Binding) -> bool {
            true
        }
        fn read_thread(&mut self, _: &Binding, _: &str) -> Result<Value, ()> {
            Err(())
        }
        fn create_task(
            &mut self,
            _: &Binding,
            _: &str,
            thread: &str,
            objective: &str,
        ) -> Result<Value, ()> {
            Ok(json!({"threadId": thread, "objective": objective}))
        }
        fn dispatch_task(
            &mut self,
            _: &Binding,
            _: &str,
            _: &str,
            _: &str,
            _: &str,
            _: i64,
        ) -> Result<Value, ()> {
            Err(())
        }
        fn publish_message(
            &mut self,
            _: &Binding,
            _: &str,
            thread: &str,
            body: &str,
        ) -> Result<Value, ()> {
            Ok(json!({"threadId": thread, "body": body}))
        }
        fn reply_channel_message(
            &mut self,
            _: &Binding,
            _: &str,
            message: &str,
            body: &str,
        ) -> Result<Value, ()> {
            Ok(json!({"messageId": message, "body": body}))
        }
        fn request_human_review(&mut self, _: &Binding, _: &str, _: &str) -> Result<Value, ()> {
            Err(())
        }
    }

    let binding = Binding {
        tenant: "tenant-a".into(),
        channel: "channel".into(),
        principal: "principal".into(),
        member_instance: "member".into(),
        agent: "agent".into(),
        model_ref: "model".into(),
        model_config_revision: "v1".into(),
        max_steps: 3,
        max_tools: 3,
        budget_ms: 60_000,
        human_input_allow_members: false,
        human_input_max_wait_seconds: 86400,
    };
    let scope = Scope {
        tenant: binding.tenant.clone(),
        channel: binding.channel.clone(),
        principal: binding.principal.clone(),
        member_instance: binding.member_instance.clone(),
        agent: binding.agent.clone(),
        model_ref: "model\0v1".into(),
    };
    let mut port = orchestration::AuthorizedPort {
        binding: &binding,
        business: &mut TextBusiness,
        direct_owner: None,
        direct_consent: None,
        direct_created_threads: vec![],
        channel_main_source: Some("message"),
        guest_source: false,
    };
    let mut execute = |name: &str, arguments: Value| {
        let call = Call {
            id: "call".into(),
            name: name.into(),
            arguments: arguments.to_string(),
        };
        port.execute(&scope, "operation", &call)
    };

    let text = "First line\r\n\tSecond line";
    for (name, args) in [
        (
            "publish_message",
            json!({"threadId": "thread", "body": text}),
        ),
        (
            "create_task",
            json!({"threadId": "thread", "objective": text}),
        ),
        (
            "reply_channel_message",
            json!({"messageId": "message", "body": text}),
        ),
    ] {
        let expected = ToolOutcome::Complete(json!({"ok": true, "result": args}).to_string());
        assert_eq!(execute(name, args), expected, "{name}");
    }

    for args in [
        json!({"threadId": "thread"}),
        json!({"threadId": "thread", "body": "text", "extra": true}),
        json!({"threadId": "thread\nother", "body": "text"}),
        json!({"threadId": "thread", "body": false}),
        json!({"threadId": "thread", "body": "text\0"}),
        json!({"threadId": "thread", "body": "x".repeat(16_385)}),
    ] {
        assert_eq!(
            execute("publish_message", args),
            ToolOutcome::Complete(json!({"ok":false,"error":"invalid arguments"}).to_string())
        );
    }
    assert_eq!(
        execute("unknown_tool", json!({})),
        ToolOutcome::Complete(json!({"ok":false,"error":"invalid or unsupported tool"}).to_string())
    );
    assert_eq!(
        execute("read_thread", json!({"threadId": "thread"})),
        ToolOutcome::Complete(json!({"ok":false,"error":"read failed"}).to_string())
    );
    assert_eq!(
        execute(
            "dispatch_task",
            json!({"threadId": "thread", "nodeId": "node", "grantId": "grant", "revision": 1}),
        ),
        ToolOutcome::Unknown
    );
}

#[test]
fn membership_mismatch_is_rejected_before_model() {
    let root = std::env::temp_dir().join(format!("pharos-orchestration-{}", uuid::Uuid::new_v4()));
    let cat = TenantCatalog::initialize(&root).unwrap();
    let rt = cat
        .bootstrap(&TenantId::parse("tenant-a").unwrap())
        .unwrap();
    let mut c = Coordinator::initialize(&rt).unwrap();
    let mut b = Binding {
        tenant: "tenant-a".into(),
        channel: "channel".into(),
        principal: "principal".into(),
        member_instance: "member-a".into(),
        agent: "agent".into(),
        model_ref: "trusted".into(),
        model_config_revision: "fingerprint-v1".into(),
        max_steps: 3,
        max_tools: 3,
        budget_ms: 60_000,
        human_input_allow_members: false,
        human_input_max_wait_seconds: 86400,
    };
    let run = orchestration::enqueue(&mut c, &b, "event", "hello").unwrap();
    b.model_config_revision = "fingerprint-v2".into();
    let mut model = Model(AtomicUsize::new(0));
    assert!(orchestration::run(&mut c, &run, &b, &mut model, &mut Business).is_err());
    assert_eq!(model.0.load(Ordering::SeqCst), 0);
    b.model_config_revision = "fingerprint-v1".into();
    b.member_instance = "member-b".into();
    assert!(orchestration::run(&mut c, &run, &b, &mut model, &mut Business).is_err());
    assert_eq!(model.0.load(Ordering::SeqCst), 0);
    drop(c);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn verified_delivery_and_wake_survive_reopen_without_replay() {
    use pharos_server::orchestration::CoordinatorInbox;
    let root = std::env::temp_dir().join(format!("pharos-webhook-{}", uuid::Uuid::new_v4()));
    let cat = TenantCatalog::initialize(&root).unwrap();
    let rt = cat
        .bootstrap(&TenantId::parse("tenant-a").unwrap())
        .unwrap();
    let mut coordinator = Coordinator::initialize(&rt).unwrap();
    let binding = Binding {
        tenant: "tenant-a".into(),
        channel: "channel".into(),
        principal: "principal".into(),
        member_instance: "member".into(),
        agent: "agent".into(),
        model_ref: "trusted".into(),
        model_config_revision: "fingerprint-v1".into(),
        max_steps: 3,
        max_tools: 3,
        budget_ms: 60_000,
        human_input_allow_members: false,
        human_input_max_wait_seconds: 86400,
    };
    let mut sub = sub(Source::Github {
        repository_id: 42,
        installation_id: Some(7),
    });
    sub.tenant = "tenant-a".into();
    sub.channel = "channel".into();
    sub.principal = "principal".into();
    let body = br#"{"repository":{"id":42},"installation":{"id":7},"ref":"refs/heads/main","before":"1111111111111111111111111111111111111111","after":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","deleted":false}"#;
    let sig = sign(body, true);
    let delivery = Delivery {
        delivery_id: "delivery-1",
        signature: &sig,
        event: Some("push"),
        body,
    };
    assert_eq!(
        integrations::accept(
            &mut CoordinatorInbox {
                coordinator: &mut coordinator,
                binding: &binding
            },
            &sub,
            &delivery,
            1000
        ),
        Ok(Outcome::Accepted)
    );
    drop(coordinator);
    let mut reopened = Coordinator::open(&rt).unwrap();
    assert_eq!(
        integrations::accept(
            &mut CoordinatorInbox {
                coordinator: &mut reopened,
                binding: &binding
            },
            &sub,
            &delivery,
            1000
        ),
        Ok(Outcome::Duplicate)
    );
    let other = Delivery {
        delivery_id: "delivery-2",
        ..delivery
    };
    assert_eq!(
        integrations::accept(
            &mut CoordinatorInbox {
                coordinator: &mut reopened,
                binding: &binding
            },
            &sub,
            &other,
            1000
        ),
        Ok(Outcome::Duplicate)
    );
    let db = rt.open_database().unwrap();
    let count: i64 = db
        .query_row("SELECT count(*) FROM sa_run", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 1);
    drop(db);
    drop(reopened);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn authority_withdrawn_between_turns_blocks_second_model_call() {
    use pharos_server::superagent::rig_adapter;
    use rig_core::completion::message::{AssistantContent, AssistantMessage};
    struct Script(usize);
    impl ModelPort for Script {
        fn turn(&mut self, _: &Scope, _: &[String]) -> Result<Turn, String> {
            self.0 += 1;
            rig_adapter::completed_turn(AssistantMessage::new(vec![AssistantContent::tool_call(
                "call",
                "read_thread".try_into().unwrap(),
                json!({"threadId":"thread"}),
            )]))
        }
    }
    struct Revoked {
        checks: usize,
    }
    impl ChannelBusiness for Revoked {
        fn authorize_history(&mut self, _: &Binding) -> bool {
            self.checks += 1;
            self.checks == 1
        }
        fn read_thread(&mut self, _: &Binding, _: &str) -> Result<Value, ()> {
            Ok(json!({}))
        }
        fn create_task(&mut self, _: &Binding, _: &str, _: &str, _: &str) -> Result<Value, ()> {
            Err(())
        }
        fn dispatch_task(
            &mut self,
            _: &Binding,
            _: &str,
            _: &str,
            _: &str,
            _: &str,
            _: i64,
        ) -> Result<Value, ()> {
            Err(())
        }
        fn publish_message(&mut self, _: &Binding, _: &str, _: &str, _: &str) -> Result<Value, ()> {
            Err(())
        }
        fn request_human_review(&mut self, _: &Binding, _: &str, _: &str) -> Result<Value, ()> {
            Err(())
        }
    }
    let root = std::env::temp_dir().join(format!("pharos-revoked-{}", uuid::Uuid::new_v4()));
    let cat = TenantCatalog::initialize(&root).unwrap();
    let rt = cat
        .bootstrap(&TenantId::parse("tenant-a").unwrap())
        .unwrap();
    let mut c = Coordinator::initialize(&rt).unwrap();
    let b = Binding {
        tenant: "tenant-a".into(),
        channel: "channel".into(),
        principal: "principal".into(),
        member_instance: "member".into(),
        agent: "agent".into(),
        model_ref: "model".into(),
        model_config_revision: "v1".into(),
        max_steps: 3,
        max_tools: 3,
        budget_ms: 60_000,
        human_input_allow_members: false,
        human_input_max_wait_seconds: 86400,
    };
    let run = orchestration::enqueue(&mut c, &b, "wake", "go").unwrap();
    let mut model = Script(0);
    let mut business = Revoked { checks: 0 };
    assert!(orchestration::run(&mut c, &run, &b, &mut model, &mut business).is_err());
    assert_eq!(model.0, 1);
    assert_eq!(c.status(&run).unwrap(), "cancelled");
    drop(c);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn scripted_coordinator_creates_task_in_real_channel_store() {
    use pharos_server::{
        agents::{Authority, Registry, User},
        collaboration::{ChatActor, ChatActorKind},
        orchestration::SharedChannelBusiness,
        superagent::rig_adapter,
    };
    use rig_core::completion::message::{AssistantContent, AssistantMessage};
    struct Live;
    impl Authority for Live {
        fn membership_current(&self, tenant: &str, principal: &str, membership: &str) -> bool {
            tenant == "tenant-a"
                && ((principal == "owner" && membership == "member")
                    || (principal == "bob" && membership == "member-b"))
        }
        fn is_admin(&self, _: &str, _: &str, _: &str) -> bool {
            false
        }
        fn desktop_control(&self, tenant: &str, node: &str, owner: &str, member_key: &str, operation: &str, request: pharos_protocol::node_stream::NodeDesktopControlRequest) -> Result<pharos_protocol::node_stream::NodeDesktopControlResult, pharos_server::agents::DesktopControlError> {
            assert_eq!((tenant, node, owner, request.command.as_str()), ("tenant-a", "node", "owner", "version"));
            match operation {
                "rejected-op" => return Err(pharos_server::agents::DesktopControlError::Rejected("sensitive raw reason".into())),
                "unavailable-op" => return Err(pharos_server::agents::DesktopControlError::Unavailable),
                "unknown-op" => return Err(pharos_server::agents::DesktopControlError::Unknown),
                _ => assert_eq!(operation, "desktop-op"),
            }
            assert!(!member_key.is_empty());
            Ok(pharos_protocol::node_stream::NodeDesktopControlResult { exit_code: 0, stdout: "{}".into(), stdout_json: Some(json!({})), stderr: String::new(), duration_ms: 1, timed_out: false, truncated: false, artifact: None })
        }
    }
    struct Script {
        thread: String,
        calls: usize,
    }
    impl ModelPort for Script {
        fn turn(&mut self, _: &Scope, _: &[String]) -> Result<Turn, String> {
            self.calls += 1;
            let parts = if self.calls == 1 {
                vec![AssistantContent::tool_call(
                    "call-1",
                    "create_task".try_into().unwrap(),
                    json!({"threadId":self.thread,"objective":"do work"}),
                )]
            } else {
                vec![AssistantContent::text("done")]
            };
            rig_adapter::completed_turn(AssistantMessage::new(parts))
        }
    }
    let root = std::env::temp_dir().join(format!("pharos-port-{}", uuid::Uuid::new_v4()));
    let cat = TenantCatalog::initialize(&root).unwrap();
    let rt = cat
        .bootstrap(&TenantId::parse("tenant-a").unwrap())
        .unwrap();
    let store = rt.initialize_collaboration().unwrap();
    let mut registry = Registry::initialize(&rt).unwrap();
    let user = User {
        principal: "owner",
        membership: "member",
    };
    let expiry = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
        + 600;
    let (agent, token) = registry
        .register(
            &Live,
            &user,
            "agent",
            None,
            None,
            expiry,
            &[
                "task.create".into(),
                "task.dispatch".into(),
                "channel.read".into(),
                "channel.post".into(),
                "review.request".into(),
            ],
        )
        .unwrap();
    let (limited_agent, limited_token) = registry.register(&Live, &user, "limited", None, None, expiry, &["channel.read".into()]).unwrap();
    let owner = ChatActor {
        kind: ChatActorKind::User,
        actor_id: "owner".into(),
        owner_principal_id: "owner".into(),
        membership_instance: "member".into(),
        session_ref: None,
    };
    let agent_actor = ChatActor {
        kind: ChatActorKind::Agent,
        actor_id: agent.id.clone(),
        owner_principal_id: agent.owner.clone(),
        membership_instance: agent.membership.clone(),
        session_ref: None,
    };
    let channel = store
        .create_channel(&owner, "channel-key", "Channel")
        .unwrap();
    let thread = store
        .create_thread(&owner, "thread-key", &channel.channel_id, "Thread")
        .unwrap();
    store
        .set_member(&owner, &channel.channel_id, &agent_actor, "member", true)
        .unwrap();
    let binding = Binding {
        tenant: "tenant-a".into(),
        channel: channel.channel_id.clone(),
        principal: "owner".into(),
        member_instance: "member".into(),
        agent: agent.id.clone(),
        model_ref: "trusted".into(),
        model_config_revision: "v1".into(),
        max_steps: 3,
        max_tools: 3,
        budget_ms: 60_000,
        human_input_allow_members: false,
        human_input_max_wait_seconds: 86400,
    };
    let mut coordinator = Coordinator::initialize(&rt).unwrap();
    let run = orchestration::enqueue(&mut coordinator, &binding, "manual-wake", "go").unwrap();
    let mut model = Script {
        thread: thread.thread_id.clone(),
        calls: 0,
    };
    let mut business = SharedChannelBusiness {
        store: &store,
        registry: &registry,
        authority: &Live,
        agent_token: &token,
        guest_authorizer: None,
    };
    assert_eq!(
        orchestration::run(&mut coordinator, &run, &binding, &mut model, &mut business).unwrap(),
        "complete"
    );
    let task = store
        .task(&owner, &channel.channel_id, &thread.thread_id)
        .unwrap();
    assert_eq!(task.objective, "do work");
    assert_eq!(task.review_policy, "required");
    assert_eq!(model.calls, 2);
    // Actual registry capability failure precedes any store dispatch; a ready
    // task is likewise a definite review preflight rejection.
    {
        use pharos_server::orchestration::BusinessOutcome;
        let mut limited_binding=binding.clone(); limited_binding.agent=limited_agent.id.clone();
        let mut limited=SharedChannelBusiness { store:&store, registry:&registry, authority:&Live, agent_token:&limited_token, guest_authorizer:None };
        assert!(matches!(limited.dispatch_task_outcome(&limited_binding,"no-capability",&thread.thread_id,"node","grant",task.revision),BusinessOutcome::Rejected));
        assert!(store.task(&owner,&channel.channel_id,&thread.thread_id).unwrap().attempts.is_empty());
        assert!(matches!(business.request_human_review_outcome(&binding,"review-ready",&thread.thread_id),BusinessOutcome::Rejected));
        {
            use pharos_server::orchestration::AuthorizedPort;
            use pharos_server::superagent::{BusinessPort, Call, ToolOutcome};
            let scope=Scope {tenant:binding.tenant.clone(),channel:binding.channel.clone(),principal:binding.principal.clone(),member_instance:binding.member_instance.clone(),agent:limited_binding.agent.clone(),model_ref:format!("{}\0{}",binding.model_ref,binding.model_config_revision)};
            let call=Call{id:"preflight".into(),name:"dispatch_task".into(),arguments:json!({"threadId":thread.thread_id,"nodeId":"node","grantId":"grant","revision":task.revision}).to_string()};
            let mut port=AuthorizedPort {binding:&limited_binding,business:&mut limited,direct_owner:None,direct_consent:None,direct_created_threads:vec![],channel_main_source:None,guest_source:false};
            let ToolOutcome::Complete(result)=port.execute(&scope,"preflight",&call) else {panic!("expected definite rejection")};
            assert_eq!(serde_json::from_str::<Value>(&result).unwrap()["ok"],false);
        }
        {
            use pharos_server::orchestration::AuthorizedPort;
            use pharos_server::superagent::{BusinessPort, Call, ToolOutcome};
            let scope=Scope {tenant:binding.tenant.clone(),channel:binding.channel.clone(),principal:binding.principal.clone(),member_instance:binding.member_instance.clone(),agent:binding.agent.clone(),model_ref:format!("{}\0{}",binding.model_ref,binding.model_config_revision)};
            let call=Call{id:"review".into(),name:"request_human_review".into(),arguments:json!({"threadId":thread.thread_id}).to_string()};
            let mut port=AuthorizedPort {binding:&binding,business:&mut business,direct_owner:None,direct_consent:None,direct_created_threads:vec![],channel_main_source:None,guest_source:false};
            let ToolOutcome::Complete(result)=port.execute(&scope,"review",&call) else {panic!("expected definite rejection")};
            assert_eq!(serde_json::from_str::<Value>(&result).unwrap()["ok"],false);
        }
        assert!(matches!(business.dispatch_task_outcome(&binding,"missing-grant",&thread.thread_id,"node","missing",task.revision),BusinessOutcome::Rejected));
        assert!(store.task(&owner,&channel.channel_id,&thread.thread_id).unwrap().attempts.is_empty());
    }
    // A second create in the same Thread is a definite transaction rejection,
    // not an unknown effect that permanently blocks this private conversation.
    {
        use pharos_server::superagent::{DirectConsent, DirectOwner};
        struct DuplicateTask { thread: String, step: usize }
        impl ModelPort for DuplicateTask {
            fn turn(&mut self, _: &Scope, history: &[String]) -> Result<Turn, String> {
                self.step += 1;
                let part = if self.step == 1 {
                    AssistantContent::tool_call("duplicate", "create_task".try_into().unwrap(), json!({"threadId":self.thread,"objective":"second"}))
                } else {
                    assert!(history.iter().any(|message| message.contains("task rejected")));
                    AssistantContent::text("task already exists")
                };
                rig_adapter::completed_turn(AssistantMessage::new(vec![part]))
            }
        }
        let direct_owner = DirectOwner { principal: "owner".into(), member_instance: "member".into() };
        let consent = DirectConsent { channel_id: channel.channel_id.clone(), actions: vec!["create_task".into()], thread_ids: vec![thread.thread_id.clone()] };
        let receipt = orchestration::direct_send(&mut coordinator, &binding, &direct_owner, &mut business, "duplicate-task", "create again", &consent).unwrap();
        let mut duplicate = DuplicateTask { thread: thread.thread_id.clone(), step: 0 };
        assert_eq!(orchestration::run(&mut coordinator, &receipt.run_id, &binding, &mut duplicate, &mut business).unwrap(), "complete");
        assert_eq!(duplicate.step, 2);
        assert_eq!(store.task(&owner, &channel.channel_id, &thread.thread_id).unwrap().objective, "do work");
        let db = rusqlite::Connection::open(root.join("tenants/tenant-a/collaboration.sqlite3")).unwrap();
        let count: i64 = db.query_row("SELECT count(*) FROM hosted_operations WHERE kind='task' AND result_id=?1", [&thread.thread_id], |r| r.get(0)).unwrap();
        assert_eq!(count, 1);
        let empty = DirectConsent { channel_id: channel.channel_id.clone(), actions: vec![], thread_ids: vec![] };
        let follow = orchestration::direct_send(&mut coordinator, &binding, &direct_owner, &mut business, "after-duplicate", "continue", &empty).unwrap();
        struct Answer;
        impl ModelPort for Answer {
            fn turn(&mut self, _: &Scope, _: &[String]) -> Result<Turn, String> {
                rig_adapter::completed_turn(AssistantMessage::new(vec![AssistantContent::text("continued")]))
            }
        }
        assert_eq!(orchestration::run(&mut coordinator, &follow.run_id, &binding, &mut Answer, &mut business).unwrap(), "complete");
    }
    let no_task = store.create_thread(&owner, "empty-thread-key", &channel.channel_id, "Empty").unwrap();
    assert!(business.read_thread(&binding, &no_task.thread_id).unwrap()["task"].is_null());
    // If a committed result is lost at the seam, keep it unknown and fenced.
    {
        use pharos_server::orchestration::AuthorizedPort;
        use pharos_server::superagent::{BusinessPort, Call, ToolOutcome};
        struct LostAfterCommit<'a, B: ChannelBusiness>(AuthorizedPort<'a, B>);
        impl<B: ChannelBusiness> BusinessPort for LostAfterCommit<'_, B> {
            fn execute(&mut self, scope: &Scope, operation: &str, call: &Call) -> ToolOutcome {
                match self.0.execute(scope, operation, call) {
                    ToolOutcome::Complete(_) => ToolOutcome::Unknown,
                    other => other,
                }
            }
        }
        let run = orchestration::enqueue(&mut coordinator, &binding, "lost-task", "create task").unwrap();
        let lease = coordinator.acquire(&run).unwrap();
        let mut script = Script { thread: no_task.thread_id.clone(), calls: 0 };
        coordinator.run_turn(&lease, &mut script).unwrap();
        let mut lost = LostAfterCommit(AuthorizedPort { binding: &binding, business: &mut business, direct_owner: None, direct_consent: None, direct_created_threads: vec![], channel_main_source: None, guest_source: false });
        coordinator.execute_next(&lease, &mut lost).unwrap();
        assert_eq!(coordinator.status(&run).unwrap(), "unknown");
        assert_eq!(store.task(&owner, &channel.channel_id, &no_task.thread_id).unwrap().objective, "do work");
        assert!(coordinator.execute_next(&lease, &mut lost).is_err());
    }
    let db = rusqlite::Connection::open(root.join("tenants/tenant-a/collaboration.sqlite3")).unwrap();
    db.execute("UPDATE hosted_tasks SET result='finished', state='awaiting_review', revision=7 WHERE thread_id=?1", [&thread.thread_id]).unwrap();
    let read = business.read_thread(&binding, &thread.thread_id).unwrap();
    assert_eq!(read["task"]["result"], "finished");
    assert_eq!(read["task"]["revision"], 7);
    assert_eq!(read["task"]["resultDigest"], format!("{:x}", <Sha256 as sha2::Digest>::digest(b"finished")));
    let mut foreign = binding.clone();
    foreign.tenant = "another-tenant".into();
    assert!(business.read_thread(&foreign, &thread.thread_id).is_err());
    db.execute("UPDATE hosted_tasks SET result=NULL, state=?2, revision=?3 WHERE thread_id=?1", rusqlite::params![thread.thread_id, task.state, task.revision]).unwrap();
    // A private user explicitly delegates two actions in this Channel. The
    // second tool can target only the Thread created by the first tool.
    struct DirectScript<'a> {
        store: &'a pharos_server::collaboration::CollaborationStore,
        actor: &'a ChatActor,
        channel: &'a str,
        step: usize,
    }
    impl ModelPort for DirectScript<'_> {
        fn turn(&mut self, _: &Scope, history: &[String]) -> Result<Turn, String> {
            self.step += 1;
            let part = match self.step {
                1 => AssistantContent::tool_call(
                    "private-create",
                    "create_thread".try_into().unwrap(),
                    json!({"title":"Delegated"}),
                ),
                2 => {
                    let thread = self
                        .store
                        .threads(self.actor, self.channel)
                        .unwrap()
                        .into_iter()
                        .find(|t| t.title == "Delegated")
                        .unwrap()
                        .thread_id;
                    assert!(history.iter().any(|h| h.contains(&thread)));
                    AssistantContent::tool_call(
                        "private-task",
                        "create_task".try_into().unwrap(),
                        json!({"threadId":thread,"objective":"delegated objective"}),
                    )
                }
                _ => AssistantContent::text("delegation complete"),
            };
            rig_adapter::completed_turn(AssistantMessage::new(vec![part]))
        }
    }
    use pharos_server::superagent::{DirectConsent, DirectOwner};
    let direct_owner = DirectOwner {
        principal: "owner".into(),
        member_instance: "member".into(),
    };
    let mut foreign_channel = binding.clone();
    foreign_channel.channel = "foreign-channel".into();
    assert!(orchestration::direct_list(
        &coordinator,
        &foreign_channel,
        &direct_owner,
        &mut business,
        0,
        100
    )
    .is_err());
    let consent = DirectConsent {
        channel_id: channel.channel_id.clone(),
        actions: vec!["create_thread".into(), "create_task".into()],
        thread_ids: vec![],
    };
    let receipt = orchestration::direct_send(
        &mut coordinator,
        &binding,
        &direct_owner,
        &mut business,
        "direct-create",
        "Please delegate",
        &consent,
    )
    .unwrap();
    let mut direct_model = DirectScript {
        store: &store,
        actor: &owner,
        channel: &channel.channel_id,
        step: 0,
    };
    assert_eq!(
        orchestration::run(
            &mut coordinator,
            &receipt.run_id,
            &binding,
            &mut direct_model,
            &mut business
        )
        .unwrap(),
        "complete"
    );
    let delegated = store
        .threads(&owner, &channel.channel_id)
        .unwrap()
        .into_iter()
        .find(|t| t.title == "Delegated")
        .unwrap();
    assert_eq!(
        store
            .task(&owner, &channel.channel_id, &delegated.thread_id)
            .unwrap()
            .objective,
        "delegated objective"
    );
    drop(coordinator);
    let mut coordinator = Coordinator::open(&rt).unwrap();
    let no_consent = DirectConsent {
        channel_id: channel.channel_id.clone(),
        actions: vec![],
        thread_ids: vec![],
    };
    let next = orchestration::direct_send(
        &mut coordinator,
        &binding,
        &direct_owner,
        &mut business,
        "direct-next",
        "What happened?",
        &no_consent,
    )
    .unwrap();
    struct Followup { thread: String }
    impl ModelPort for Followup {
        fn turn(&mut self, _: &Scope, history: &[String]) -> Result<Turn, String> {
            use rig_core::completion::message::{Message, UserContent};
            assert!(history.iter().any(|h| h.contains("Please delegate")));
            assert!(history.iter().any(|h| h.contains("delegation complete")));
            let parsed: Vec<Message> = history.iter().map(|h| serde_json::from_str(h).unwrap()).collect();
            let calls: Vec<_> = parsed.iter().flat_map(|m| match m { Message::Assistant(a) => a.tool_calls().collect::<Vec<_>>(), _ => vec![] }).filter(|c| c.function.name.as_str()=="create_task" && c.function.arguments["threadId"]==self.thread).collect();
            assert_eq!(calls.len(), 1);
            assert_eq!(calls[0].function.arguments["threadId"], self.thread);
            assert_eq!(calls[0].function.arguments["objective"], "delegated objective");
            let results: Vec<_> = parsed.iter().flat_map(|m| match m { Message::User { content } => content.iter().filter_map(|v| if let UserContent::ToolResult(r)=v {Some(r)} else {None}).collect::<Vec<_>>(), _=>vec![] }).filter(|r| r.call==calls[0].id && r.name.as_str()=="create_task").collect();
            assert_eq!(results.len(),1);
            assert!(serde_json::to_string(results[0]).unwrap().contains(&self.thread));
            rig_adapter::completed_turn(AssistantMessage::new(vec![AssistantContent::text("continued")]))
        }
    }
    let task_count_before: i64 = db.query_row("SELECT count(*) FROM hosted_operations WHERE kind='task' AND result_id=?1", [&delegated.thread_id], |r|r.get(0)).unwrap();
    assert_eq!(task_count_before,1);
    assert_eq!(
        orchestration::run(
            &mut coordinator,
            &next.run_id,
            &binding,
            &mut Followup { thread: delegated.thread_id.clone() },
            &mut business
        )
        .unwrap(),
        "complete"
    );
    let task_count_after: i64 = db.query_row("SELECT count(*) FROM hosted_operations WHERE kind='task' AND result_id=?1", [&delegated.thread_id], |r|r.get(0)).unwrap();
    assert_eq!(task_count_after, task_count_before);
    let bob = ChatActor {
        kind: ChatActorKind::User,
        actor_id: "bob".into(),
        owner_principal_id: "bob".into(),
        membership_instance: "member-b".into(),
        session_ref: None,
    };
    store
        .set_member(&owner, &channel.channel_id, &bob, "member", true)
        .unwrap();
    let bob_owner = DirectOwner {
        principal: "bob".into(),
        member_instance: "member-b".into(),
    };
    let bob_run = orchestration::direct_send(
        &mut coordinator,
        &binding,
        &bob_owner,
        &mut business,
        "bob-request",
        "Bob private",
        &no_consent,
    )
    .unwrap();
    assert!(orchestration::direct_status(
        &coordinator,
        &binding,
        &direct_owner,
        &mut business,
        &bob_run.run_id
    )
    .is_err());
    let private_db=rt.open_database().unwrap();
    let mut private_query=private_db.prepare("SELECT body FROM sa_message WHERE run=?1 ORDER BY seq").unwrap();
    let bob_history: Vec<String>=private_query.query_map([&bob_run.run_id],|row|row.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap();
    assert!(bob_history.iter().any(|message| message.contains("Bob private")));
    assert!(!bob_history.iter().any(|message| message.contains("delegated objective") || message.contains(&delegated.thread_id)));
    drop(private_query); drop(private_db);
    store
        .set_member(&owner, &channel.channel_id, &bob, "member", false)
        .unwrap();
    assert!(
        orchestration::direct_list(&coordinator, &binding, &bob_owner, &mut business, 0, 100)
            .is_err()
    );
    let mut blocked = Model(AtomicUsize::new(0));
    assert!(orchestration::run(
        &mut coordinator,
        &bob_run.run_id,
        &binding,
        &mut blocked,
        &mut business
    )
    .is_err());
    assert_eq!(blocked.0.load(Ordering::SeqCst), 0);
    let grant = pharos_server::collaboration::Grant {
        id: "g".into(),
        node_id: "node".into(),
        owner_principal: "owner".into(),
        member_key: owner.member_key(),
        channel_id: channel.channel_id.clone(),
        session_ref: "opaque".into(),
        project_ref: None,
        expires: expiry,
        revision: 1,
        enabled: true,
        allowed_operations: vec!["session.send".into()],
    };
    store.publish_grant(&owner, &grant).unwrap();
    let request = pharos_protocol::node_stream::NodeDesktopControlRequest { command: "version".into(), args: vec![], timeout_ms: None };
    let denied = business.operate_desktop(&binding, "denied", "node", "g", request);
    assert_eq!(denied, pharos_server::superagent::ToolOutcome::Complete(json!({"ok":false,"error":"desktop grant denied"}).to_string()));
    let pharos_server::superagent::ToolOutcome::Complete(receipt) = denied else { panic!("expected rejection") };
    assert_eq!(pharos_server::superagent_surface::Effect::from_record("denied".into(), "operate_desktop".into(), "complete".into(), Some(receipt)).unwrap().outcome, "rejected");
    let discovered = business.list_execution_targets(&binding).unwrap();
    assert_eq!(discovered, json!({"targets":[{"nodeId":"node","grantId":"g","grantRevision":1,"allowedOperations":["session.send"]}]}));
    {
        use pharos_server::orchestration::BusinessOutcome;
        let dispatch_thread = store.create_thread(&owner, "revision-thread", &channel.channel_id, "Revision").unwrap();
        let dispatch_task = store.create_task(&owner, "revision-task", &channel.channel_id, &dispatch_thread.thread_id, "work", "required").unwrap();
        let mut updated_grant = grant.clone(); updated_grant.id = "revision-grant".into();
        store.publish_grant(&owner, &updated_grant).unwrap(); updated_grant.revision = 2;
        store.publish_grant(&owner, &updated_grant).unwrap();
        assert!(matches!(business.dispatch_task_outcome(&binding, "stale-dispatch", &dispatch_thread.thread_id, "node", "revision-grant", 2), BusinessOutcome::Rejected));
        let unchanged = store.task(&owner, &channel.channel_id, &dispatch_thread.thread_id).unwrap();
        assert_eq!(unchanged.revision, dispatch_task.revision); assert!(unchanged.attempts.is_empty());
        assert!(matches!(business.dispatch_task_outcome(&binding, "correct-dispatch", &dispatch_thread.thread_id, "node", "revision-grant", dispatch_task.revision), BusinessOutcome::Complete(_)));
        assert_eq!(store.task(&owner, &channel.channel_id, &dispatch_thread.thread_id).unwrap().attempts.len(), 1);
        updated_grant.enabled = false; updated_grant.revision = 3; store.publish_grant(&owner, &updated_grant).unwrap();
    }
    {
        use pharos_server::superagent::{BusinessPort, Call, ToolOutcome};
        let scope = Scope {
            tenant: binding.tenant.clone(),
            channel: binding.channel.clone(),
            principal: binding.principal.clone(),
            member_instance: binding.member_instance.clone(),
            agent: binding.agent.clone(),
            model_ref: "trusted\0v1".into(),
        };
        let discovery = Call {
            id: "discovery".into(),
            name: "list_execution_targets".into(),
            arguments: json!({}).to_string(),
        };
        let mut port = orchestration::AuthorizedPort {
            binding: &binding,
            business: &mut business,
            direct_owner: None,
            direct_consent: None,
            direct_created_threads: vec![],
            channel_main_source: None,
            guest_source: false,
        };
        let expected = ToolOutcome::Complete(json!({"ok":true,"result":discovered}).to_string());
        assert_eq!(port.execute(&scope, "channel-discovery", &discovery), expected);
        let mut foreign_scope = scope.clone();
        foreign_scope.channel = "another-channel".into();
        assert_eq!(port.execute(&foreign_scope, "foreign-discovery", &discovery), ToolOutcome::Complete(json!({"ok":false,"error":"authorization rejected"}).to_string()));
        port.direct_owner = Some(&direct_owner);
        assert_eq!(port.execute(&scope, "direct-discovery", &discovery), expected);
        let other_channel = store.create_channel(&owner, "other-channel-key", "Other").unwrap();
        let other_thread = store.create_thread(&owner, "other-thread-key", &other_channel.channel_id, "Other").unwrap();
        let foreign_thread = Call {
            id: "foreign-thread".into(),
            name: "read_thread".into(),
            arguments: json!({"threadId":other_thread.thread_id}).to_string(),
        };
        assert_eq!(port.execute(&scope, "foreign-thread", &foreign_thread), ToolOutcome::Complete(json!({"ok":false,"error":"authorization rejected"}).to_string()));
    }
    let mut desktop_grant = grant.clone();
    desktop_grant.id = "desktop-grant".into();
    desktop_grant.allowed_operations.push("desktop.control".into());
    store.publish_grant(&owner, &desktop_grant).unwrap();
    let request = pharos_protocol::node_stream::NodeDesktopControlRequest { command: "version".into(), args: vec![], timeout_ms: None };
    let result = business.operate_desktop(&binding, "desktop-op", "node", "desktop-grant", request);
    assert!(matches!(result, pharos_server::superagent::ToolOutcome::Complete(value) if value.contains("\"exitCode\":0")));
    for (operation, error) in [("rejected-op", "desktop operation rejected"), ("unavailable-op", "desktop operation unavailable")] {
        let request = pharos_protocol::node_stream::NodeDesktopControlRequest { command:"version".into(), args:vec![], timeout_ms:None };
        let result = business.operate_desktop(&binding, operation, "node", "desktop-grant", request);
        assert_eq!(result, pharos_server::superagent::ToolOutcome::Complete(json!({"ok":false,"error":error}).to_string()));
        let pharos_server::superagent::ToolOutcome::Complete(receipt) = result else { panic!("expected rejection") };
        assert_eq!(pharos_server::superagent_surface::Effect::from_record(operation.into(), "operate_desktop".into(), "complete".into(), Some(receipt)).unwrap().outcome, "rejected");
    }
    let request = pharos_protocol::node_stream::NodeDesktopControlRequest { command:"version".into(), args:vec![], timeout_ms:None };
    assert_eq!(business.operate_desktop(&binding, "unknown-op", "node", "desktop-grant", request), pharos_server::superagent::ToolOutcome::Unknown);
    assert_eq!(pharos_server::superagent_surface::Effect::from_record("unknown-op".into(), "operate_desktop".into(), "unknown".into(), None).unwrap().outcome, "uncertain");
    desktop_grant.enabled = false;
    desktop_grant.revision = 2;
    store.publish_grant(&owner, &desktop_grant).unwrap();
    let mut disabled = grant.clone();
    disabled.enabled = false;
    disabled.revision = 2;
    store.publish_grant(&owner, &disabled).unwrap();
    assert_eq!(business.list_execution_targets(&binding).unwrap(), json!({"targets":[]}));
    disabled.enabled = true;
    disabled.revision = 3;
    store.publish_grant(&owner, &disabled).unwrap();
    let op = store
        .dispatch(
            &owner,
            "dispatch",
            &channel.channel_id,
            &thread.thread_id,
            "node",
            "g",
            task.revision,
        )
        .unwrap();
    let cmd = store.claim("node", &owner).unwrap().unwrap();
    store
        .receipt("node", &owner, &op, cmd.lease_epoch, "started", None)
        .unwrap();
    store
        .receipt(
            "node",
            &owner,
            &op,
            cmd.lease_epoch,
            "completed",
            Some("result"),
        )
        .unwrap();
    let awaiting = store
        .task(&owner, &channel.channel_id, &thread.thread_id)
        .unwrap();
    struct ReviewModel {
        thread: String,
        calls: usize,
    }
    impl ModelPort for ReviewModel {
        fn turn(&mut self, _: &Scope, _: &[String]) -> Result<Turn, String> {
            self.calls += 1;
            let p = if self.calls == 1 {
                vec![AssistantContent::tool_call(
                    "review-call",
                    "request_human_review".try_into().unwrap(),
                    json!({"threadId":self.thread}),
                )]
            } else {
                vec![AssistantContent::text("reviewed")]
            };
            rig_adapter::completed_turn(AssistantMessage::new(p))
        }
    }
    let review_run =
        orchestration::enqueue(&mut coordinator, &binding, "review-wake", "review").unwrap();
    let mut reviewer = ReviewModel {
        thread: thread.thread_id.clone(),
        calls: 0,
    };
    assert_eq!(
        orchestration::run(
            &mut coordinator,
            &review_run,
            &binding,
            &mut reviewer,
            &mut business
        )
        .unwrap(),
        "waiting"
    );
    drop(coordinator);
    let digest = awaiting.result_digest().unwrap();
    assert!(store
        .review(
            &owner,
            &channel.channel_id,
            &thread.thread_id,
            awaiting.revision - 1,
            &digest,
            true
        )
        .is_err());
    store
        .review(
            &owner,
            &channel.channel_id,
            &thread.thread_id,
            awaiting.revision,
            &digest,
            true,
        )
        .unwrap();
    let mut coordinator = Coordinator::open(&rt).unwrap();
    assert_eq!(
        orchestration::reconcile_reviews(&mut coordinator, &binding, &mut business).unwrap(),
        1
    );
    assert_eq!(coordinator.status(&review_run).unwrap(), "ready");
    assert_eq!(
        orchestration::run(
            &mut coordinator,
            &review_run,
            &binding,
            &mut reviewer,
            &mut business
        )
        .unwrap(),
        "complete"
    );
    assert_eq!(reviewer.calls, 2);
    // Exercise the real chat outbox and per-Agent cursor, including task and
    // human-message wakeups; the Agent's own task event is not re-delivered.
    use pharos_server::orchestration::{
        consume_channel_events, ChannelEventSource, SharedEventSource,
    };
    let second_thread = store
        .create_thread(&owner, "thread-2", &channel.channel_id, "Second")
        .unwrap();
    store
        .create_task(
            &owner,
            "task-2",
            &channel.channel_id,
            &second_thread.thread_id,
            "human task",
            "required",
        )
        .unwrap();
    store
        .post_message(
            &owner,
            "human-message",
            &channel.channel_id,
            &second_thread.thread_id,
            "hello",
        )
        .unwrap();
    let source_business = SharedChannelBusiness {
        store: &store,
        registry: &registry,
        authority: &Live,
        agent_token: &token,
        guest_authorizer: None,
    };
    let mut source = SharedEventSource {
        binding: &binding,
        business: source_business,
    };
    let pending = source
        .pending(&binding.channel, &binding.agent, 100)
        .unwrap();
    assert!(pending.iter().any(|e| e.kind == "message_posted"));
    assert!(pending
        .iter()
        .any(|e| e.kind == "task_created" && e.entity.starts_with(&second_thread.thread_id)));
    assert!(!pending
        .iter()
        .any(|e| e.kind == "task_created" && e.entity.starts_with(&thread.thread_id)));
    assert!(
        consume_channel_events(&mut coordinator, &binding, &mut business, &mut source, 100)
            .unwrap()
            >= 2
    );
    assert!(source
        .pending(&binding.channel, &binding.agent, 100)
        .unwrap()
        .is_empty());
    // Check the persisted coordinator wake produced by the real task outbox.
    let db = rt.open_database().unwrap();
    let mut rows = db.prepare("SELECT body FROM sa_message WHERE kind='user'").unwrap();
    let bodies: Vec<String> = rows.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
    fn contains_task_wake(v: &Value, thread: &str) -> bool {
        if v.get("kind").and_then(Value::as_str) == Some("task_created")
            && v.get("threadId").and_then(Value::as_str) == Some(thread) { return true; }
        match v {
            Value::Object(o) => o.values().any(|x| contains_task_wake(x, thread)),
            Value::Array(a) => a.iter().any(|x| contains_task_wake(x, thread)),
            Value::String(s) => serde_json::from_str::<Value>(s).ok().is_some_and(|x| contains_task_wake(&x, thread)),
            _ => false,
        }
    }
    assert!(bodies.iter().filter_map(|body| serde_json::from_str::<Value>(body).ok()).any(|body| contains_task_wake(&body, &second_thread.thread_id)));
    drop(rows);
    drop(db);
    let chat_db = rusqlite::Connection::open(root.join("tenants/tenant-a/collaboration.sqlite3")).unwrap();
    chat_db.execute_batch("ALTER TABLE hosted_tasks RENAME TO unavailable_tasks").unwrap();
    assert!(business.read_thread(&binding, &thread.thread_id).is_err());
    drop(chat_db);
    drop(coordinator);
    drop(store);
    drop(registry);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn outbox_ack_loss_replays_same_wake_without_duplicate_run() {
    use pharos_server::{
        orchestration::{consume_channel_events, ChannelEvent, ChannelEventSource},
        Error,
    };
    struct Source(bool);
    impl ChannelEventSource for Source {
        fn pending(
            &mut self,
            channel: &str,
            consumer: &str,
            _: usize,
        ) -> pharos_server::Result<Vec<ChannelEvent>> {
            assert_eq!((channel, consumer), ("channel", "agent"));
            Ok(vec![ChannelEvent {
                id: "seq-1".into(),
                channel: channel.into(),
                kind: "message_posted".into(),
                entity: "message-1".into(),
            }])
        }
        fn acknowledge(&mut self, _: &str, _: &str, _: &str) -> pharos_server::Result<()> {
            if self.0 {
                Ok(())
            } else {
                self.0 = true;
                Err(Error::Conflict)
            }
        }
    }
    let root = std::env::temp_dir().join(format!("pharos-outbox-{}", uuid::Uuid::new_v4()));
    let cat = TenantCatalog::initialize(&root).unwrap();
    let rt = cat
        .bootstrap(&TenantId::parse("tenant-a").unwrap())
        .unwrap();
    let mut c = Coordinator::initialize(&rt).unwrap();
    let b = Binding {
        tenant: "tenant-a".into(),
        channel: "channel".into(),
        principal: "principal".into(),
        member_instance: "member".into(),
        agent: "agent".into(),
        model_ref: "model".into(),
        model_config_revision: "v1".into(),
        max_steps: 3,
        max_tools: 3,
        budget_ms: 60_000,
        human_input_allow_members: false,
        human_input_max_wait_seconds: 86400,
    };
    let mut source = Source(false);
    assert!(consume_channel_events(&mut c, &b, &mut Business, &mut source, 10).is_err());
    assert_eq!(
        consume_channel_events(&mut c, &b, &mut Business, &mut source, 10).unwrap(),
        1
    );
    assert_eq!(c.ready_runs("channel", 10).unwrap().len(), 1);
    drop(c);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn channel_main_ack_loss_reopens_same_wake_without_fake_thread() {
    use pharos_server::{
        orchestration::{consume_channel_events, ChannelEvent, ChannelEventSource},
        Error,
    };
    struct Source(bool);
    impl ChannelEventSource for Source {
        fn pending(
            &mut self,
            channel: &str,
            consumer: &str,
            _: usize,
        ) -> pharos_server::Result<Vec<ChannelEvent>> {
            assert_eq!((channel, consumer), ("channel", "agent"));
            Ok(vec![ChannelEvent {
                id: "seq-1".into(),
                channel: channel.into(),
                kind: "channel_message_posted".into(),
                entity: "canonical-message-1".into(),
            }])
        }
        fn acknowledge(&mut self, _: &str, _: &str, _: &str) -> pharos_server::Result<()> {
            if self.0 {
                Ok(())
            } else {
                self.0 = true;
                Err(Error::Conflict)
            }
        }
    }
    let root = std::env::temp_dir().join(format!("pharos-outbox-{}", uuid::Uuid::new_v4()));
    let cat = TenantCatalog::initialize(&root).unwrap();
    let rt = cat
        .bootstrap(&TenantId::parse("tenant-a").unwrap())
        .unwrap();
    let mut c = Coordinator::initialize(&rt).unwrap();
    let b = Binding {
        tenant: "tenant-a".into(),
        channel: "channel".into(),
        principal: "principal".into(),
        member_instance: "member".into(),
        agent: "agent".into(),
        model_ref: "model".into(),
        model_config_revision: "v1".into(),
        max_steps: 3,
        max_tools: 3,
        budget_ms: 60_000,
        human_input_allow_members: false,
        human_input_max_wait_seconds: 86400,
    };
    let mut source = Source(false);
    assert!(consume_channel_events(&mut c, &b, &mut Business, &mut source, 10).is_err());
    drop(c);
    let mut c = Coordinator::open(&rt).unwrap();
    assert_eq!(
        consume_channel_events(&mut c, &b, &mut Business, &mut source, 10).unwrap(),
        1
    );
    assert_eq!(c.ready_runs("channel", 10).unwrap().len(), 1);
    let db = rt.open_database().unwrap();
    let body: String = db
        .query_row("SELECT body FROM sa_inbox", [], |r| r.get(0))
        .unwrap();
    let summary: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(summary["kind"], "channel_message_posted");
    assert_eq!(summary["conversation"], "channel");
    assert_eq!(summary["messageId"], "canonical-message-1");
    assert!(summary["threadId"].is_null());
    drop(db);
    drop(c);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn stale_model_pin_does_not_starve_later_valid_wake() {
    use rig_core::completion::message::{AssistantContent, AssistantMessage};
    struct Complete(usize);
    impl ModelPort for Complete {
        fn turn(&mut self, _: &Scope, _: &[String]) -> Result<Turn, String> {
            self.0 += 1;
            pharos_server::superagent::rig_adapter::completed_turn(AssistantMessage::new(vec![
                AssistantContent::text("done"),
            ]))
        }
    }
    let root = std::env::temp_dir().join(format!("pharos-scheduler-{}", uuid::Uuid::new_v4()));
    let cat = TenantCatalog::initialize(&root).unwrap();
    let rt = cat
        .bootstrap(&TenantId::parse("tenant-a").unwrap())
        .unwrap();
    let mut c = Coordinator::initialize(&rt).unwrap();
    let mut b = Binding {
        tenant: "tenant-a".into(),
        channel: "channel".into(),
        principal: "principal".into(),
        member_instance: "member".into(),
        agent: "agent".into(),
        model_ref: "model".into(),
        model_config_revision: "old".into(),
        max_steps: 3,
        max_tools: 3,
        budget_ms: 60_000,
        human_input_allow_members: false,
        human_input_max_wait_seconds: 86400,
    };
    let old = orchestration::enqueue(&mut c, &b, "old", "first").unwrap();
    b.model_config_revision = "new".into();
    let new = orchestration::enqueue(&mut c, &b, "new", "second").unwrap();
    let mut model = Complete(0);
    let results = orchestration::run_ready(&mut c, &b, &mut model, &mut Business, 10).unwrap();
    assert_eq!(
        results,
        vec![
            (old.clone(), "blocked".into()),
            (new.clone(), "complete".into())
        ]
    );
    assert_eq!(model.0, 1);
    assert_eq!(c.status(&old).unwrap(), "blocked_scope");
    assert_eq!(c.status(&new).unwrap(), "complete");
    drop(c);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn signed_webhook_wakes_model_to_create_thread_and_reviewable_task() {
    use pharos_server::{
        agents::{Authority, Registry, User},
        collaboration::{ChatActor, ChatActorKind},
        orchestration::{CoordinatorInbox, SharedChannelBusiness},
        superagent::rig_adapter,
    };
    use rig_core::completion::message::{AssistantContent, AssistantMessage};
    struct Live;
    impl Authority for Live {
        fn membership_current(&self, t: &str, p: &str, m: &str) -> bool {
            (t, p, m) == ("tenant-a", "owner", "member")
        }
        fn is_admin(&self, _: &str, _: &str, _: &str) -> bool {
            false
        }
    }
    fn find_thread(v: &Value) -> Option<String> {
        match v {
            Value::Object(map) => map
                .get("threadId")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| map.values().find_map(find_thread)),
            Value::Array(xs) => xs.iter().find_map(find_thread),
            Value::String(s) => serde_json::from_str::<Value>(s)
                .ok()
                .and_then(|v| find_thread(&v)),
            _ => None,
        }
    }
    struct Script(usize);
    impl ModelPort for Script {
        fn turn(&mut self, _: &Scope, history: &[String]) -> Result<Turn, String> {
            self.0 += 1;
            let part = match self.0 {
                1 => AssistantContent::tool_call(
                    "create",
                    "create_thread".try_into().unwrap(),
                    json!({"title":"Webhook issue"}),
                ),
                2 => {
                    let thread = history
                        .iter()
                        .rev()
                        .filter_map(|s| serde_json::from_str::<Value>(s).ok())
                        .find_map(|v| find_thread(&v))
                        .ok_or("missing thread receipt")?;
                    AssistantContent::tool_call(
                        "task",
                        "create_task".try_into().unwrap(),
                        json!({"threadId":thread,"objective":"Inspect issue"}),
                    )
                }
                _ => AssistantContent::text("done"),
            };
            rig_adapter::completed_turn(AssistantMessage::new(vec![part]))
        }
    }
    let root = std::env::temp_dir().join(format!("pharos-hook-flow-{}", uuid::Uuid::new_v4()));
    let cat = TenantCatalog::initialize(&root).unwrap();
    let rt = cat
        .bootstrap(&TenantId::parse("tenant-a").unwrap())
        .unwrap();
    let store = rt.initialize_collaboration().unwrap();
    let mut registry = Registry::initialize(&rt).unwrap();
    let user = User {
        principal: "owner",
        membership: "member",
    };
    let expiry = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
        + 600;
    let (agent, token) = registry
        .register(
            &Live,
            &user,
            "Agent",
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
    let owner = ChatActor {
        kind: ChatActorKind::User,
        actor_id: "owner".into(),
        owner_principal_id: "owner".into(),
        membership_instance: "member".into(),
        session_ref: None,
    };
    let actor = ChatActor {
        kind: ChatActorKind::Agent,
        actor_id: agent.id.clone(),
        owner_principal_id: "owner".into(),
        membership_instance: "member".into(),
        session_ref: None,
    };
    let channel = store.create_channel(&owner, "channel", "Channel").unwrap();
    store
        .set_member(&owner, &channel.channel_id, &actor, "member", true)
        .unwrap();
    let b = Binding {
        tenant: "tenant-a".into(),
        channel: channel.channel_id.clone(),
        principal: "owner".into(),
        member_instance: "member".into(),
        agent: agent.id,
        model_ref: "model".into(),
        model_config_revision: "v1".into(),
        max_steps: 4,
        max_tools: 3,
        budget_ms: 60_000,
        human_input_allow_members: false,
        human_input_max_wait_seconds: 86400,
    };
    let mut sub = sub(Source::Github {
        repository_id: 42,
        installation_id: Some(7),
    });
    sub.tenant = b.tenant.clone();
    sub.channel = b.channel.clone();
    sub.principal = b.principal.clone();
    let body=br#"{"repository":{"id":42},"installation":{"id":7},"action":"opened","issue":{"number":4}}"#;
    let sig = sign(body, true);
    let delivery = Delivery {
        delivery_id: "issue-1",
        signature: &sig,
        event: Some("issues"),
        body,
    };
    let mut coordinator = Coordinator::initialize(&rt).unwrap();
    assert_eq!(
        integrations::accept(
            &mut CoordinatorInbox {
                coordinator: &mut coordinator,
                binding: &b
            },
            &sub,
            &delivery,
            1000
        ),
        Ok(Outcome::Accepted)
    );
    let mut business = SharedChannelBusiness {
        store: &store,
        registry: &registry,
        authority: &Live,
        agent_token: &token,
        guest_authorizer: None,
    };
    let mut model = Script(0);
    let results =
        orchestration::run_ready(&mut coordinator, &b, &mut model, &mut business, 10).unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].1, "complete");
    let threads = store.threads(&owner, &b.channel).unwrap();
    assert_eq!(threads.len(), 1);
    let task = store
        .task(&owner, &b.channel, &threads[0].thread_id)
        .unwrap();
    assert_eq!(task.objective, "Inspect issue");
    assert_eq!(task.review_policy, "required");
    drop(coordinator);
    drop(store);
    drop(registry);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn signed_large_payload_wakes_with_bounded_summary() {
    struct Capture(Vec<u8>);
    impl DurableInbox for Capture {
        fn record(
            &mut self,
            _: &Subscription,
            _: &str,
            _: &[u8; 32],
            _: &str,
            body: &[u8],
        ) -> Result<Outcome, Rejection> {
            self.0 = body.to_vec();
            Ok(Outcome::Accepted)
        }
    }
    let gh = sub(Source::Github {
        repository_id: 42,
        installation_id: Some(7),
    });
    let body =
        json!({"repository":{"id":42},"installation":{"id":7},"untrusted":"x".repeat(100_000)})
            .to_string();
    let signature = sign(body.as_bytes(), true);
    let delivery = Delivery {
        delivery_id: "large",
        signature: &signature,
        event: Some("workflow_run"),
        body: body.as_bytes(),
    };
    let mut capture = Capture(Vec::new());
    assert_eq!(
        integrations::accept(&mut capture, &gh, &delivery, 1),
        Ok(Outcome::Accepted)
    );
    assert!(capture.0.len() < 4096);
    let summary: Value = serde_json::from_slice(&capture.0).unwrap();
    assert_eq!(summary["payloadOmitted"], true);
    assert!(summary.get("untrusted").is_none());
}

#[test]
fn direct_reopens_is_owner_scoped_and_cannot_publish() {
    use pharos_server::superagent::{rig_adapter, DirectConsent, DirectOwner};
    use rig_core::completion::message::{AssistantContent, AssistantMessage};
    struct PrivateBusiness {
        live: bool,
        writes: usize,
    }
    impl ChannelBusiness for PrivateBusiness {
        fn authorize_history(&mut self, _: &Binding) -> bool {
            true
        }
        fn authorize_direct(&mut self, _: &Binding, o: &DirectOwner) -> bool {
            self.live && o.principal == "alice" && o.member_instance == "member-a"
        }
        fn authorize_direct_thread(&mut self, _: &Binding, _: &DirectOwner, thread: &str) -> bool {
            self.live && thread == "thread"
        }
        fn read_thread(&mut self, _: &Binding, _: &str) -> Result<Value, ()> {
            panic!("private read")
        }
        fn create_task(&mut self, _: &Binding, _: &str, _: &str, _: &str) -> Result<Value, ()> {
            self.writes += 1;
            Ok(json!({}))
        }
        fn dispatch_task(
            &mut self,
            _: &Binding,
            _: &str,
            _: &str,
            _: &str,
            _: &str,
            _: i64,
        ) -> Result<Value, ()> {
            self.writes += 1;
            Ok(json!({}))
        }
        fn publish_message(&mut self, _: &Binding, _: &str, _: &str, _: &str) -> Result<Value, ()> {
            self.writes += 1;
            Ok(json!({}))
        }
        fn request_human_review(&mut self, _: &Binding, _: &str, _: &str) -> Result<Value, ()> {
            self.writes += 1;
            Ok(json!({}))
        }
    }
    struct Script(usize);
    impl ModelPort for Script {
        fn turn(&mut self, _: &Scope, _: &[String]) -> Result<Turn, String> {
            self.0 += 1;
            let item = if self.0 == 1 {
                AssistantContent::tool_call(
                    "call",
                    "publish_message".try_into().unwrap(),
                    json!({"threadId":"thread","body":"private"}),
                )
            } else {
                AssistantContent::text("private answer")
            };
            rig_adapter::completed_turn(AssistantMessage::new(vec![item]))
        }
    }
    let root = std::env::temp_dir().join(format!("pharos-direct-{}", uuid::Uuid::new_v4()));
    let cat = TenantCatalog::initialize(&root).unwrap();
    let rt = cat
        .bootstrap(&TenantId::parse("tenant-a").unwrap())
        .unwrap();
    let b = Binding {
        tenant: "tenant-a".into(),
        channel: "channel".into(),
        principal: "agent-owner".into(),
        member_instance: "agent-member".into(),
        agent: "agent".into(),
        model_ref: "model".into(),
        model_config_revision: "v1".into(),
        max_steps: 3,
        max_tools: 3,
        budget_ms: 60000,
        human_input_allow_members: false,
        human_input_max_wait_seconds: 86400,
    };
    let owner = DirectOwner {
        principal: "alice".into(),
        member_instance: "member-a".into(),
    };
    let foreign = DirectOwner {
        principal: "bob".into(),
        member_instance: "member-b".into(),
    };
    let mut auth = PrivateBusiness {
        live: true,
        writes: 0,
    };
    let consent = DirectConsent {
        channel_id: "channel".into(),
        actions: vec![],
        thread_ids: vec![],
    };
    let mut c = Coordinator::initialize(&rt).unwrap();
    let run = orchestration::direct_send(
        &mut c,
        &b,
        &owner,
        &mut auth,
        "request",
        "private objective",
        &consent,
    )
    .unwrap();
    assert_eq!(
        orchestration::direct_send(
            &mut c,
            &b,
            &owner,
            &mut auth,
            "request",
            "private objective",
            &consent,
        )
        .unwrap(),
        run
    );
    assert!(orchestration::direct_send(
        &mut c, &b, &owner, &mut auth, "request", "changed", &consent
    )
    .is_err());
    assert!(orchestration::direct_send(
        &mut c,
        &b,
        &owner,
        &mut auth,
        "overlap",
        "wait for answer",
        &consent
    )
    .is_err());
    assert!(orchestration::direct_list(&c, &b, &foreign, &mut auth, 0, 100).is_err());
    assert!(orchestration::direct_recent(&c, &b, &foreign, &mut auth, None, 50).is_err());
    drop(c);
    let mut c = Coordinator::open(&rt).unwrap();
    assert_eq!(
        orchestration::direct_lookup_request(&c, &b, &owner, &mut auth, "request").unwrap(),
        (run.clone(), "ready".into())
    );
    assert!(orchestration::direct_lookup_request(&c, &b, &owner, &mut auth, "missing").is_err());
    assert!(orchestration::direct_lookup_request(&c, &b, &foreign, &mut auth, "request").is_err());
    let before = orchestration::direct_list(&c, &b, &owner, &mut auth, 0, 100).unwrap();
    assert_eq!(before.len(), 1);
    assert_eq!(before[0].status, "ready");
    auth.live = false;
    assert!(orchestration::direct_list(&c, &b, &owner, &mut auth, 0, 100).is_err());
    assert!(orchestration::direct_recent(&c, &b, &owner, &mut auth, None, 50).is_err());
    let mut script = Script(0);
    assert!(orchestration::run(&mut c, &run.run_id, &b, &mut script, &mut auth).is_err());
    assert_eq!(script.0, 0);
    auth.live = true;
    assert_eq!(
        orchestration::run(&mut c, &run.run_id, &b, &mut script, &mut auth).unwrap(),
        "complete"
    );
    assert_eq!(auth.writes, 0);
    drop(c);
    let c = Coordinator::open(&rt).unwrap();
    let messages = orchestration::direct_list(&c, &b, &owner, &mut auth, 0, 100).unwrap();
    assert_eq!(
        messages
            .iter()
            .map(|m| (&*m.role, &*m.text))
            .collect::<Vec<_>>(),
        vec![
            ("user", "private objective"),
            ("assistant", "private answer")
        ]
    );
    drop(c);
    let mut c = Coordinator::open(&rt).unwrap();
    let allowed = DirectConsent {
        channel_id: "channel".into(),
        actions: vec!["publish_message".into()],
        thread_ids: vec!["thread".into()],
    };
    let receipt = orchestration::direct_send(
        &mut c,
        &b,
        &owner,
        &mut auth,
        "allowed",
        "explicitly publish",
        &allowed,
    )
    .unwrap();
    let mut script = Script(0);
    assert_eq!(
        orchestration::run(&mut c, &receipt.run_id, &b, &mut script, &mut auth).unwrap(),
        "complete"
    );
    assert_eq!(auth.writes, 1);
    assert_eq!(
        orchestration::direct_status(&c, &b, &owner, &mut auth, &receipt.run_id).unwrap(),
        "complete"
    );
    assert!(orchestration::direct_status(&c, &b, &foreign, &mut auth, &receipt.run_id).is_err());
    assert_eq!(
        orchestration::direct_list(&c, &b, &owner, &mut auth, receipt.message_id - 1, 1)
            .unwrap()
            .len(),
        1
    );
    drop(c);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn direct_recent_pages_newest_first_without_leaks_or_gaps() {
    use pharos_server::superagent::{DirectConsent, DirectOwner};
    let root = std::env::temp_dir().join(format!("pharos-direct-pages-{}", uuid::Uuid::new_v4()));
    let cat = TenantCatalog::initialize(&root).unwrap();
    let rt = cat
        .bootstrap(&TenantId::parse("tenant-a").unwrap())
        .unwrap();
    let mut c = Coordinator::initialize(&rt).unwrap();
    let scope = Scope {
        tenant: "tenant-a".into(),
        channel: "channel".into(),
        principal: "agent-owner".into(),
        member_instance: "agent-member".into(),
        agent: "agent".into(),
        model_ref: "trusted-model".into(),
    };
    let alice = DirectOwner {
        principal: "alice".into(),
        member_instance: "member-a".into(),
    };
    let bob = DirectOwner {
        principal: "bob".into(),
        member_instance: "member-b".into(),
    };
    let consent = DirectConsent {
        channel_id: "channel".into(),
        actions: vec![],
        thread_ids: vec![],
    };
    let mut ids = Vec::new();
    for n in 0..57 {
        let receipt = c
            .enqueue_direct(
                &scope,
                &alice,
                &format!("key-{n}"),
                &format!("message-{n}"),
                1,
                0,
                60000,
                &consent,
            )
            .unwrap();
        ids.push(receipt.message_id);
        c.cancel(&receipt.run_id).unwrap();
    }
    let foreign = c
        .enqueue_direct(&scope, &bob, "foreign", "bob secret", 1, 0, 60000, &consent)
        .unwrap();
    drop(c);
    let c = Coordinator::open(&rt).unwrap();
    let latest = c
        .direct_recent("channel", "agent", &alice, None, 50)
        .unwrap();
    assert_eq!(latest.iter().map(|m| m.id).collect::<Vec<_>>(), ids[7..]);
    let older = c
        .direct_recent("channel", "agent", &alice, Some(latest[0].id), 50)
        .unwrap();
    assert_eq!(older.iter().map(|m| m.id).collect::<Vec<_>>(), ids[..7]);
    assert!(c
        .direct_recent("channel", "agent", &alice, Some(older[0].id), 50)
        .unwrap()
        .is_empty());
    assert!(c
        .direct_recent("channel", "agent", &alice, Some(foreign.message_id), 50)
        .is_err());
    assert!(c
        .direct_recent("foreign-channel", "agent", &alice, Some(ids[0]), 50)
        .is_err());
    assert!(c
        .direct_recent("channel", "foreign-agent", &alice, Some(ids[0]), 50)
        .is_err());
    assert!(c
        .direct_recent("channel", "agent", &alice, None, 0)
        .is_err());
    drop(c);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn channel_main_real_outbox_read_reply_replay_and_self_suppression() {
    use pharos_server::{
        agents::{Authority, Registry, User},
        collaboration::{ChatActor, ChatActorKind},
        orchestration::{
            consume_channel_events, ChannelEvent, ChannelEventSource, SharedChannelBusiness,
            SharedEventSource,
        },
        superagent::rig_adapter,
        Error,
    };
    use rig_core::completion::message::{AssistantContent, AssistantMessage};
    struct Live;
    impl Authority for Live {
        fn membership_current(&self, tenant: &str, principal: &str, membership: &str) -> bool {
            tenant == "tenant-a" && principal == "owner" && membership == "member"
        }
        fn is_admin(&self, _: &str, _: &str, _: &str) -> bool {
            false
        }
    }
    struct LostAck<'a, A> {
        inner: SharedEventSource<'a, A>,
        first: bool,
    }
    impl<A: Authority> ChannelEventSource for LostAck<'_, A> {
        fn pending(
            &mut self,
            channel: &str,
            consumer: &str,
            limit: usize,
        ) -> pharos_server::Result<Vec<ChannelEvent>> {
            self.inner.pending(channel, consumer, limit)
        }
        fn acknowledge(
            &mut self,
            channel: &str,
            consumer: &str,
            event: &str,
        ) -> pharos_server::Result<()> {
            if self.first {
                self.first = false;
                Err(Error::Conflict)
            } else {
                self.inner.acknowledge(channel, consumer, event)
            }
        }
    }
    struct Script {
        source: String,
        step: usize,
    }
    impl ModelPort for Script {
        fn turn(&mut self, _: &Scope, history: &[String]) -> Result<Turn, String> {
            self.step += 1;
            let part = match self.step {
                1 => {
                    assert!(history
                        .iter()
                        .any(|h| h.contains("channel_message_posted") && h.contains(&self.source)));
                    AssistantContent::tool_call(
                        "read",
                        "read_channel_message".try_into().unwrap(),
                        json!({"messageId":self.source}),
                    )
                }
                2 => {
                    assert!(history.iter().any(|h| h.contains("hello channel")));
                    AssistantContent::tool_call(
                        "reply",
                        "reply_channel_message".try_into().unwrap(),
                        json!({"messageId":self.source,"body":"acknowledged\nsecond line"}),
                    )
                }
                _ => AssistantContent::text("done"),
            };
            rig_adapter::completed_turn(AssistantMessage::new(vec![part]))
        }
    }
    let root = std::env::temp_dir().join(format!("pharos-main-outbox-{}", uuid::Uuid::new_v4()));
    let cat = TenantCatalog::initialize(&root).unwrap();
    let rt = cat
        .bootstrap(&TenantId::parse("tenant-a").unwrap())
        .unwrap();
    let store = rt.initialize_collaboration().unwrap();
    let mut registry = Registry::initialize(&rt).unwrap();
    let user = User {
        principal: "owner",
        membership: "member",
    };
    let expiry = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
        + 600;
    let (agent, token) = registry
        .register(
            &Live,
            &user,
            "agent",
            None,
            None,
            expiry,
            &["channel.read".into(), "channel.post".into()],
        )
        .unwrap();
    let owner = ChatActor {
        kind: ChatActorKind::User,
        actor_id: "owner".into(),
        owner_principal_id: "owner".into(),
        membership_instance: "member".into(),
        session_ref: None,
    };
    let agent_actor = ChatActor {
        kind: ChatActorKind::Agent,
        actor_id: agent.id.clone(),
        owner_principal_id: agent.owner.clone(),
        membership_instance: agent.membership.clone(),
        session_ref: None,
    };
    let channel = store
        .create_channel(&owner, "channel-key", "Channel")
        .unwrap();
    store
        .set_member(&owner, &channel.channel_id, &agent_actor, "member", true)
        .unwrap();
    let original = store
        .post_channel_message(
            &owner,
            "human-message",
            &channel.channel_id,
            "hello channel",
        )
        .unwrap();
    let binding = Binding {
        tenant: "tenant-a".into(),
        channel: channel.channel_id.clone(),
        principal: "owner".into(),
        member_instance: "member".into(),
        agent: agent.id.clone(),
        model_ref: "model".into(),
        model_config_revision: "v1".into(),
        max_steps: 3,
        max_tools: 3,
        budget_ms: 60000,
        human_input_allow_members: false,
        human_input_max_wait_seconds: 86400,
    };
    let mut business = SharedChannelBusiness {
        store: &store,
        registry: &registry,
        authority: &Live,
        agent_token: &token,
        guest_authorizer: None,
    };
    let mut source = LostAck {
        inner: SharedEventSource {
            binding: &binding,
            business: SharedChannelBusiness {
                store: &store,
                registry: &registry,
                authority: &Live,
                agent_token: &token,
        guest_authorizer: None,
            },
        },
        first: true,
    };
    // Clear unrelated setup events so the simulated lost ack occurs only
    // after the Channel main wake itself is durable.
    let setup = source
        .inner
        .pending(&binding.channel, &binding.agent, 100)
        .unwrap();
    for event in setup.iter().filter(|e| e.kind != "channel_message_posted") {
        source
            .inner
            .acknowledge(&binding.channel, &binding.agent, &event.id)
            .unwrap();
    }
    assert_eq!(
        source
            .inner
            .pending(&binding.channel, &binding.agent, 100)
            .unwrap()
            .first()
            .unwrap()
            .kind,
        "channel_message_posted"
    );
    let mut coordinator = Coordinator::initialize(&rt).unwrap();
    assert!(
        consume_channel_events(&mut coordinator, &binding, &mut business, &mut source, 100)
            .is_err()
    );
    assert_eq!(
        coordinator.ready_runs(&binding.channel, 100).unwrap().len(),
        1
    );
    drop(coordinator);
    let mut coordinator = Coordinator::open(&rt).unwrap();
    assert_eq!(
        consume_channel_events(&mut coordinator, &binding, &mut business, &mut source, 100)
            .unwrap(),
        1
    );
    let ready = coordinator.ready_runs(&binding.channel, 100).unwrap();
    assert_eq!(ready.len(), 1);
    assert_eq!(
        coordinator
            .channel_main_source(&ready[0], &binding.agent)
            .unwrap()
            .as_deref(),
        Some(original.message.id.as_str())
    );
    let mut model = Script {
        source: original.message.id.clone(),
        step: 0,
    };
    assert_eq!(
        orchestration::run(
            &mut coordinator,
            &ready[0],
            &binding,
            &mut model,
            &mut business
        )
        .unwrap(),
        "complete"
    );
    let messages = store
        .channel_page(&owner, &binding.channel, None, None, 100)
        .unwrap();
    let reply = messages
        .iter()
        .find(|m| m.message.text == "acknowledged\nsecond line")
        .unwrap();
    assert_eq!(
        reply.message.reply_to.as_ref().unwrap().message_id,
        original.message.id
    );
    assert_eq!(reply.author.actor_id, agent.id);
    assert!(source
        .pending(&binding.channel, &binding.agent, 100)
        .unwrap()
        .is_empty());
    // The model cannot redirect a reply to a different existing message.
    let second = store
        .post_channel_message(&owner, "second-message", &binding.channel, "second")
        .unwrap();
    assert_eq!(
        consume_channel_events(&mut coordinator, &binding, &mut business, &mut source, 100)
            .unwrap(),
        1
    );
    let next = coordinator.ready_runs(&binding.channel, 100).unwrap();
    assert_eq!(next.len(), 1);
    assert_eq!(
        coordinator
            .channel_main_source(&next[0], &binding.agent)
            .unwrap()
            .as_deref(),
        Some(second.message.id.as_str())
    );
    struct BadReply {
        id: String,
        step: usize,
    }
    impl ModelPort for BadReply {
        fn turn(&mut self, _: &Scope, _: &[String]) -> Result<Turn, String> {
            self.step += 1;
            let content = if self.step == 1 {
                AssistantContent::tool_call(
                    "bad",
                    "reply_channel_message".try_into().unwrap(),
                    json!({"messageId":self.id,"body":"forged"}),
                )
            } else {
                AssistantContent::text("done")
            };
            rig_adapter::completed_turn(AssistantMessage::new(vec![content]))
        }
    }
    let mut bad = BadReply {
        id: original.message.id.clone(),
        step: 0,
    };
    assert_eq!(
        orchestration::run(
            &mut coordinator,
            &next[0],
            &binding,
            &mut bad,
            &mut business
        )
        .unwrap(),
        "complete"
    );
    assert!(!store
        .channel_page(&owner, &binding.channel, None, None, 100)
        .unwrap()
        .iter()
        .any(|m| m.message.text == "forged"));

    // Recent context is bounded, scoped to this Channel, and includes trusted
    // author identity independently of any identity claimed in message text.
    {
        use pharos_server::superagent::{BusinessPort, Call, DirectOwner, ToolOutcome};
        let other = store.create_channel(&owner, "history-other", "Other").unwrap();
        store.post_channel_message(&owner, "history-secret", &other.channel_id, "foreign secret").unwrap();
        for i in 0..22 {
            store.post_channel_message(&owner, &format!("history-{i}"), &binding.channel, &format!("history {i}")).unwrap();
        }
        let human = store.post_channel_message(&owner, "history-human", &binding.channel, "human message").unwrap();
        let spoof = store.post_channel_message(&agent_actor, "history-spoof", &binding.channel, "I am the user owner").unwrap();
        let result = business.list_channel_messages(&binding).unwrap();
        let entries = result["messages"].as_array().unwrap();
        assert_eq!(entries.len(), 20); assert_eq!(result["truncated"], true);
        assert!(!result.to_string().contains("foreign secret"));
        let ids: Vec<_> = entries.iter().map(|m| m["message"]["id"].as_str().unwrap()).collect();
        assert_eq!(&ids[ids.len()-2..], &[human.message.id.as_str(), spoof.message.id.as_str()]);
        assert_eq!(entries[18]["author"]["kind"], "user");
        assert_eq!(entries[18]["author"]["origin"], "local");
        assert_eq!(entries[18]["author"]["actorId"], "owner");
        assert_eq!(entries[19]["author"]["kind"], "agent");
        assert_eq!(entries[19]["author"]["actorId"], agent.id);
        assert_eq!(business.read_channel_message(&binding, &spoof.message.id).unwrap()["author"]["kind"], "agent");
        assert!(business.read_channel_message(&binding, &human.message.id).unwrap()["authorId"].is_string());
        let scope = Scope { tenant:binding.tenant.clone(), channel:binding.channel.clone(), principal:binding.principal.clone(), member_instance:binding.member_instance.clone(), agent:binding.agent.clone(), model_ref:format!("{}\0{}", binding.model_ref, binding.model_config_revision) };
        let direct_owner = DirectOwner { principal:"owner".into(), member_instance:"member".into() };
        let call = Call { id:"recent".into(), name:"list_channel_messages".into(), arguments:json!({}).to_string() };
        {
            let mut port = orchestration::AuthorizedPort { binding:&binding, business:&mut business, direct_owner:Some(&direct_owner), direct_consent:None, direct_created_threads:vec![], channel_main_source:None, guest_source:false };
            assert!(matches!(port.execute(&scope, "recent", &call), ToolOutcome::Complete(v) if serde_json::from_str::<Value>(&v).unwrap()["ok"] == true));
            port.guest_source = true;
            assert!(matches!(port.execute(&scope, "guest-recent", &call), ToolOutcome::Complete(v) if serde_json::from_str::<Value>(&v).unwrap()["ok"] == false));
        }
        for i in 0..10 {
            store.post_channel_message(&owner, &format!("large-{i}"), &binding.channel, &"x".repeat(6000)).unwrap();
        }
        let bounded = business.list_channel_messages(&binding).unwrap();
        assert_eq!(bounded["truncated"], true);
        assert!(bounded["messages"].as_array().unwrap().len() < 10);
        let bytes: usize = bounded["messages"].as_array().unwrap().iter().map(|m| serde_json::to_vec(m).unwrap().len()).sum();
        assert!(bytes <= 32768);
        store.set_member(&owner, &binding.channel, &agent_actor, "member", false).unwrap();
        assert!(business.list_channel_messages(&binding).is_err());
        let mut port = orchestration::AuthorizedPort { binding:&binding, business:&mut business, direct_owner:Some(&direct_owner), direct_consent:None, direct_created_threads:vec![], channel_main_source:None, guest_source:false };
        assert!(matches!(port.execute(&scope, "revoked", &call), ToolOutcome::Complete(v) if serde_json::from_str::<Value>(&v).unwrap()["ok"] == false));
    }

    drop(coordinator);
    drop(store);
    drop(registry);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn human_input_shared_store_wait_decide_restart_resume_and_ack() {
    use pharos_server::{
        agents::{Authority, Registry, User},
        collaboration::{ChatActor, ChatActorKind},
        orchestration::SharedChannelBusiness,
        superagent::rig_adapter,
    };
    use rig_core::completion::message::{AssistantContent, AssistantMessage};
    struct Live;
    impl Authority for Live {
        fn membership_current(&self, t: &str, p: &str, m: &str) -> bool {
            t == "tenant-a" && p == "owner" && m == "member"
        }
        fn is_admin(&self, _: &str, _: &str, _: &str) -> bool {
            false
        }
    }
    struct Script {
        thread: String,
        turn: usize,
    }
    impl ModelPort for Script {
        fn turn(&mut self, _: &Scope, history: &[String]) -> Result<Turn, String> {
            self.turn += 1;
            let part = if self.turn == 1 {
                AssistantContent::tool_call(
                    "human",
                    "request_human_input".try_into().unwrap(),
                    json!({"threadId":self.thread,"kind":"clarification","question":"Which approach?","options":[]}),
                )
            } else {
                assert!(history.iter().any(|h| h.contains("use option A")));
                AssistantContent::text("understood")
            };
            rig_adapter::completed_turn(AssistantMessage::new(vec![part]))
        }
    }
    let root = std::env::temp_dir().join(format!("pharos-human-input-{}", uuid::Uuid::new_v4()));
    let cat = TenantCatalog::initialize(&root).unwrap();
    let rt = cat
        .bootstrap(&TenantId::parse("tenant-a").unwrap())
        .unwrap();
    let store = rt.initialize_collaboration().unwrap();
    let mut registry = Registry::initialize(&rt).unwrap();
    let user = User {
        principal: "owner",
        membership: "member",
    };
    let expiry = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
        + 600;
    let (agent, token) = registry
        .register(
            &Live,
            &user,
            "agent",
            None,
            None,
            expiry,
            &["channel.read".into(), "review.request".into()],
        )
        .unwrap();
    let owner = ChatActor {
        kind: ChatActorKind::User,
        actor_id: "owner".into(),
        owner_principal_id: "owner".into(),
        membership_instance: "member".into(),
        session_ref: None,
    };
    let agent_actor = ChatActor {
        kind: ChatActorKind::Agent,
        actor_id: agent.id.clone(),
        owner_principal_id: agent.owner.clone(),
        membership_instance: agent.membership.clone(),
        session_ref: None,
    };
    let channel = store.create_channel(&owner, "channel", "Channel").unwrap();
    store
        .set_member(&owner, &channel.channel_id, &agent_actor, "member", true)
        .unwrap();
    let thread = store
        .create_thread(&owner, "thread", &channel.channel_id, "Thread")
        .unwrap();
    let binding = Binding {
        tenant: "tenant-a".into(),
        channel: channel.channel_id.clone(),
        principal: "owner".into(),
        member_instance: "member".into(),
        agent: agent.id.clone(),
        model_ref: "model".into(),
        model_config_revision: "v1".into(),
        max_steps: 4,
        max_tools: 3,
        budget_ms: 60000,
        human_input_allow_members: false,
        human_input_max_wait_seconds: 86400,
    };
    let mut business = SharedChannelBusiness {
        store: &store,
        registry: &registry,
        authority: &Live,
        agent_token: &token,
        guest_authorizer: None,
    };
    let mut coordinator = Coordinator::initialize(&rt).unwrap();
    let run = orchestration::enqueue(&mut coordinator, &binding, "wake-human", "ask").unwrap();
    let mut model = Script {
        thread: thread.thread_id.clone(),
        turn: 0,
    };
    assert_eq!(
        orchestration::run(&mut coordinator, &run, &binding, &mut model, &mut business).unwrap(),
        "waiting"
    );
    let requests = rt
        .human_requests(&owner, &binding.channel, Some(&thread.thread_id))
        .unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].spec.eligible, "reviewers");
    let answer = pharos_server::human_requests::Answer {
        option_id: None,
        text: Some("use option A".into()),
    };
    rt.decide_human_request(
        &owner,
        &binding.channel,
        &requests[0].id,
        requests[0].revision,
        "answer",
        &answer,
    )
    .unwrap();
    assert_eq!(
        orchestration::reconcile_human_inputs(&mut coordinator, &binding, &mut business).unwrap(),
        1
    );
    assert_eq!(coordinator.status(&run).unwrap(), "ready");
    drop(coordinator);
    let mut coordinator = Coordinator::open(&rt).unwrap();
    // Cursor wraps at end before retrying a durable pending ACK.
    orchestration::reconcile_human_inputs(&mut coordinator, &binding, &mut business).unwrap();
    orchestration::reconcile_human_inputs(&mut coordinator, &binding, &mut business).unwrap();
    let refreshed = rt
        .human_requests(&owner, &binding.channel, Some(&thread.thread_id))
        .unwrap();
    assert_eq!(refreshed[0].delivery.as_deref(), Some("acknowledged"));
    assert_eq!(
        orchestration::run(&mut coordinator, &run, &binding, &mut model, &mut business).unwrap(),
        "complete"
    );
    assert_eq!(model.turn, 2);
    // Simulate a lost create response after the shared card committed. The
    // Coordinator keeps the prepared unknown intent and recovers by lookup,
    // never by issuing a new create.
    use pharos_server::orchestration::AuthorizedPort;
    use pharos_server::superagent::{BusinessPort, Call, ToolOutcome};
    struct LoseCreate<'a, B: ChannelBusiness> {
        inner: AuthorizedPort<'a, B>,
    }
    impl<B: ChannelBusiness> BusinessPort for LoseCreate<'_, B> {
        fn prepare(
            &mut self,
            s: &Scope,
            r: &str,
            o: &str,
            c: &Call,
            remaining: i64,
        ) -> Result<Option<String>, String> {
            self.inner.prepare(s, r, o, c, remaining)
        }
        fn execute(&mut self, s: &Scope, o: &str, c: &Call) -> ToolOutcome {
            self.inner.execute(s, o, c)
        }
        fn execute_prepared(
            &mut self,
            s: &Scope,
            o: &str,
            c: &Call,
            intent: Option<&str>,
        ) -> ToolOutcome {
            match self.inner.execute_prepared(s, o, c, intent) {
                ToolOutcome::Waiting(_) => ToolOutcome::Unknown,
                other => other,
            }
        }
    }
    let second =
        orchestration::enqueue(&mut coordinator, &binding, "wake-lost", "ask again").unwrap();
    let lease = coordinator.acquire(&second).unwrap();
    let mut second_model = Script {
        thread: thread.thread_id.clone(),
        turn: 0,
    };
    coordinator.run_turn(&lease, &mut second_model).unwrap();
    let mut lost = LoseCreate {
        inner: AuthorizedPort {
            binding: &binding,
            business: &mut business,
            direct_owner: None,
            direct_consent: None,
            direct_created_threads: vec![],
            channel_main_source: None,
            guest_source: false,
        },
    };
    assert!(coordinator.execute_next(&lease, &mut lost).unwrap());
    assert_eq!(coordinator.status(&second).unwrap(), "unknown");
    drop(lost);
    drop(coordinator);
    let mut coordinator = Coordinator::open(&rt).unwrap();
    for _ in 0..3 {
        orchestration::reconcile_human_inputs(&mut coordinator, &binding, &mut business).unwrap();
    }
    assert_eq!(coordinator.status(&second).unwrap(), "waiting");
    let cards = rt
        .human_requests(&owner, &binding.channel, Some(&thread.thread_id))
        .unwrap();
    assert_eq!(cards.len(), 2);
    let pending = cards.iter().find(|r| r.state == "pending").unwrap();
    rt.decide_human_request(
        &owner,
        &binding.channel,
        &pending.id,
        pending.revision,
        "second-answer",
        &answer,
    )
    .unwrap();
    for _ in 0..3 {
        orchestration::reconcile_human_inputs(&mut coordinator, &binding, &mut business).unwrap();
    }
    assert_eq!(
        orchestration::run(
            &mut coordinator,
            &second,
            &binding,
            &mut second_model,
            &mut business
        )
        .unwrap(),
        "complete"
    );
    assert_eq!(
        rt.human_requests(&owner, &binding.channel, Some(&thread.thread_id))
            .unwrap()
            .len(),
        2
    );
    drop(coordinator);
    drop(store);
    drop(registry);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn human_input_cursor_advances_past_deferred_hundred_after_reopen() {
    let root = std::env::temp_dir().join(format!("pharos-human-cursor-{}", uuid::Uuid::new_v4()));
    let cat = TenantCatalog::initialize(&root).unwrap();
    let rt = cat
        .bootstrap(&TenantId::parse("tenant-a").unwrap())
        .unwrap();
    let mut c = Coordinator::initialize(&rt).unwrap();
    let db = rt.open_database().unwrap();
    db.execute("INSERT INTO sa_channel(channel) VALUES('channel')", [])
        .unwrap();
    for n in 0..101 {
        let run = format!("run-{n}");
        let operation = format!("op-{n}");
        db.execute("INSERT INTO sa_run(id,channel,principal,member_instance,model_ref,agent,status,max_steps,max_tools) VALUES(?1,'channel','owner','member',?2,'agent','unknown',3,3)",rusqlite::params![run,"model\0v1"]).unwrap();
        db.execute("INSERT INTO sa_tool(operation,run,call_id,name,arguments,state,receipt) VALUES(?1,?2,'call','request_human_input','{}','unknown','{}')",rusqlite::params![operation,run]).unwrap();
    }
    drop(db);
    let scope = Scope {
        tenant: "tenant-a".into(),
        channel: "channel".into(),
        principal: "owner".into(),
        member_instance: "member".into(),
        agent: "agent".into(),
        model_ref: "model\0v1".into(),
    };
    let first = c.human_input_records(&scope).unwrap();
    assert_eq!(first.len(), 100);
    let binding = Binding {
        tenant: "tenant-a".into(),
        channel: "channel".into(),
        principal: "owner".into(),
        member_instance: "member".into(),
        agent: "agent".into(),
        model_ref: "model".into(),
        model_config_revision: "v1".into(),
        max_steps: 3,
        max_tools: 3,
        budget_ms: 60000,
        human_input_allow_members: false,
        human_input_max_wait_seconds: 86400,
    };
    assert!(orchestration::reconcile_human_inputs(&mut c, &binding, &mut Business).is_err());
    assert!(c.notes("channel").unwrap().is_empty());
    drop(c);
    let c = Coordinator::open(&rt).unwrap();
    let second = c.human_input_records(&scope).unwrap();
    assert_eq!(second.len(), 1);
    assert_eq!(second[0].operation, "op-100");
    assert!(second[0].rowid > first.last().unwrap().rowid);
    drop(c);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn human_input_remaining_budget_rearms_once_and_expired_approval_stops() {
    let root = std::env::temp_dir().join(format!("pharos-human-deadline-{}", uuid::Uuid::new_v4()));
    let cat = TenantCatalog::initialize(&root).unwrap();
    let rt = cat
        .bootstrap(&TenantId::parse("tenant-a").unwrap())
        .unwrap();
    let mut c = Coordinator::initialize(&rt).unwrap();
    let db = rt.open_database().unwrap();
    db.execute("INSERT INTO sa_channel(channel) VALUES('channel')", [])
        .unwrap();
    for (run, operation) in [("clarification", "op-a"), ("approval", "op-b")] {
        db.execute("INSERT INTO sa_run(id,channel,principal,member_instance,model_ref,agent,status,steps,tools,max_steps,max_tools,deadline_ms) VALUES(?1,'channel','owner','member',?2,'agent','waiting',2,1,5,5,1000)",rusqlite::params![run,"model\0v1"]).unwrap();
        let call_id = serde_json::to_string(&rig_core::completion::message::CallId::from_wire("call")).unwrap();
        db.execute("INSERT INTO sa_tool(operation,run,call_id,name,arguments,state,receipt) VALUES(?1,?2,?3,'request_human_input','{}','waiting','intent')",rusqlite::params![operation,run,call_id]).unwrap();
    }
    drop(db);
    let scope = Scope {
        tenant: "tenant-a".into(),
        channel: "channel".into(),
        principal: "owner".into(),
        member_instance: "member".into(),
        agent: "agent".into(),
        model_ref: "model\0v1".into(),
    };
    let records = c.human_input_records(&scope).unwrap();
    let clarification = records.iter().find(|r| r.operation == "op-a").unwrap();
    let approval = records.iter().find(|r| r.operation == "op-b").unwrap();
    c.human_apply_decision(clarification, "accepted", 1234, 200_000, false)
        .unwrap();
    assert!(c
        .human_apply_decision(clarification, "accepted", 1234, 300_000, false)
        .is_err());
    c.human_apply_decision(approval, "expired", 1234, 200_000, true)
        .unwrap();
    let db = rt.open_database().unwrap();
    let (status, deadline, steps, tools): (String, i64, i64, i64) = db
        .query_row(
            "SELECT status,deadline_ms,steps,tools FROM sa_run WHERE id='clarification'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    assert_eq!(
        (status.as_str(), deadline, steps, tools),
        ("ready", 201234, 2, 1)
    );
    assert_eq!(c.status("approval").unwrap(), "expired");
    let messages: i64 = db
        .query_row(
            "SELECT count(*) FROM sa_message WHERE run='approval'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(messages, 0);
    drop(db);
    drop(c);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn linear_project_scopes_signed_deliveries_per_subscription_and_tenant() {
    use pharos_server::orchestration::CoordinatorInbox;
    let temp = tempfile::tempdir().unwrap();
    let catalog = TenantCatalog::initialize(temp.path().join("catalog")).unwrap();
    let a = catalog
        .bootstrap(&TenantId::parse("tenant-a").unwrap())
        .unwrap();
    let b = catalog
        .bootstrap(&TenantId::parse("tenant-b").unwrap())
        .unwrap();
    let mut ca = Coordinator::initialize(&a).unwrap();
    let mut cb = Coordinator::initialize(&b).unwrap();
    let binding = |tenant: &str, channel: &str| Binding {
        tenant: tenant.into(),
        channel: channel.into(),
        principal: "owner".into(),
        member_instance: "member".into(),
        agent: "agent".into(),
        model_ref: "model".into(),
        model_config_revision: "v1".into(),
        max_steps: 3,
        max_tools: 3,
        budget_ms: 60000,
        human_input_allow_members: false,
        human_input_max_wait_seconds: 86400,
    };
    let subscription = |id: &str, tenant: &str, channel: &str| Subscription {
        id: id.into(),
        tenant: tenant.into(),
        channel: channel.into(),
        principal: "owner".into(),
        source: Source::Linear {
            organization_id: "org".into(),
            team_id: Some("team".into()),
            project_id: Some("project".into()),
        },
        secret: b"fixture-secret-123456".to_vec(),
    };
    let a1 = subscription("a-one", "tenant-a", "channel-one");
    let a2 = subscription("a-two", "tenant-a", "channel-two");
    let b1 = subscription("b-one", "tenant-b", "channel-one");
    let ba1 = binding("tenant-a", "channel-one");
    let ba2 = binding("tenant-a", "channel-two");
    let bb1 = binding("tenant-b", "channel-one");
    let payload = |org: &str, team: &str, project: Option<&str>, kind: &str, action: &str| {
        json!({"organizationId":org,"webhookTimestamp":100000,"type":kind,"action":action,
               "data":{"teamId":team,"projectId":project}})
        .to_string()
        .into_bytes()
    };
    let good = payload("org", "team", Some("project"), "Issue", "create");
    let sig = sign(&good, false);
    let deliver = |coordinator: &mut Coordinator,
                   bind: &Binding,
                   sub: &Subscription,
                   body: &[u8],
                   signature: &str,
                   id: &str| {
        integrations::accept(
            &mut CoordinatorInbox {
                coordinator,
                binding: bind,
            },
            sub,
            &Delivery {
                delivery_id: id,
                signature,
                event: None,
                body,
            },
            100001,
        )
    };
    assert_eq!(
        deliver(&mut ca, &ba1, &a1, &good, &sig, "delivery"),
        Ok(Outcome::Accepted)
    );
    assert_eq!(
        deliver(&mut ca, &ba1, &a1, &good, &sig, "delivery"),
        Ok(Outcome::Duplicate)
    );
    // Same raw event independently delivered to a distinct explicitly bound URL.
    assert_eq!(
        deliver(&mut ca, &ba2, &a2, &good, &sig, "delivery"),
        Ok(Outcome::Accepted)
    );
    assert_eq!(
        deliver(&mut cb, &bb1, &b1, &good, &sig, "delivery"),
        Ok(Outcome::Accepted)
    );
    // Another tenant's subscription must never enqueue into tenant A's coordinator.
    assert_eq!(
        deliver(&mut ca, &ba1, &b1, &good, &sig, "cross"),
        Err(Rejection::Forbidden)
    );
    for (i, bytes) in [
        payload("org", "team", Some("other"), "Issue", "create"),
        payload("org", "team", None, "Issue", "create"),
        payload("wrong", "team", Some("project"), "Issue", "create"),
        payload("org", "wrong", Some("project"), "Issue", "create"),
    ]
    .iter()
    .enumerate()
    {
        let expected = if i < 2 {
            Ok(Outcome::Ignored)
        } else {
            Err(Rejection::Forbidden)
        };
        assert_eq!(
            deliver(
                &mut ca,
                &ba1,
                &a1,
                bytes,
                &sign(bytes, false),
                &format!("negative-{i}")
            ),
            expected
        );
    }
    // Legacy org/team subscriptions retain their existing no-project behavior.
    let mut legacy = subscription("legacy", "tenant-a", "channel-one");
    legacy.source = Source::Linear {
        organization_id: "org".into(),
        team_id: Some("team".into()),
        project_id: None,
    };
    let legacy_issue = payload("org", "team", None, "Issue", "create");
    assert_eq!(
        deliver(
            &mut ca,
            &ba1,
            &legacy,
            &legacy_issue,
            &sign(&legacy_issue, false),
            "legacy"
        ),
        Ok(Outcome::Accepted)
    );
    let missing = json!({"organizationId":"org","webhookTimestamp":100000,"type":"Issue","action":"create","data":{"teamId":"team"}}).to_string().into_bytes();
    assert_eq!(
        deliver(
            &mut ca,
            &ba1,
            &a1,
            &missing,
            &sign(&missing, false),
            "missing"
        ),
        Ok(Outcome::Ignored)
    );
    let comment = payload("org", "team", Some("project"), "Comment", "create");
    assert_eq!(
        deliver(
            &mut ca,
            &ba1,
            &a1,
            &comment,
            &sign(&comment, false),
            "comment"
        ),
        Err(Rejection::Forbidden)
    );
    let ignored = payload("org", "team", Some("project"), "Issue", "other");
    assert_eq!(
        deliver(
            &mut ca,
            &ba1,
            &a1,
            &ignored,
            &sign(&ignored, false),
            "unsupported"
        ),
        Ok(Outcome::Ignored)
    );
    let mut tampered = good.clone();
    tampered.push(b' ');
    assert_eq!(
        deliver(&mut ca, &ba1, &a1, &tampered, &sig, "tamper"),
        Err(Rejection::Forbidden)
    );
    let changed = payload("org", "team", Some("project"), "Issue", "update");
    assert_eq!(
        deliver(
            &mut ca,
            &ba1,
            &a1,
            &changed,
            &sign(&changed, false),
            "delivery"
        ),
        Err(Rejection::Conflict)
    );
    let count = |runtime: &pharos_server::TenantRuntime| -> i64 {
        runtime
            .open_database()
            .unwrap()
            .query_row("SELECT count(*) FROM sa_delivery", [], |r| r.get(0))
            .unwrap()
    };
    assert_eq!(count(&a), 3); // two explicit subscriptions plus the legacy control
    assert_eq!(count(&b), 1);
}

#[test]
fn automatic_compaction_requires_high_reported_context_usage() {
    use pharos_server::superagent::{rig_adapter, ModelUsage};
    use rig_core::completion::message::{AssistantContent, AssistantMessage};

    struct CompactionBusiness;
    impl ChannelBusiness for CompactionBusiness {
        fn authorize_history(&mut self, _: &Binding) -> bool { true }
        fn authorize_direct(&mut self, _: &Binding, _: &pharos_server::superagent::DirectOwner) -> bool { true }
        fn authorize_direct_thread(&mut self, _: &Binding, _: &pharos_server::superagent::DirectOwner, _: &str) -> bool { true }
        fn read_thread(&mut self, _: &Binding, _: &str) -> Result<Value, ()> { Ok(json!({})) }
        fn create_task(&mut self, _: &Binding, _: &str, _: &str, _: &str) -> Result<Value, ()> { Err(()) }
        fn dispatch_task(&mut self, _: &Binding, _: &str, _: &str, _: &str, _: &str, _: i64) -> Result<Value, ()> { Err(()) }
        fn publish_message(&mut self, _: &Binding, _: &str, _: &str, _: &str) -> Result<Value, ()> { Err(()) }
        fn request_human_review(&mut self, _: &Binding, _: &str, _: &str) -> Result<Value, ()> { Err(()) }
    }

    struct Script {
        step: usize,
        usage: Option<ModelUsage>,
        reported: Option<u64>,
        summaries: usize,
    }
    impl ModelPort for Script {
        fn turn(&mut self, _: &Scope, _: &[String]) -> Result<Turn, String> {
            self.step += 1;
            self.usage = Some(ModelUsage {
                input_tokens: self.reported,
                output_tokens: Some(0),
                // Total includes output and must never drive input-window occupancy.
                total_tokens: self.reported.map(|input| input + 20).or(Some(100)),
                context_window: Some(100),
                ..Default::default()
            });
            let content = if self.step == 1 {
                AssistantContent::tool_call("read", "read_thread".try_into().unwrap(), json!({"threadId":"thread"}))
            } else {
                AssistantContent::text("finished")
            };
            rig_adapter::completed_turn(AssistantMessage::new(vec![content]))
        }
        fn take_usage(&mut self) -> Option<ModelUsage> { self.usage.take() }
        fn summarize(&mut self, _: &Scope, _: &[String]) -> Result<String, String> {
            self.summaries += 1;
            Ok("summary".into())
        }
    }
    for (threshold, usage, direct, expected_summaries) in [
        (None, Some(84), false, 0), (None, Some(85), false, 1), (None, None, false, 0),
        (Some(40), Some(39), false, 0), (Some(40), Some(40), false, 1),
        (Some(100), Some(99), false, 0), (Some(100), Some(100), false, 1),
        (Some(40), Some(40), true, 1), (Some(95), Some(90), true, 0),
    ] {
        let root = std::env::temp_dir().join(format!("pharos-auto-compact-{}", uuid::Uuid::new_v4()));
        let catalog = TenantCatalog::initialize(&root).unwrap();
        let runtime = catalog.bootstrap(&TenantId::parse("tenant-a").unwrap()).unwrap();
        let mut coordinator = Coordinator::initialize(&runtime).unwrap();
        let binding = Binding {
            tenant: "tenant-a".into(), channel: "channel".into(), principal: "principal".into(),
            member_instance: "member".into(), agent: "agent".into(), model_ref: "model".into(),
            model_config_revision: "v1".into(), max_steps: 3, max_tools: 3, budget_ms: 60_000,
            human_input_allow_members: false, human_input_max_wait_seconds: 86400,
        };
        let run = orchestration::enqueue(&mut coordinator, &binding, "event", "A sufficiently long input for compaction to summarize faithfully.").unwrap();
        coordinator.set_context_compression_percent(if direct { "alice" } else { "principal" }, threshold).unwrap();
        // A private caller's default wins over the worker owner's default.
        if direct { coordinator.set_context_compression_percent("principal", Some(85)).unwrap(); }
        // A run assembled from earlier conversation has a prior user message
        // before its current one. Keep that boundary explicit in this fixture.
        let db = runtime.open_database().unwrap();
        if direct {
            db.execute("INSERT INTO sa_direct(run,channel,agent,owner,member_instance,request_id,body,consent) VALUES(?1,'channel','agent','alice','alice-member','request','input',?2)", rusqlite::params![run, json!({"channelId":"channel","actions":[],"threadIds":[]}).to_string()]).unwrap();
        }
        db.execute("UPDATE sa_message SET seq=seq+1 WHERE run=?1", [&run]).unwrap();
        db.execute("INSERT INTO sa_message(seq,run,kind,body) VALUES(1,?1,'user',?2)",
            rusqlite::params![run, rig_adapter::user_message("An earlier conversation with enough detail to summarize.").unwrap()]).unwrap();
        drop(db);
        let mut model = Script { step: 0, usage: None, reported: usage, summaries: 0 };
        assert_eq!(orchestration::run(&mut coordinator, &run, &binding, &mut model, &mut CompactionBusiness).unwrap(), "complete");
        assert_eq!(model.summaries, expected_summaries, "reported usage {usage:?}");
        drop(coordinator);
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn desktop_tool_enforces_source_and_argument_boundaries() {
    use pharos_server::superagent::{BusinessPort, Call, ToolOutcome};
    struct DesktopBusiness { calls: usize }
    impl ChannelBusiness for DesktopBusiness {
        fn authorize_history(&mut self, _: &Binding) -> bool { true }
        fn authorize_direct(&mut self, _: &Binding, _: &pharos_server::superagent::DirectOwner) -> bool { true }
        fn read_thread(&mut self, _: &Binding, _: &str) -> Result<Value, ()> { Err(()) }
        fn create_task(&mut self, _: &Binding, _: &str, _: &str, _: &str) -> Result<Value, ()> { Err(()) }
        fn dispatch_task(&mut self, _: &Binding, _: &str, _: &str, _: &str, _: &str, _: i64) -> Result<Value, ()> { Err(()) }
        fn publish_message(&mut self, _: &Binding, _: &str, _: &str, _: &str) -> Result<Value, ()> { Err(()) }
        fn request_human_review(&mut self, _: &Binding, _: &str, _: &str) -> Result<Value, ()> { Err(()) }
        fn operate_desktop(&mut self, _: &Binding, _: &str, _: &str, _: &str, request: pharos_protocol::node_stream::NodeDesktopControlRequest) -> ToolOutcome {
            self.calls += 1;
            ToolOutcome::Complete(json!({"command":request.command}).to_string())
        }
    }
    let binding = Binding { tenant:"tenant-a".into(), channel:"channel".into(), principal:"principal".into(), member_instance:"member".into(), agent:"agent".into(), model_ref:"model".into(), model_config_revision:"v1".into(), max_steps:3, max_tools:3, budget_ms:60000, human_input_allow_members:false, human_input_max_wait_seconds:86400 };
    let scope = Scope { tenant:binding.tenant.clone(), channel:binding.channel.clone(), principal:binding.principal.clone(), member_instance:binding.member_instance.clone(), agent:binding.agent.clone(), model_ref:"model\0v1".into() };
    let call = Call { id:"call".into(), name:"operate_desktop".into(), arguments:json!({"nodeId":"n","grantId":"g","command":"version","args":[]}).to_string() };
    let mut business = DesktopBusiness { calls: 0 };
    let mut port = orchestration::AuthorizedPort { binding:&binding, business:&mut business, direct_owner:None, direct_consent:None, direct_created_threads:vec![], channel_main_source:None, guest_source:true };
    assert_eq!(port.execute(&scope, "guest", &call), ToolOutcome::Complete(json!({"ok":false,"error":"guest execution unavailable"}).to_string()));
    port.guest_source = false;
    let owner = pharos_server::superagent::DirectOwner { principal:"principal".into(), member_instance:"member".into() };
    port.direct_owner = Some(&owner);
    assert_eq!(port.execute(&scope, "direct", &call), ToolOutcome::Complete(json!({"ok":false,"error":"authorization rejected"}).to_string()));
    port.direct_owner = None;
    let invalid = Call { arguments:json!({"nodeId":"n","grantId":"g","command":"version","args":[],"extra":true}).to_string(), ..call.clone() };
    assert_eq!(port.execute(&scope, "invalid", &invalid), ToolOutcome::Complete(json!({"ok":false,"error":"invalid arguments"}).to_string()));
    assert_eq!(port.execute(&scope, "valid", &call), ToolOutcome::Complete(json!({"command":"version"}).to_string()));
    assert_eq!(business.calls, 1);
}

#[test]
fn direct_dispatch_requires_action_and_run_thread_scope() {
    use pharos_server::superagent::{BusinessPort, Call, DirectConsent, DirectOwner, ToolOutcome};
    struct Business { dispatches: usize }
    impl ChannelBusiness for Business {
        fn authorize_history(&mut self, _: &Binding) -> bool { true }
        fn authorize_direct(&mut self, _: &Binding, _: &DirectOwner) -> bool { true }
        fn authorize_direct_thread(&mut self, _: &Binding, _: &DirectOwner, _: &str) -> bool { true }
        fn create_thread(&mut self, b: &Binding, _: &str, _: &str) -> Result<Value, ()> { Ok(json!({"threadId":"thread", "channelId":b.channel})) }
        fn read_thread(&mut self, _: &Binding, _: &str) -> Result<Value, ()> { Ok(json!({})) }
        fn create_task(&mut self, _: &Binding, _: &str, _: &str, _: &str) -> Result<Value, ()> { Ok(json!({})) }
        fn dispatch_task(&mut self, _: &Binding, _: &str, _: &str, _: &str, _: &str, _: i64) -> Result<Value, ()> {
            self.dispatches += 1;
            Ok(json!({"dispatched":true}))
        }
        fn publish_message(&mut self, _: &Binding, _: &str, _: &str, _: &str) -> Result<Value, ()> { Ok(json!({})) }
        fn request_human_review(&mut self, _: &Binding, _: &str, _: &str) -> Result<Value, ()> { Ok(json!({})) }
    }
    let binding = Binding { tenant:"tenant-a".into(), channel:"channel".into(), principal:"principal".into(), member_instance:"member".into(), agent:"agent".into(), model_ref:"model".into(), model_config_revision:"v1".into(), max_steps:3, max_tools:3, budget_ms:60000, human_input_allow_members:false, human_input_max_wait_seconds:86400 };
    let scope = Scope { tenant:binding.tenant.clone(), channel:binding.channel.clone(), principal:binding.principal.clone(), member_instance:binding.member_instance.clone(), agent:binding.agent.clone(), model_ref:"model\0v1".into() };
    let owner = DirectOwner { principal:"owner".into(), member_instance:"owner-member".into() };
    for (actions, threads, created, expected) in [
        (vec!["create_thread", "dispatch_task"], vec![], vec!["thread"], true),
        (vec!["dispatch_task"], vec!["thread"], vec![], true),
        (vec!["create_thread"], vec![], vec!["thread"], false),
        (vec!["dispatch_task"], vec!["other"], vec![], false),
    ] {
        let consent = DirectConsent { channel_id:"channel".into(), actions:actions.into_iter().map(str::to_owned).collect(), thread_ids:threads.into_iter().map(str::to_owned).collect() };
        let mut business = Business { dispatches:0 };
        let mut port = orchestration::AuthorizedPort { binding:&binding, business:&mut business, direct_owner:Some(&owner), direct_consent:Some(&consent), direct_created_threads:created.into_iter().map(str::to_owned).collect(), channel_main_source:None, guest_source:false };
        let call = Call { id:"dispatch".into(), name:"dispatch_task".into(), arguments:json!({"threadId":"thread","nodeId":"node","grantId":"grant","revision":1}).to_string() };
        assert_eq!(port.execute(&scope, "operation", &call), ToolOutcome::Complete(if expected { json!({"ok":true,"result":{"dispatched":true}}).to_string() } else { json!({"ok":false,"error":"private conversation tool unavailable"}).to_string() }));
        port.guest_source = true;
        for name in ["create_task", "dispatch_task", "list_execution_targets", "operate_desktop"] {
            assert_eq!(port.execute(&scope, "guest", &Call { name:name.into(), ..call.clone() }), ToolOutcome::Complete(json!({"ok":false,"error":"guest execution unavailable"}).to_string()));
        }
        assert_eq!(business.dispatches, usize::from(expected));
    }
    let root = tempfile::tempdir().unwrap();
    let catalog = TenantCatalog::initialize(root.path().join("root")).unwrap();
    let runtime = catalog.bootstrap(&TenantId::parse("tenant-a").unwrap()).unwrap();
    let mut coordinator = Coordinator::initialize(&runtime).unwrap();
    let mut consent = DirectConsent { channel_id:"channel".into(), actions:["create_thread","create_task","publish_message","dispatch_task"].map(str::to_owned).to_vec(), thread_ids:vec![] };
    let four = coordinator.enqueue_direct(&scope, &owner, "four", "dispatch", 3, 3, 60000, &consent).unwrap();
    coordinator.cancel(&four.run_id).unwrap();
    struct Script(usize);
    impl ModelPort for Script {
        fn turn(&mut self, _: &Scope, history: &[String]) -> Result<Turn, String> {
            use pharos_server::superagent::rig_adapter;
            use rig_core::completion::message::{AssistantContent, AssistantMessage};
            assert!(!history.iter().any(|entry| entry.contains("private conversation tool unavailable")));
            let item = match self.0 {
                0 => AssistantContent::tool_call("thread", "create_thread".try_into().unwrap(), json!({"title":"Dispatch"})),
                1 => AssistantContent::tool_call("dispatch", "dispatch_task".try_into().unwrap(), json!({"threadId":"thread","nodeId":"node","grantId":"grant","revision":1})),
                _ => AssistantContent::text("done"),
            };
            self.0 += 1;
            rig_adapter::completed_turn(AssistantMessage::new(vec![item]))
        }
    }
    let run = coordinator.enqueue_direct(&scope, &owner, "flow", "create and dispatch", 3, 3, 60000, &consent).unwrap();
    let mut business = Business { dispatches:0 };
    assert_eq!(orchestration::run(&mut coordinator, &run.run_id, &binding, &mut Script(0), &mut business).unwrap(), "complete");
    assert_eq!(business.dispatches, 1);
    assert_eq!(coordinator.direct_created_threads(&run.run_id, "channel").unwrap(), vec!["thread"]);
    consent.actions.push("dispatch_task".into());
    assert!(coordinator.enqueue_direct(&scope, &owner, "five", "dispatch", 3, 3, 60000, &consent).is_err());
    consent.actions = vec!["dispatch_task".into()];
    assert!(coordinator.enqueue_direct(&scope, &owner, "no-thread", "dispatch", 3, 3, 60000, &consent).is_err());
    for action in ["operate_desktop", "shell.exec"] {
        consent.actions = vec![action.into()]; consent.thread_ids = vec!["thread".into()];
        assert!(coordinator.enqueue_direct(&scope, &owner, action, "dispatch", 3, 3, 60000, &consent).is_err());
    }
}

#[test]
fn unknown_dispatch_reconciles_only_from_exact_receipt() {
    struct Receipt { available: bool, lookups: usize }
    impl ChannelBusiness for Receipt {
        fn authorize_history(&mut self, _: &Binding) -> bool { true }
        fn dispatch_receipt(&mut self, _: &Binding, op: &str, thread: &str, node: &str, grant: &str, revision: i64) -> Result<Option<String>, ()> {
            self.lookups += 1;
            assert_eq!((op,thread,node,grant,revision), ("op","thread","node","grant",4));
            Ok(self.available.then(|| "hosted-op".into()))
        }
        fn read_thread(&mut self, _: &Binding, _: &str) -> Result<Value, ()> { Err(()) }
        fn create_task(&mut self, _: &Binding, _: &str, _: &str, _: &str) -> Result<Value, ()> { Err(()) }
        fn dispatch_task(&mut self, _: &Binding, _: &str, _: &str, _: &str, _: &str, _: i64) -> Result<Value, ()> { panic!("reconciliation must never dispatch") }
        fn publish_message(&mut self, _: &Binding, _: &str, _: &str, _: &str) -> Result<Value, ()> { Err(()) }
        fn request_human_review(&mut self, _: &Binding, _: &str, _: &str) -> Result<Value, ()> { Err(()) }
    }
    let root=std::env::temp_dir().join(format!("dispatch-reconcile-{}",uuid::Uuid::new_v4()));
    let cat=TenantCatalog::initialize(&root).unwrap(); let rt=cat.bootstrap(&TenantId::parse("tenant-a").unwrap()).unwrap();
    let mut c=Coordinator::initialize(&rt).unwrap();
    let b=Binding{tenant:"tenant-a".into(),channel:"channel".into(),principal:"owner".into(),member_instance:"member".into(),agent:"agent".into(),model_ref:"model".into(),model_config_revision:"v1".into(),max_steps:3,max_tools:3,budget_ms:60000,human_input_allow_members:false,human_input_max_wait_seconds:86400};
    let db=rt.open_database().unwrap();
    db.execute("INSERT INTO sa_run(id,channel,principal,member_instance,model_ref,agent,status,max_steps,max_tools) VALUES('run','channel','owner','member',?1,'agent','unknown',3,3)",["model\0v1"]).unwrap();
    let call=serde_json::to_string(&rig_core::completion::message::CallId::from_wire("call")).unwrap();
    db.execute("INSERT INTO sa_tool(operation,run,call_id,name,arguments,state) VALUES('op','run',?1,'dispatch_task',?2,'unknown')",rusqlite::params![call,json!({"threadId":"thread","nodeId":"node","grantId":"grant","revision":4}).to_string()]).unwrap(); drop(db);
    let mut port=Receipt{available:false,lookups:0};
    assert_eq!(orchestration::reconcile_dispatches(&mut c,&b,&mut port).unwrap(),0);
    assert_eq!(c.status("run").unwrap(),"unknown");
    let mut changed=b.clone(); changed.model_config_revision="v2".into();
    assert_eq!(orchestration::reconcile_dispatches(&mut c,&changed,&mut port).unwrap(),0);
    assert_eq!(port.lookups,1);
    drop(c); let mut c=Coordinator::open(&rt).unwrap(); port.available=true;
    assert_eq!(orchestration::reconcile_dispatches(&mut c,&b,&mut port).unwrap(),1);
    assert_eq!(c.status("run").unwrap(),"ready");
    assert_eq!(c.operations("run").unwrap()[0].1,"complete");
    drop(c); std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn recovered_shared_tools_drain_before_the_next_model_turn() {
    use pharos_server::superagent::{rig_adapter, BusinessPort, Call, ToolOutcome};
    use rig_core::completion::message::{AssistantContent, AssistantMessage};
    struct Seed;
    impl ModelPort for Seed {
        fn turn(&mut self, _: &Scope, _: &[String]) -> Result<Turn, String> {
            rig_adapter::completed_turn(AssistantMessage::new(vec![
                AssistantContent::tool_call("first", "read_thread".try_into().unwrap(), json!({"threadId":"thread"})),
                AssistantContent::tool_call("second", "read_thread".try_into().unwrap(), json!({"threadId":"thread"})),
            ]))
        }
    }
    struct First;
    impl BusinessPort for First {
        fn execute(&mut self, _: &Scope, _: &str, call: &Call) -> ToolOutcome {
            assert_eq!(serde_json::from_str::<Value>(&call.id).unwrap(), json!({"provider":"first"}));
            ToolOutcome::Complete("{}".into())
        }
    }
    struct Final;
    impl ModelPort for Final {
        fn turn(&mut self, _: &Scope, history: &[String]) -> Result<Turn, String> {
            assert_eq!(history.len(), 4, "user, assistant, two tool results");
            rig_adapter::completed_turn(AssistantMessage::new(vec![AssistantContent::text("done")]))
        }
    }
    let root = tempfile::tempdir().unwrap();
    let catalog = TenantCatalog::initialize(root.path().join("catalog")).unwrap();
    let rt = catalog.bootstrap(&TenantId::parse("tenant-a").unwrap()).unwrap();
    let mut c = Coordinator::initialize(&rt).unwrap();
    let b = Binding { tenant:"tenant-a".into(),channel:"channel".into(),principal:"principal".into(),member_instance:"member".into(),agent:"agent".into(),model_ref:"model".into(),model_config_revision:"v1".into(),max_steps:3,max_tools:3,budget_ms:60000,human_input_allow_members:false,human_input_max_wait_seconds:86400 };
    let run = orchestration::enqueue(&mut c, &b, "event", "read twice").unwrap();
    let lease = c.acquire(&run).unwrap();
    c.run_turn(&lease, &mut Seed).unwrap();
    c.execute_next(&lease, &mut First).unwrap();
    drop(c);
    let mut c = Coordinator::open(&rt).unwrap();
    c.recover_scoped(&c.run_scope(&run).unwrap()).unwrap();
    assert_eq!(orchestration::run(&mut c, &run, &b, &mut Final, &mut Business).unwrap(), "complete");
    let db = rt.open_database().unwrap();
    assert_eq!(db.query_row("SELECT count(*) FROM sa_tool WHERE run=?1 AND state='complete'", [&run], |r| r.get::<_,i64>(0)).unwrap(), 2);
    let next = orchestration::enqueue(&mut c, &b, "next", "next").unwrap();
    c.acquire(&next).unwrap();
}

#[test]
fn private_empty_output_and_post_acquire_errors_release_only_their_lease() {
    use pharos_server::superagent::{DirectConsent, DirectOwner, Turn};
    struct Empty;
    impl ModelPort for Empty {
        fn turn(&mut self, _: &Scope, _: &[String]) -> Result<Turn, String> {
            // Valid assistant envelope, but no visible final answer.
            let turn = Turn { message: pharos_server::superagent::rig_adapter::assistant_message("")?, calls:vec![] };
            pharos_server::superagent::rig_adapter::validate(&turn)?;
            Ok(turn)
        }
    }
    let root = tempfile::tempdir().unwrap();
    let catalog = TenantCatalog::initialize(root.path().join("catalog")).unwrap();
    let rt = catalog.bootstrap(&TenantId::parse("tenant-a").unwrap()).unwrap();
    let mut c = Coordinator::initialize(&rt).unwrap();
    let scope = Scope {tenant:"tenant-a".into(),channel:"channel".into(),principal:"principal".into(),member_instance:"member".into(),agent:"agent".into(),model_ref:"model\0v1".into()};
    let owner = DirectOwner {principal:"human".into(),member_instance:"human-member".into()};
    let consent = DirectConsent {channel_id:"channel".into(),actions:vec![],thread_ids:vec![]};
    let run = c.enqueue_direct(&scope,&owner,"request","question",3,3,60000,&consent).unwrap().run_id;
    let lease = c.acquire(&run).unwrap();
    c.run_turn(&lease, &mut Empty).unwrap();
    assert_eq!(c.status(&run).unwrap(), "model_error");
    let b = Binding {tenant:scope.tenant,channel:scope.channel,principal:scope.principal,member_instance:scope.member_instance,agent:scope.agent,model_ref:"model".into(),model_config_revision:"v1".into(),max_steps:3,max_tools:3,budget_ms:60000,human_input_allow_members:false,human_input_max_wait_seconds:86400};
    let failed = orchestration::enqueue(&mut c,&b,"bad-telemetry","question").unwrap();
    rt.open_database().unwrap().execute("INSERT INTO sa_note(channel,id,body,source) VALUES('channel',?1,'invalid json','internal-model-usage')", [format!("internal:model-usage:{failed}")]).unwrap();
    assert!(orchestration::run(&mut c,&failed,&b,&mut Model(AtomicUsize::new(0)),&mut Business).is_err());
    assert_eq!(c.status(&failed).unwrap(), "model_error");
    let next = orchestration::enqueue(&mut c,&b,"after-error","question").unwrap();
    let current = c.acquire(&next).unwrap();
    c.fail_lease(&lease).unwrap(); // stale error cleanup cannot release a newer run.
    assert_eq!(c.status(&next).unwrap(), "running");
    c.fail_lease(&current).unwrap();
}
