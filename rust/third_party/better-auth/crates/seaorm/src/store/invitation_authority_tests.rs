//! Source-only controls for transaction-bound authorization; no endpoint is enabled here.
use super::{organization_extension_tests, SeaOrmTransaction};
use better_auth_core::{CreateMember, CreateSession, store::{AuthTransaction, MemberStore, SessionStore}};
use std::sync::{Arc, Mutex};

#[tokio::test]
async fn invitation_authority_requires_live_session_and_exact_member() {
    let store = organization_extension_tests::store().await;
    let member = store.create_member(CreateMember::new("org-a", "user-a", "owner")).await.unwrap();
    let session = store.create_session(CreateSession {
        inherited_fields: Default::default(), additional_fields: Default::default(),
        user_id: "user-a".into(), expires_at: (chrono::Utc::now() + chrono::Duration::hours(1)).into(),
        ip_address: None, user_agent: None, impersonated_by: None,
        active_organization_id: Some("org-a".into()),
    }).await.unwrap();
    let sid = session.id.field_value();
    let mid = member.id.field_value();
    let effects = Arc::new(Mutex::new(Vec::new()));
    let tx = SeaOrmTransaction::begin_invitation(&store, &effects).await.unwrap();
    assert!(tx.invite_lock_authority(&sid, &"user-a".into(), &"org-a".into(), &mid).await.is_ok());
    assert!(tx.invite_lock_authority(&sid, &"user-a".into(), &"org-a".into(), &"different-member".into()).await.is_err());
    assert!(tx.invite_lock_authority(&sid, &"user-b".into(), &"org-a".into(), &mid).await.is_err());
    tx.tx.rollback().await.unwrap();
    let expired = store.create_session(CreateSession {
        inherited_fields: Default::default(), additional_fields: Default::default(),
        user_id: "user-a".into(), expires_at: (chrono::Utc::now() - chrono::Duration::minutes(1)).into(),
        ip_address: None, user_agent: None, impersonated_by: None,
        active_organization_id: Some("org-a".into()),
    }).await.unwrap();
    let tx = SeaOrmTransaction::begin_invitation(&store, &effects).await.unwrap();
    assert!(tx.invite_lock_authority(&expired.id.field_value(), &"user-a".into(), &"org-a".into(), &mid).await.is_err());
    tx.tx.rollback().await.unwrap();
}

