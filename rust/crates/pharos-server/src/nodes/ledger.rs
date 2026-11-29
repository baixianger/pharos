//! Closed async Node ledger. HTTP authentication and live membership remain caller obligations.
use super::{Challenge, NodeBinding, NodeError, NodeStore, PgNodeStore};
use crate::{identity::PgIdentityStore, maintenance::HostLease};
use pharos_protocol::node_enrollment::EnrollmentProof;
use std::{path::Path, sync::Arc, time::Duration};
use tokio::sync::Semaphore;

#[derive(Clone)]
pub struct NodeLedger { inner: Arc<Backend> }
enum Backend { Local { store: NodeStore, lease: Arc<HostLease>, admission: Arc<Semaphore> }, Postgres(PgNodeStore) }

// A timeout drops the join handle, not the blocking closure. The closure owns
// the Host lease until it actually finishes; Unavailable does not mean no commit.
async fn blocking<T: Send + 'static>(admission: Arc<Semaphore>, duration: Duration, f: impl FnOnce() -> Result<T, NodeError> + Send + 'static) -> Result<T, NodeError> {
    // try_acquire has no waiter queue; a dropped future before polling does nothing.
    let permit = admission.try_acquire_owned().map_err(|_| NodeError::Unavailable)?;
    tokio::time::timeout(duration, tokio::task::spawn_blocking(move || { let _permit=permit; f() })).await
        .map_err(|_| NodeError::Unavailable)?.map_err(|_| NodeError::Unavailable)?
}
const LOCAL_LIMIT: Duration = Duration::from_secs(30);
const LOCAL_CAPACITY: usize = 32;
impl NodeLedger {
    pub async fn open_local(root: &Path, lease: Arc<HostLease>) -> Result<Self, NodeError> {
        let admission=Arc::new(Semaphore::new(LOCAL_CAPACITY));
        let root=root.to_owned();let owned_lease=Arc::clone(&lease);
        let store=blocking(Arc::clone(&admission), LOCAL_LIMIT, move || {
            let _lease=owned_lease;
            if !_lease.valid_for_root(&root) {return Err(NodeError::Denied)}
            let canonical=root.canonicalize().map_err(|_|NodeError::Unavailable)?;
            NodeStore::open(canonical.join("nodes.sqlite"))
        }).await?;
        Ok(Self { inner: Arc::new(Backend::Local { store, lease, admission }) })
    }
    pub async fn open_postgres(identity: &PgIdentityStore) -> Result<Self, NodeError> {
        Ok(Self { inner: Arc::new(Backend::Postgres(PgNodeStore::open(identity).await?)) })
    }
    pub async fn challenge(&self, tenant: &str, principal: &str, origin: &str) -> Result<Challenge, NodeError> {
        match &*self.inner {
            Backend::Postgres(_) => Err(NodeError::Unavailable),
            Backend::Local { store,lease,admission } => { let (store,lease)=(store.clone(),Arc::clone(lease)); let (t,p,o)=(tenant.to_owned(),principal.to_owned(),origin.to_owned()); blocking(Arc::clone(admission),LOCAL_LIMIT,move || {let _lease=lease;store.challenge(&t,&p,&o)}).await }
        }
    }
    pub async fn enroll(&self, tenant:&str, principal:&str, origin:&str, proof:&EnrollmentProof, signature:&str, membership_id:&str) -> Result<(NodeBinding,String),NodeError> {
        match &*self.inner {
            Backend::Postgres(_) => Err(NodeError::Unavailable),
            Backend::Local { store,lease,admission } => { let (store,lease)=(store.clone(),Arc::clone(lease));let (t,p,o,proof,sig,m)=(tenant.to_owned(),principal.to_owned(),origin.to_owned(),proof.clone(),signature.to_owned(),membership_id.to_owned()); blocking(Arc::clone(admission),LOCAL_LIMIT,move || {let _lease=lease;store.enroll(&t,&p,&o,&proof,&sig,&m)}).await }
        }
    }
    pub async fn credential(&self, token:&str) -> Result<NodeBinding,NodeError> {
        match &*self.inner {
            Backend::Postgres(_)=>Err(NodeError::Unavailable),
            Backend::Local{store,lease,admission}=>{let (store,lease,token)=(store.clone(),Arc::clone(lease),token.to_owned());blocking(Arc::clone(admission),LOCAL_LIMIT,move || {let _lease=lease;store.credential(&token)}).await}
        }
    }
    pub async fn active_binding(&self, tenant:&str, node:&str) -> Result<NodeBinding,NodeError> {
        match &*self.inner {
            Backend::Postgres(_)=>Err(NodeError::Unavailable),
            Backend::Local{store,lease,admission}=>{let (store,lease,t,n)=(store.clone(),Arc::clone(lease),tenant.to_owned(),node.to_owned());blocking(Arc::clone(admission),LOCAL_LIMIT,move || {let _lease=lease;store.active_binding(&t,&n)}).await}
        }
    }
    pub async fn active_bindings(&self, tenant:&str) -> Result<Vec<NodeBinding>,NodeError> {
        match &*self.inner {
            Backend::Postgres(_)=>Err(NodeError::Unavailable),
            Backend::Local{store,lease,admission}=>{let (store,lease,t)=(store.clone(),Arc::clone(lease),tenant.to_owned());blocking(Arc::clone(admission),LOCAL_LIMIT,move || {let _lease=lease;store.active_bindings(&t)}).await}
        }
    }
    pub async fn revoke(&self, tenant:&str, principal:&str, node:&str) -> Result<(),NodeError> {
        match &*self.inner {
            Backend::Postgres(_)=>Err(NodeError::Unavailable),
            Backend::Local{store,lease,admission}=>{let (store,lease,t,p,n)=(store.clone(),Arc::clone(lease),tenant.to_owned(),principal.to_owned(),node.to_owned());blocking(Arc::clone(admission),LOCAL_LIMIT,move || {let _lease=lease;store.revoke(&t,&p,&n)}).await}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer,SigningKey};
    use std::os::unix::fs::PermissionsExt;
    #[tokio::test(flavor="multi_thread",worker_threads=2)]
    async fn local_real_enrollment_binding_and_revocation() {
        let dir=tempfile::tempdir().unwrap();std::fs::set_permissions(dir.path(),std::fs::Permissions::from_mode(0o700)).unwrap();
        let lease=Arc::new(HostLease::acquire(dir.path()).unwrap());
        NodeStore::initialize(dir.path().join("nodes.sqlite")).unwrap();
        let ledger=NodeLedger::open_local(dir.path(),lease).await.unwrap();
        let challenge=ledger.challenge("tenant","principal","https://fixture.invalid").await.unwrap();
        let key=SigningKey::from_bytes(&[7;32]);
        let proof=EnrollmentProof{version:1,server_origin:"https://fixture.invalid".into(),tenant:"tenant".into(),principal:"principal".into(),challenge_id:challenge.id,nonce:challenge.nonce,expires_at:challenge.expires_at,local_node_id:"local".into(),public_key:hex::encode(key.verifying_key().to_bytes())};
        let sig=hex::encode(key.sign(&proof.canonical_bytes().unwrap()).to_bytes());
        let (binding,token)=ledger.enroll("tenant","principal","https://fixture.invalid",&proof,&sig,"membership").await.unwrap();
        assert_eq!(ledger.credential(&token).await.unwrap().membership_id,"membership");
        assert_eq!(ledger.active_binding("tenant",&binding.node_id).await.unwrap().node_id,binding.node_id);
        assert_eq!(ledger.active_bindings("tenant").await.unwrap().len(),1);
        assert!(matches!(ledger.enroll("tenant","principal","https://fixture.invalid",&proof,&sig,"membership").await,Err(NodeError::Denied)));
        ledger.revoke("tenant","principal",&binding.node_id).await.unwrap();
        assert!(matches!(ledger.credential(&token).await,Err(NodeError::Denied)));
        assert!(ledger.active_bindings("tenant").await.unwrap().is_empty());
    }
    #[tokio::test]
    async fn wrong_root_is_denied_and_unpolled_cancellation_does_nothing() {
        let a=tempfile::tempdir().unwrap();let b=tempfile::tempdir().unwrap();
        for root in [a.path(),b.path()] {std::fs::set_permissions(root,std::fs::Permissions::from_mode(0o700)).unwrap();NodeStore::initialize(root.join("nodes.sqlite")).unwrap();}
        let lease=Arc::new(HostLease::acquire(a.path()).unwrap());
        assert!(matches!(NodeLedger::open_local(b.path(),Arc::clone(&lease)).await,Err(NodeError::Denied)));
        let admission=Arc::new(Semaphore::new(1));let calls=Arc::new(std::sync::atomic::AtomicUsize::new(0));let effect=Arc::clone(&calls);
        let future=blocking(Arc::clone(&admission),Duration::from_secs(1),move || {effect.fetch_add(1,std::sync::atomic::Ordering::SeqCst);Ok(())});
        drop(future);assert_eq!(admission.available_permits(),1);assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst),0);
        let ledger=NodeLedger::open_local(a.path(),lease).await.unwrap();
        assert!(ledger.active_bindings("tenant").await.unwrap().is_empty());
    }
    #[tokio::test(flavor="multi_thread",worker_threads=2)]
    async fn cancellation_after_spawn_retains_admission_until_child_exits() {
        let admission=Arc::new(Semaphore::new(1));let child=Arc::clone(&admission);
        let (entered_tx,entered_rx)=std::sync::mpsc::channel();let (release_tx,release_rx)=std::sync::mpsc::channel();let (done_tx,done_rx)=std::sync::mpsc::channel();
        let task=tokio::spawn(async move {blocking(child,Duration::from_secs(5),move || {entered_tx.send(()).unwrap();release_rx.recv_timeout(Duration::from_secs(5)).map_err(|_|NodeError::Unavailable)?;done_tx.send(()).unwrap();Ok(())}).await});
        entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();task.abort();assert!(task.await.unwrap_err().is_cancelled());
        let effects=Arc::new(std::sync::atomic::AtomicUsize::new(0));let e=Arc::clone(&effects);
        assert!(matches!(blocking(Arc::clone(&admission),Duration::from_secs(1),move || {e.fetch_add(1,std::sync::atomic::Ordering::SeqCst);Ok(())}).await,Err(NodeError::Unavailable)));
        assert_eq!(effects.load(std::sync::atomic::Ordering::SeqCst),0);
        release_tx.send(()).unwrap();done_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let deadline=std::time::Instant::now()+Duration::from_secs(2);
        while admission.available_permits()!=1 {assert!(std::time::Instant::now()<deadline);tokio::task::yield_now().await;}
    }
    #[tokio::test(flavor="multi_thread",worker_threads=2)]
    async fn timeout_retains_lease_until_owned_blocking_operation_finishes() {
        let dir=tempfile::tempdir().unwrap();std::fs::set_permissions(dir.path(),std::fs::Permissions::from_mode(0o700)).unwrap();
        let lease=Arc::new(HostLease::acquire(dir.path()).unwrap());
        let child=Arc::clone(&lease);let (entered_tx,entered_rx)=std::sync::mpsc::channel();let (release_tx,release_rx)=std::sync::mpsc::channel();let (done_tx,done_rx)=std::sync::mpsc::channel();
        let admission=Arc::new(Semaphore::new(1));let child_admission=Arc::clone(&admission);
        let task=tokio::spawn(async move {blocking(child_admission,Duration::from_millis(50),move || {let _lease=child;entered_tx.send(()).unwrap();release_rx.recv_timeout(Duration::from_secs(5)).map_err(|_|NodeError::Unavailable)?;done_tx.send(()).unwrap();Ok(())}).await});
        entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();drop(lease);
        assert!(matches!(task.await.unwrap(),Err(NodeError::Unavailable)));
        let effects=Arc::new(std::sync::atomic::AtomicUsize::new(0));let e=Arc::clone(&effects);
        assert!(matches!(blocking(Arc::clone(&admission),Duration::from_secs(1),move || {e.fetch_add(1,std::sync::atomic::Ordering::SeqCst);Ok(())}).await,Err(NodeError::Unavailable)));
        assert_eq!(effects.load(std::sync::atomic::Ordering::SeqCst),0);
        assert!(crate::maintenance::ExclusiveMaintenanceLease::acquire(dir.path()).is_err());
        release_tx.send(()).unwrap();done_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        // done signal precedes closure destruction; poll boundedly for the actual lease release.
        let deadline=std::time::Instant::now()+Duration::from_secs(2);
        loop {if crate::maintenance::ExclusiveMaintenanceLease::acquire(dir.path()).is_ok() && admission.available_permits()==1 {break} assert!(std::time::Instant::now()<deadline);tokio::task::yield_now().await;}
    }
}

