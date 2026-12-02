use pharos_chat::{ChatActor,ChatActorKind,HostedGrant,SqliteChatStore};
use std::time::{SystemTime,UNIX_EPOCH};
#[test]
fn dispatch_classifies_task_revision_and_preserves_exact_replay() {
 let dir=tempfile::tempdir().unwrap(); let path=dir.path().join("tenant.sqlite");
 let store=SqliteChatStore::initialize_tenant(&path,"tenant").unwrap();
 let actor=ChatActor{kind:ChatActorKind::User,actor_id:"user".into(),owner_principal_id:"user".into(),membership_instance:"member".into(),session_ref:None};
 let channel=store.hosted_create_channel(&actor,"channel","c").unwrap();
 let thread=store.hosted_create_thread(&actor,&channel.channel_id,"thread","t").unwrap();
 let task=store.hosted_create_task(&actor,&channel.channel_id,&thread.thread_id,"task","work","required").unwrap();
 let expires=SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64+600;
 let mut grant=HostedGrant{id:"grant".into(),node_id:"node".into(),owner_principal:"user".into(),member_key:actor.member_key(),channel_id:channel.channel_id.clone(),session_ref:"opaque".into(),project_ref:None,expires,revision:1,enabled:true,allowed_operations:vec!["session.send".into()]};
 store.hosted_publish_grant(&actor,&grant).unwrap(); grant.revision=2; store.hosted_publish_grant(&actor,&grant).unwrap();
 let inspect=|| {let db=rusqlite::Connection::open(&path).unwrap(); db.query_row("SELECT state,revision,(SELECT count(*) FROM hosted_attempts),(SELECT count(*) FROM hosted_operations),(SELECT count(*) FROM hosted_outbox) FROM hosted_tasks WHERE thread_id=?1",[&thread.thread_id],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?,r.get::<_,i64>(3)?,r.get::<_,i64>(4)?))).unwrap()};
 let before=inspect();
 assert!(matches!(store.hosted_dispatch_classified(&actor,&channel.channel_id,&thread.thread_id,"dispatch","node","grant",2),Err(pharos_chat::TaskDispatchError::Rejected(pharos_chat::ChatError::Conflict(_)))));
 assert_eq!(before,inspect()); assert_eq!(task.revision,1);
 let op=store.hosted_dispatch_classified(&actor,&channel.channel_id,&thread.thread_id,"dispatch","node","grant",task.revision).unwrap();
 let committed=inspect(); assert_eq!(committed.2,1);
 assert_eq!(store.hosted_dispatch_classified(&actor,&channel.channel_id,&thread.thread_id,"dispatch","node","grant",task.revision).unwrap(),op);
 assert!(matches!(store.hosted_dispatch_classified(&actor,&channel.channel_id,&thread.thread_id,"dispatch","node","grant",2),Err(pharos_chat::TaskDispatchError::Unknown(pharos_chat::ChatError::Conflict(_)))));
 assert_eq!(committed,inspect());
 let db=rusqlite::Connection::open(&path).unwrap();
 let grant_revision:i64=db.query_row("SELECT grant_revision FROM hosted_attempts WHERE operation_id=?1",[&op],|r|r.get(0)).unwrap(); assert_eq!(grant_revision,2);
 db.execute("DROP TABLE hosted_roles",[]).unwrap(); drop(db);
 assert!(matches!(store.hosted_dispatch_classified(&actor,&channel.channel_id,&thread.thread_id,"other","node","grant",1),Err(pharos_chat::TaskDispatchError::Unknown(pharos_chat::ChatError::Store(_)))));
}
#[test]
fn receipt_is_read_only_bound_to_actor_and_exact_dispatch() {
 let dir=tempfile::tempdir().unwrap();let store=SqliteChatStore::initialize_tenant(&dir.path().join("tenant.sqlite"),"tenant").unwrap();
 let actor=ChatActor{kind:ChatActorKind::User,actor_id:"user".into(),owner_principal_id:"user".into(),membership_instance:"member".into(),session_ref:None};
 let channel=store.hosted_create_channel(&actor,"channel","c").unwrap();let thread=store.hosted_create_thread(&actor,&channel.channel_id,"thread","t").unwrap();
 let task=store.hosted_create_task(&actor,&channel.channel_id,&thread.thread_id,"task","work","required").unwrap();
 let expires=SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64+600;
 let mut grant=HostedGrant{id:"grant".into(),node_id:"node".into(),owner_principal:"user".into(),member_key:actor.member_key(),channel_id:channel.channel_id.clone(),session_ref:"opaque".into(),project_ref:None,expires,revision:1,enabled:true,allowed_operations:vec!["session.send".into()]};
 store.hosted_publish_grant(&actor,&grant).unwrap();
 let inspect=|| {let c=rusqlite::Connection::open(dir.path().join("tenant.sqlite")).unwrap();c.query_row("SELECT (SELECT COUNT(*) FROM hosted_attempts),(SELECT COUNT(*) FROM hosted_operations),(SELECT COUNT(*) FROM hosted_outbox),(SELECT state FROM hosted_tasks WHERE thread_id=?1),(SELECT revision FROM hosted_tasks WHERE thread_id=?1)",[&thread.thread_id],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?,r.get::<_,String>(3)?,r.get::<_,i64>(4)?))).unwrap()};
 let before=inspect();
 let read=|rev|store.hosted_dispatch_receipt(&actor,&channel.channel_id,&thread.thread_id,"dispatch","node","grant",rev);
 assert!(read(task.revision).unwrap().is_none());assert_eq!(before,inspect());
 let op=store.hosted_dispatch(&actor,&channel.channel_id,&thread.thread_id,"dispatch","node","grant",task.revision).unwrap();
 let committed=inspect();assert_eq!(read(task.revision).unwrap(),Some(op.clone()));assert!(read(task.revision+1).is_err());assert_eq!(committed,inspect());
 grant.revision=2;grant.enabled=false;store.hosted_publish_grant(&actor,&grant).unwrap();let revoked=inspect();assert_eq!(read(task.revision).unwrap(),Some(op));assert_eq!(revoked,inspect());
 // A current member may recover its own receipt; revocation fences subsequent reads.
 let member=ChatActor{actor_id:"member-user".into(),owner_principal_id:"member-user".into(),membership_instance:"member-1".into(),..actor.clone()};
 store.hosted_set_member(&actor,&channel.channel_id,&member,"member",true).unwrap();
 grant.revision=3;grant.enabled=true;store.hosted_publish_grant(&actor,&grant).unwrap();
 let thread2=store.hosted_create_thread(&member,&channel.channel_id,"second","thread2").unwrap();
 let task2=store.hosted_create_task(&member,&channel.channel_id,&thread2.thread_id,"task2","work","required").unwrap();
 let op2=store.hosted_dispatch(&member,&channel.channel_id,&thread2.thread_id,"dispatch2","node","grant",task2.revision).unwrap();
 assert_eq!(store.hosted_dispatch_receipt(&member,&channel.channel_id,&thread2.thread_id,"dispatch2","node","grant",task2.revision).unwrap(),Some(op2));
 store.hosted_set_member(&actor,&channel.channel_id,&member,"member",false).unwrap();
 let after_revoke=inspect();assert!(store.hosted_dispatch_receipt(&member,&channel.channel_id,&thread2.thread_id,"dispatch2","node","grant",task2.revision).is_err());assert_eq!(after_revoke,inspect());
 let other_store=SqliteChatStore::initialize_tenant(&dir.path().join("other.sqlite"),"other-tenant").unwrap();
 assert!(other_store.hosted_dispatch_receipt(&actor,&channel.channel_id,&thread.thread_id,"dispatch","node","grant",task.revision).is_err());
 let other=ChatActor{membership_instance:"other".into(),..actor.clone()};assert!(store.hosted_dispatch_receipt(&other,&channel.channel_id,&thread.thread_id,"dispatch","node","grant",task.revision).is_err());
}