#[tokio::test]
async fn actual_framework_insert_and_encrypted_receipt_rollback_together() {
    use better_auth_core::{CreateInvitation, InvitationStatus, store::{AtomicInvitationReceipt, AtomicReceiptRead, AtomicRevokeTarget}};
    use sea_orm::{ConnectionTrait, EntityTrait};
    let store = organization_extension_tests::store().await;
    store.connection().execute_unprepared(include_str!("invitation_receipt_schema.sql")).await.unwrap();
    store.connection().execute_unprepared(include_str!("invitation_legacy_schema.sql")).await.unwrap();
    let member = store.create_member(CreateMember::new("org-a", "user-a", "owner")).await.unwrap();
    let expires = chrono::Utc::now() + chrono::Duration::hours(1);
    let session = store.create_session(CreateSession {
        inherited_fields: Default::default(), additional_fields: Default::default(),
        user_id: "user-a".into(), expires_at: expires.into(), ip_address: None,
        user_agent: None, impersonated_by: None, active_organization_id: Some("org-a".into()),
    }).await.unwrap();
    let sid = session.id.field_value(); let mid = member.id.field_value();
    let effects = Arc::new(Mutex::new(Vec::new()));
    let tx = SeaOrmTransaction::begin_invitation(&store, &effects).await.unwrap();
    let mut input = CreateInvitation::new("org-a", "recipient@example.invalid", "member", "user-a", expires.into());
    input.id = Some("framework-test".into());
    tx.invite_create(input).await.unwrap();
    let receipt = AtomicInvitationReceipt {
        tenant:"tenant-a".into(), principal:"user-a".into(), membership:mid.as_str().unwrap().into(),
        organization:"org-a".into(), request_key_digest:vec![1;32], fingerprint:vec![2;32],
        token_digest:vec![3;32], email:"recipient@example.invalid".into(), role:"member".into(),
        status:"pending".into(), framework_id:"framework-test".into(), invitation_id:"local-test".into(),
        expires_ms:expires.timestamp_millis(), delivery_key_version:"synthetic-key".into(),
        delivery_nonce:vec![4;12], delivery_ciphertext:vec![5;32],
    };
    use sea_orm::{DbBackend, Statement};
    tx.tx.execute_raw(Statement::from_sql_and_values(DbBackend::Sqlite,
        "INSERT INTO pharos_legacy_invitations VALUES ('old',?1,'tenant-a','org-a','recipient@example.invalid','member','old-framework',4102444800,'pending')",
        vec![vec![3u8;32].into()])).await.unwrap();
    assert!(tx.invite_receipt_insert(&sid,&"user-a".into(),&"org-a".into(),&mid,&receipt).await.is_err());
    tx.tx.execute_unprepared("DELETE FROM pharos_legacy_invitations WHERE id='old'").await.unwrap();
    tx.invite_receipt_insert(&sid,&"user-a".into(),&"org-a".into(),&mid,&receipt).await.unwrap();
    assert!(matches!(tx.invite_receipt_find(&sid,&"user-a".into(),&"org-a".into(),&mid,"tenant-a",&[1;32],&[2;32]).await.unwrap(), AtomicReceiptRead::Found(_)));
    assert!(matches!(tx.invite_receipt_find(&sid,&"user-a".into(),&"org-a".into(),&mid,"tenant-a",&[1;32],&[9;32]).await.unwrap(), AtomicReceiptRead::Conflict));
    // Direct fixture-only mutation; this is not a framework demotion test.
    tx.tx.execute_unprepared("UPDATE member SET role='member' WHERE \"userId\"='user-a' AND \"organizationId\"='org-a'").await.unwrap();
    assert!(tx.invite_receipt_find(&sid,&"user-a".into(),&"org-a".into(),&mid,"tenant-a",&[1;32],&[2;32]).await.is_err());
    tx.tx.execute_unprepared("UPDATE member SET role='owner' WHERE \"userId\"='user-a' AND \"organizationId\"='org-a'").await.unwrap();
    tx.tx.execute_unprepared("UPDATE invitation SET role='admin' WHERE id='framework-test'").await.unwrap();
    assert!(matches!(tx.invite_receipt_find(&sid,&"user-a".into(),&"org-a".into(),&mid,"tenant-a",&[1;32],&[2;32]).await.unwrap(), AtomicReceiptRead::Denied));
    tx.tx.execute_unprepared("UPDATE invitation SET role='member' WHERE id='framework-test'").await.unwrap();
    assert!(matches!(tx.invite_revoke_target(&sid,&"user-a".into(),&"org-a".into(),&mid,"tenant-b","local-test").await.unwrap(),AtomicRevokeTarget::Missing));
    assert!(matches!(tx.invite_revoke_target(&sid,&"user-a".into(),&"org-a".into(),&mid,"tenant-a","local-test").await.unwrap(),AtomicRevokeTarget::Pending(ref id) if id=="framework-test"));
    assert!(tx.invite_revoke_finish(&sid,&"user-a".into(),&"org-a".into(),&mid,"tenant-a","local-test","framework-test").await.is_err());
    tx.invite_status(&"framework-test".into(),InvitationStatus::Canceled).await.unwrap();
    tx.invite_revoke_finish(&sid,&"user-a".into(),&"org-a".into(),&mid,"tenant-a","local-test","framework-test").await.unwrap();
    assert!(matches!(tx.invite_revoke_target(&sid,&"user-a".into(),&"org-a".into(),&mid,"tenant-a","local-test").await.unwrap(),AtomicRevokeTarget::Revoked(ref id) if id=="framework-test"));
    tx.tx.rollback().await.unwrap();
    assert!(super::entities::invitation::Entity::find_by_id("framework-test").one(store.connection()).await.unwrap().is_none());
    let count: i64 = store.connection().query_one_raw(sea_orm::Statement::from_string(sea_orm::DbBackend::Sqlite, "SELECT count(*) AS n FROM pharos_invitation_receipts".to_owned())).await.unwrap().unwrap().try_get("","n").unwrap();
    assert_eq!(count, 0);
}