#[cfg(test)]
mod pg_tests {
    use super::*;
    use ed25519_dalek::{Signer,SigningKey};
    use std::{os::unix::fs::PermissionsExt,path::PathBuf};
    use tracing::instrument::WithSubscriber;
    #[tokio::test]
    #[ignore = "requires fresh disposable PG 18 and private synthetic identity config"]
    async fn postgres_real_ledger_enrollment_and_revocation() {
        let result: Result<(),()> = async {
            let path=PathBuf::from(std::env::var_os("PHAROS_PG_IDENTITY_CONFIG").ok_or(())?);
            let metadata=std::fs::symlink_metadata(&path).map_err(|_|())?;
            if !path.is_absolute() || !metadata.file_type().is_file() || metadata.permissions().mode() & 0o077 != 0 {return Err(())}
            let config:serde_json::Value=serde_json::from_slice(&std::fs::read(path).map_err(|_|())?).map_err(|_|())?;
            if config.as_object().ok_or(())?.len()!=2{return Err(())}
            let migration=config["migration_url"].as_str().ok_or(())?;let app=config["app_url"].as_str().ok_or(())?;
            let mut needles=Vec::new();
            for raw in [migration,app] {needles.push(raw.to_owned());let parsed=url::Url::parse(raw).map_err(|_|())?;let encoded=parsed.password().filter(|v|!v.is_empty()).ok_or(())?;needles.push(encoded.to_owned());let q=format!("p={}",encoded.replace('+',"%2B"));needles.push(url::form_urlencoded::parse(q.as_bytes()).next().ok_or(())?.1.into_owned());}
            let guard=crate::identity::PgSecretGuard::new(needles);
            let outcome=async {
                let identity=PgIdentityStore::initialize(migration,app).await.map_err(|_|())?;
                PgNodeStore::initialize(migration,&identity).await.map_err(|_|())?;
                let ledger=NodeLedger::open_postgres(&identity).await.map_err(|_|())?;
                let c=ledger.challenge("tenant","principal","https://fixture.invalid").await.map_err(|_|())?;
                let key=SigningKey::from_bytes(&[7;32]);
                let proof=EnrollmentProof{version:1,server_origin:"https://fixture.invalid".into(),tenant:"tenant".into(),principal:"principal".into(),challenge_id:c.id,nonce:c.nonce,expires_at:c.expires_at,local_node_id:"local".into(),public_key:hex::encode(key.verifying_key().to_bytes())};
                let signature=hex::encode(key.sign(&proof.canonical_bytes().map_err(|_|())?).to_bytes());
                let (binding,token)=ledger.enroll("tenant","principal","https://fixture.invalid",&proof,&signature,"membership").await.map_err(|_|())?;
                if ledger.credential(&token).await.map_err(|_|())?.membership_id!="membership" {return Err(())}
                if ledger.active_binding("tenant",&binding.node_id).await.map_err(|_|())?.node_id!=binding.node_id {return Err(())}
                if ledger.active_bindings("tenant").await.map_err(|_|())?.len()!=1 {return Err(())}
                if !matches!(ledger.enroll("tenant","principal","https://fixture.invalid",&proof,&signature,"membership").await,Err(NodeError::Denied)){return Err(())}
                ledger.revoke("tenant","principal",&binding.node_id).await.map_err(|_|())?;
                if !matches!(ledger.credential(&token).await,Err(NodeError::Denied)) || !ledger.active_bindings("tenant").await.map_err(|_|())?.is_empty(){return Err(())}
                Ok(())
            }.with_subscriber(guard.subscriber()).await;
            if !guard.safe_and_observed(){return Err(())} outcome
        }.await;
        assert!(result.is_ok(),"synthetic PG Node ledger test failed; details suppressed");
    }
}