#[test]
fn terminal_receipt_replays_after_expiry_and_uncertain_recovery() {
 let dir=tempfile::tempdir().unwrap();let path=dir.path().join("tenant.sqlite");let store=SqliteChatStore::initialize_tenant(&path,"tenant").unwrap();
 let actor=ChatActor{kind:ChatActorKind::User,actor_id:"user".into(),owner_principal_id:"user".into(),membership_instance:"member".into(),session_ref:None};
 let channel=store.hosted_create_channel(&actor,"channel","c").unwrap();let thread=store.hosted_create_thread(&actor,&channel.channel_id,"thread","t").unwrap();
 let task=store.hosted_create_task(&actor,&channel.channel_id,&thread.thread_id,"task","work","required").unwrap();
 let expires=SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64+600;
 let grant=HostedGrant{id:"grant".into(),node_id:"node".into(),owner_principal:"user".into(),member_key:actor.member_key(),channel_id:channel.channel_id.clone(),session_ref:"opaque".into(),project_ref:None,expires,revision:1,enabled:true,allowed_operations:vec!["session.send".into()]};
 store.hosted_publish_grant(&actor,&grant).unwrap();
 let op=store.hosted_dispatch(&actor,&channel.channel_id,&thread.thread_id,"dispatch","node","grant",task.revision).unwrap();
 let command=store.hosted_claim("node",&actor).unwrap().unwrap();
 store.hosted_receipt("node",&actor,&op,command.lease_epoch,"started",None).unwrap();
 rusqlite::Connection::open(path).unwrap().execute("UPDATE hosted_attempts SET lease_expires=0 WHERE operation_id=?1",[&op]).unwrap();
 assert!(store.hosted_claim("node",&actor).unwrap().is_none());
 assert!(store.hosted_receipt("node",&actor,&op,command.lease_epoch+1,"completed",Some("answer")).is_err());
 store.hosted_receipt("node",&actor,&op,command.lease_epoch,"completed",Some("answer")).unwrap();
 store.hosted_receipt("node",&actor,&op,command.lease_epoch,"completed",Some("answer")).unwrap();
 assert!(store.hosted_receipt("node",&actor,&op,command.lease_epoch,"completed",Some("different")).is_err());
}

