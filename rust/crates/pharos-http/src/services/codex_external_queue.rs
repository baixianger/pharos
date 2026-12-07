//! Source-bound access to an already-running Codex daemon; never starts it.
//!
//! Provider-native source validation and queue protocol live in the Codex
//! adapter (`pharos_codex_adapter::external_queue`). This module keeps only the
//! core-owned pieces: the lifecycle-store lookup, the durable claim fingerprint
//! and the request-scoped client id. It never depends on adapter state and the
//! adapter never depends on the session store.
use pharos_codex_adapter::external_queue::{self, CodexSourceIdentity};
use pharos_codex_adapter::{AppServerTransport, DaemonProxyAppServer};
use pharos_session::{LifecycleStore, lifecycle_store::NativeSessionBinding};
use sha2::{Digest, Sha256};
use std::path::PathBuf;

pub(super) fn binding(store: &LifecycleStore, session: &str) -> Result<NativeSessionBinding, &'static str> {
    if let Some(record) = store.native_binding(session).map_err(|_| "storageUnavailable")? {
        // A stored binding for another provider is not a Codex source.
        if record.provider != "codex" {
            return Err("sourceUnsupported");
        }
        return Ok(record);
    }
    let discovered = store.resolve_discovered_session(session).map_err(|_| "sourceAmbiguous")?.ok_or("sourceUnavailable")?;
    if discovered.agent != "codex" || discovered.machine_id != "local" { return Err("sourceUnsupported"); }
    let identity = CodexSourceIdentity::validated(
        discovered.native_id,
        external_queue::codex_home()?,
        PathBuf::from(&discovered.source_path),
        PathBuf::from(&discovered.cwd),
    )?;
    Ok(NativeSessionBinding {
        session_id: session.into(),
        provider: "codex".into(),
        native_id: identity.native_id,
        home: identity.home.to_string_lossy().into_owned(),
        source_path: identity.source_path.to_string_lossy().into_owned(),
        cwd: identity.cwd.to_string_lossy().into_owned(),
    })
}

fn identity(binding: &NativeSessionBinding) -> Result<CodexSourceIdentity, &'static str> {
    if binding.provider != "codex" { return Err("sourceUnsupported"); }
    Ok(CodexSourceIdentity {
        native_id: binding.native_id.clone(),
        home: PathBuf::from(&binding.home),
        source_path: PathBuf::from(&binding.source_path),
        cwd: PathBuf::from(&binding.cwd),
    })
}

pub(super) fn binding_hash(binding: &NativeSessionBinding) -> String {
    let mut hash=Sha256::new();
    for value in [&binding.session_id,&binding.provider,&binding.native_id,&binding.home,&binding.source_path,&binding.cwd] { hash.update((value.len() as u64).to_be_bytes()); hash.update(value.as_bytes()); }
    hex::encode(hash.finalize())
}

pub(super) fn connect(binding: &NativeSessionBinding) -> Result<DaemonProxyAppServer, &'static str> {
    external_queue::connect(&identity(binding)?)
}

/// Read-only identity probe; it does not resume a thread or determine ownership.
pub(super) fn verify_dormant_source(binding: &NativeSessionBinding) -> Result<(), &'static str> {
    external_queue::verify_dormant_source(&identity(binding)?)
}

fn client_id(binding: &NativeSessionBinding, request_id: &str) -> String {
    let mut hash=Sha256::new(); hash.update(binding_hash(binding)); hash.update(request_id.as_bytes());
    hex::encode(hash.finalize())
}

pub(super) fn submit(rpc: &mut dyn AppServerTransport, binding: &NativeSessionBinding, text: &str, request_id: &str) -> Option<String> {
    let client = client_id(binding, request_id);
    external_queue::submit(rpc, &identity(binding).ok()?, text, &client)
}

pub(super) fn find_queued(rpc: &mut dyn AppServerTransport, binding: &NativeSessionBinding, request_id: &str) -> Option<String> {
    let client = client_id(binding, request_id);
    external_queue::find_queued(rpc, &identity(binding).ok()?, &client)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pharos_codex_adapter::RecordedAppServer;
    use serde_json::json;
    #[test]
    fn every_native_queue_entry_rejects_non_codex_bindings_before_io() {
        let binding = NativeSessionBinding { session_id:"s".into(), provider:"claude".into(),
            native_id:"00000000-0000-4000-8000-000000000001".into(), home:"/missing".into(),
            source_path:"/missing/sessions/file".into(), cwd:"/missing/work".into() };
        assert_eq!(connect(&binding).err(), Some("sourceUnsupported"));
        assert_eq!(verify_dormant_source(&binding), Err("sourceUnsupported"));
        let mut rpc = RecordedAppServer::new();
        assert!(submit(&mut rpc, &binding, "never send", "r").is_none());
        assert!(find_queued(&mut rpc, &binding, "r").is_none());
        assert!(rpc.methods().is_empty());
    }

    #[test]
    fn uncertain_add_is_never_repeated_and_can_reconcile_only_matching_id() {
        let store=LifecycleStore::open_in_memory().unwrap();
        let b=NativeSessionBinding{session_id:"s".into(),provider:"codex".into(),native_id:"native".into(),home:"/home".into(),source_path:"/home/sessions/file".into(),cwd:"/work".into()};
        store.bind_native_session(&b).unwrap();
        let hash=binding_hash(&b);
        assert!(store.claim_native_queue("s","r","fingerprint",&hash).unwrap());
        let mut rpc=RecordedAppServer::new().respond_error("thread/queue/add","connection lost");
        assert!(submit(&mut rpc,&b,"hello","r").is_none());
        store.mark_native_queue("s","r",None).unwrap();
        assert!(!store.claim_native_queue("s","r","fingerprint",&hash).unwrap());
        assert_eq!(rpc.methods(),["thread/queue/add"]);
        let mut absent=RecordedAppServer::new().respond("thread/queue/list",json!({"data":[]}));
        assert!(find_queued(&mut absent,&b,"r").is_none());
        assert_eq!(store.native_queue_receipt("s","r").unwrap().unwrap().state,"unknown");
        let mut found=RecordedAppServer::new().respond("thread/queue/list",json!({"data":[{"id":"accepted","clientUserMessageId":client_id(&b,"r")}]}));
        let id=find_queued(&mut found,&b,"r").unwrap();
        store.reconcile_native_queue("s","r",&id).unwrap();
        assert_eq!(store.native_queue_receipt("s","r").unwrap().unwrap().state,"queued");
    }
}