#[tokio::test]
async fn separate_sqlite_writer_waits_then_rejoined_member_is_denied() {
    use super::{SeaOrmStore, bundled_schema::BundledSchema, migrator::run_migrations};
    use better_auth_core::{AuthConfig, CreateOrganization, CreateUser, store::{OrganizationStore, UserStore}};
    use sea_orm::{ConnectOptions, ConnectionTrait, Database};
    use std::time::Duration;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("identity.sqlite");
    std::fs::File::create(&path).unwrap();
    let url = format!("sqlite://{}?mode=rwc", path.display());
    let mut options = ConnectOptions::new(url); options.max_connections(1);
    let db1 = Database::connect(options.clone()).await.unwrap();
    let db2 = Database::connect(options).await.unwrap();
    run_migrations(&db1).await.unwrap();
    db1.execute_unprepared(include_str!("invitation_receipt_schema.sql")).await.unwrap();
    db2.execute_unprepared("PRAGMA busy_timeout=2000").await.unwrap();
    let config=Arc::new(AuthConfig::new("synthetic-secret-at-least-32-characters"));
    let store1=SeaOrmStore::<BundledSchema>::new(config.clone(),db1);
    let store2=SeaOrmStore::<BundledSchema>::new(config,db2);
    store1.create_organization(CreateOrganization { id:Some("org-a".into()), name:"org-a".into(),slug:"org-a".into(),logo:None.into(),metadata:None.into(),additional_fields:Default::default() }).await.unwrap();
    store1.create_user(CreateUser {id:Some("user-a".into()), name:Some("Fixture".into()).into(),email:Some("fixture@example.invalid".into()),..Default::default()}).await.unwrap();
    let member=store1.create_member(CreateMember::new("org-a","user-a","owner")).await.unwrap();
    let session=store1.create_session(CreateSession { inherited_fields:Default::default(),additional_fields:Default::default(),user_id:"user-a".into(),
        expires_at:(chrono::Utc::now()+chrono::Duration::hours(1)).into(),ip_address:None,user_agent:None,impersonated_by:None,active_organization_id:None }).await.unwrap();
    let mid=member.id.field_value(); let sid=session.id.field_value();
    let effects=Arc::new(Mutex::new(Vec::new()));
    let tx=SeaOrmTransaction::begin_invitation(&store1,&effects).await.unwrap();
    tx.invite_lock_authority(&sid,&"user-a".into(),&"org-a".into(),&mid).await.unwrap();
    let old_id=mid.as_str().unwrap().to_owned();
    let (ready_tx,ready_rx)=tokio::sync::oneshot::channel();
    let mut removal=tokio::spawn(async move { let _=ready_tx.send(()); store2.delete_member(&old_id).await.map(|_|store2) });
    ready_rx.await.unwrap();
    assert!(tokio::time::timeout(Duration::from_millis(100), &mut removal).await.is_err());
    tx.tx.commit().await.unwrap();
    let store2=removal.await.unwrap().unwrap();
    let rejoined=store2.create_member(CreateMember::new("org-a","user-a","owner")).await.unwrap();
    assert_ne!(mid,rejoined.id.field_value());
    let tx=SeaOrmTransaction::begin_invitation(&store1,&effects).await.unwrap();
    assert!(tx.invite_lock_authority(&sid,&"user-a".into(),&"org-a".into(),&mid).await.is_err());
    tx.tx.rollback().await.unwrap();
}

#[tokio::test]
async fn session_expiring_while_transaction_is_held_is_denied_on_recheck() {
    use sea_orm::ConnectionTrait;
    let store=organization_extension_tests::store().await;
    store.connection().execute_unprepared(include_str!("invitation_receipt_schema.sql")).await.unwrap();
    store.connection().execute_unprepared(include_str!("invitation_legacy_schema.sql")).await.unwrap();
    let member=store.create_member(CreateMember::new("org-a","user-a","owner")).await.unwrap();
    let session=store.create_session(CreateSession { inherited_fields:Default::default(),additional_fields:Default::default(),user_id:"user-a".into(),
        expires_at:(chrono::Utc::now()+chrono::Duration::seconds(4)).into(),ip_address:None,user_agent:None,impersonated_by:None,active_organization_id:Some("org-a".into()) }).await.unwrap();
    let effects=Arc::new(Mutex::new(Vec::new()));
    let tx=SeaOrmTransaction::begin_invitation(&store,&effects).await.unwrap();
    let sid=session.id.field_value();let mid=member.id.field_value();
    tx.invite_lock_authority(&sid,&"user-a".into(),&"org-a".into(),&mid).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
    assert!(tx.invite_lock_authority(&sid,&"user-a".into(),&"org-a".into(),&mid).await.is_err());
    tx.tx.rollback().await.unwrap();
}

// This checks the adapter capability before session lookup, not only the later
// transaction BEGIN.  Ordinary endpoint hooks remain supported outside this
// deliberately bounded invitation path.
struct RejectableDatabaseHook;
#[better_auth_core::database_hooks()]
impl crate::hooks::SeaOrmHooks<super::bundled_schema::BundledSchema> for RejectableDatabaseHook {}

#[tokio::test]
async fn invitation_binding_rejects_database_hooks_before_transaction() {
    use better_auth_core::store::TransactionStore;
    let store = organization_extension_tests::store().await;
    assert!(store.invitation_binding().is_some());
    let hooked = store.hook(RejectableDatabaseHook);
    assert!(hooked.invitation_binding().is_none());
    let effects = Arc::new(Mutex::new(Vec::new()));
    assert!(SeaOrmTransaction::begin_invitation(&hooked, &effects).await.is_err());
}