#[test]
fn task_create_classifies_missing_role_as_rejected_and_store_error_as_unknown() {
 let dir=tempfile::tempdir().unwrap(); let db_path=dir.path().join("tenant.sqlite");
 let store=SqliteChatStore::initialize_tenant(&db_path,"tenant").unwrap();
 let owner=ChatActor{kind:ChatActorKind::User,actor_id:"owner".into(),owner_principal_id:"owner".into(),membership_instance:"member".into(),session_ref:None};
 let outsider=ChatActor{actor_id:"outsider".into(),owner_principal_id:"outsider".into(),..owner.clone()};
 let channel=store.hosted_create_channel(&owner,"channel","c").unwrap();
 let thread=store.hosted_create_thread(&owner,&channel.channel_id,"thread","t").unwrap();
 assert!(matches!(store.hosted_create_task_classified(&outsider,&channel.channel_id,&thread.thread_id,"task","work","required"),Err(pharos_chat::TaskCreateError::Rejected(pharos_chat::ChatError::NotFound(_)))));
 let db=rusqlite::Connection::open(&db_path).unwrap();
 let count:i64=db.query_row("SELECT count(*) FROM hosted_tasks",[],|r|r.get(0)).unwrap(); assert_eq!(count,0);
 db.execute("DROP TABLE hosted_roles",[]).unwrap(); drop(db);
 assert!(matches!(store.hosted_create_task_classified(&owner,&channel.channel_id,&thread.thread_id,"task","work","required"),Err(pharos_chat::TaskCreateError::Unknown(pharos_chat::ChatError::Store(_)))));
}
