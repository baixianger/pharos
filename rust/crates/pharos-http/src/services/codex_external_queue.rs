//! Source-bound access to an already-running Codex daemon; never starts it.
use std::path::{Path, PathBuf};
use pharos_codex_adapter::{AppServerTransport, DaemonProxyAppServer};
use pharos_session::{LifecycleStore, lifecycle_store::NativeSessionBinding};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

pub(super) fn binding(store: &LifecycleStore, session: &str) -> Result<NativeSessionBinding, &'static str> {
    if let Some(record) = store.native_binding(session).map_err(|_| "storageUnavailable")? {
        return Ok(record);
    }
    let discovered = store.resolve_discovered_session(session).map_err(|_| "sourceAmbiguous")?.ok_or("sourceUnavailable")?;
    if discovered.agent != "codex" || discovered.machine_id != "local" || uuid::Uuid::parse_str(&discovered.native_id).is_err() { return Err("sourceUnsupported"); }
    let home = std::env::var_os("PHAROS_CODEX_HOME").map(PathBuf::from).or_else(||std::env::var_os("HOME").map(|v|PathBuf::from(v).join(".codex"))).ok_or("sourceUnavailable")?;
    let home = home.canonicalize().map_err(|_| "sourceUnavailable")?;
    let source = Path::new(&discovered.source_path).canonicalize().map_err(|_| "sourceUnavailable")?;
    if !(source.starts_with(home.join("sessions")) || source.starts_with(home.join("archived_sessions"))) { return Err("sourceMismatch"); }
    let cwd = Path::new(&discovered.cwd).canonicalize().map_err(|_| "sourceUnavailable")?;
    Ok(NativeSessionBinding {session_id:session.into(),provider:"codex".into(),native_id:discovered.native_id,home:home.to_string_lossy().into_owned(),source_path:source.to_string_lossy().into_owned(),cwd:cwd.to_string_lossy().into_owned()})
}

pub(super) fn binding_hash(binding: &NativeSessionBinding) -> String {
    let mut hash=Sha256::new();
    for value in [&binding.session_id,&binding.provider,&binding.native_id,&binding.home,&binding.source_path,&binding.cwd] { hash.update((value.len() as u64).to_be_bytes()); hash.update(value.as_bytes()); }
    hex::encode(hash.finalize())
}

pub(super) fn connect(binding: &NativeSessionBinding) -> Result<DaemonProxyAppServer, &'static str> {
    if binding.provider != "codex" || uuid::Uuid::parse_str(&binding.native_id).is_err() { return Err("sourceUnsupported"); }
    let home = Path::new(&binding.home).canonicalize().map_err(|_| "sourceUnavailable")?;
    let source = Path::new(&binding.source_path).canonicalize().map_err(|_| "sourceUnavailable")?;
    let cwd = Path::new(&binding.cwd).canonicalize().map_err(|_| "sourceUnavailable")?;
    if home != Path::new(&binding.home) || source != Path::new(&binding.source_path) || cwd != Path::new(&binding.cwd) || !(source.starts_with(home.join("sessions")) || source.starts_with(home.join("archived_sessions"))) { return Err("sourceMismatch"); }
    let exe = pharos_codex_adapter::resolve::resolve_codex_executable().map_err(|_| "daemonUnavailable")?;
    let env = [("CODEX_HOME".to_owned(), binding.home.clone())];
    let mut rpc = DaemonProxyAppServer::connect_existing_with_env(&exe,&env).map_err(|_| "daemonUnavailable")?;
    rpc.request(json!("pharos-init"),"initialize",json!({"clientInfo":{"name":"pharos","version":"1"},"capabilities":{"experimentalApi":true}})).map_err(|_| "daemonUnavailable")?;
    rpc.notify("initialized",json!({})).map_err(|_| "daemonUnavailable")?;
    verify(&mut rpc,binding)?;
    Ok(rpc)
}

/// Read-only identity probe; it does not resume a thread or determine ownership.
pub(super) fn verify_dormant_source(binding: &NativeSessionBinding) -> Result<(), &'static str> {
    if binding.provider != "codex" || !pharos_codex_adapter::codex::source_bound_version_supported() { return Err("unsupportedCodexVersion"); }
    let home = Path::new(&binding.home).canonicalize().map_err(|_| "sourceUnavailable")?;
    let source = Path::new(&binding.source_path).canonicalize().map_err(|_| "sourceUnavailable")?;
    let cwd = Path::new(&binding.cwd).canonicalize().map_err(|_| "sourceUnavailable")?;
    if home != Path::new(&binding.home) || source != Path::new(&binding.source_path) || cwd != Path::new(&binding.cwd)
        || !source.starts_with(home.join("sessions")) || uuid::Uuid::parse_str(&binding.native_id).is_err() { return Err("sourceMismatch"); }
    let exe = pharos_codex_adapter::resolve::resolve_codex_executable().map_err(|_| "sourceUnavailable")?;
    let env = [("CODEX_HOME".to_owned(), binding.home.clone())];
    let mut rpc = pharos_codex_adapter::StdioAppServer::connect_with_env_timeout(&exe, Some(&env), std::time::Duration::from_secs(5)).map_err(|_| "sourceUnavailable")?;
    let result = rpc.request(json!("pharos-source"), "thread/read", json!({"threadId":binding.native_id,"includeTurns":false}));
    rpc.close();
    let response = result.map_err(|_| "sourceUnavailable")?;
    verify_dormant_metadata(binding, &response)
}

fn verify_dormant_metadata(binding: &NativeSessionBinding, response: &Value) -> Result<(), &'static str> {
    let source = Path::new(&binding.source_path);
    let cwd = Path::new(&binding.cwd);
    let thread = response.get("thread").ok_or("sourceUnavailable")?;
    let matches_path = |key: &str, expected: &Path| thread.get(key).and_then(Value::as_str).and_then(|v| Path::new(v).canonicalize().ok()).as_deref() == Some(expected);
    if thread.get("id").and_then(Value::as_str) != Some(binding.native_id.as_str()) || !matches_path("path", source) || !matches_path("cwd", cwd) { return Err("sourceMismatch"); }
    Ok(())
}

fn verify(rpc: &mut dyn AppServerTransport, binding: &NativeSessionBinding) -> Result<(), &'static str> {
    let metadata = rpc.request(json!("pharos-read"),"thread/read",json!({"threadId":binding.native_id,"includeTurns":false})).map_err(|_| "sourceUnavailable")?;
    let thread = metadata.get("thread").ok_or("sourceUnavailable")?;
    let matches_path = |key: &str, expected: &str| thread.get(key).and_then(Value::as_str).and_then(|v|Path::new(v).canonicalize().ok()).as_deref()==Some(Path::new(expected));
    if thread.get("id").and_then(Value::as_str)!=Some(binding.native_id.as_str()) || !matches_path("path",&binding.source_path) || !matches_path("cwd",&binding.cwd) { return Err("sourceMismatch"); }
    let mut cursor:Option<String>=None;
    let mut found=false;
    for _ in 0..5 {
        let loaded=rpc.request(json!("pharos-loaded"),"thread/loaded/list",json!({"limit":100,"cursor":cursor})).map_err(|_| "daemonUnavailable")?;
        let ids=loaded.get("data").and_then(Value::as_array).ok_or("daemonUnavailable")?;
        if ids.iter().any(|id| id.as_str()==Some(binding.native_id.as_str())) { found=true;break; }
        cursor=match loaded.get("nextCursor") { None|Some(Value::Null)=>return Err("threadNotLoaded"), Some(Value::String(s)) if !s.is_empty() && s.len()<=4096=>Some(s.clone()), _=>return Err("daemonUnavailable") };
    }
    if !found { return Err("loadedListTruncated"); }
    let queue=rpc.request(json!("pharos-queue-list"),"thread/queue/list",json!({"threadId":binding.native_id,"limit":1})).map_err(|_| "queueUnavailable")?;
    if !queue.get("data").is_some_and(Value::is_array) { return Err("queueUnavailable"); }
    Ok(())
}

fn client_id(binding: &NativeSessionBinding, request_id: &str) -> String {
    let mut hash=Sha256::new(); hash.update(binding_hash(binding)); hash.update(request_id.as_bytes());
    hex::encode(hash.finalize())
}
pub(super) fn submit(rpc: &mut dyn AppServerTransport, binding: &NativeSessionBinding, text: &str, request_id: &str) -> Option<String> {
    let client_id=client_id(binding,request_id);
    let result=rpc.request(json!("pharos-queue-add"),"thread/queue/add",json!({"threadId":binding.native_id,"input":[{"type":"text","text":text}],"clientUserMessageId":client_id})).ok()?;
    if result.pointer("/queuedSubmission/clientUserMessageId").and_then(Value::as_str)!=Some(client_id.as_str()) { return None; }
    result.pointer("/queuedSubmission/id").and_then(Value::as_str).filter(|s|!s.is_empty() && s.len()<=256).map(str::to_owned)
}

pub(super) fn find_queued(rpc: &mut dyn AppServerTransport, binding: &NativeSessionBinding, request_id: &str) -> Option<String> {
    let expected=client_id(binding,request_id);
    let mut cursor:Option<String>=None;
    for _ in 0..5 {
        let result=rpc.request(json!("pharos-queue-reconcile"),"thread/queue/list",json!({"threadId":binding.native_id,"limit":100,"cursor":cursor})).ok()?;
        for item in result.get("data")?.as_array()? {
            if item.get("clientUserMessageId").and_then(Value::as_str)==Some(expected.as_str()) {
                return item.get("id").and_then(Value::as_str).filter(|s|!s.is_empty() && s.len()<=256).map(str::to_owned);
            }
        }
        cursor=match result.get("nextCursor") {Some(Value::String(s)) if !s.is_empty() && s.len()<=4096=>Some(s.clone()),_=>return None};
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use pharos_codex_adapter::RecordedAppServer;
    #[test]
    fn dormant_metadata_requires_same_native_source_and_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("rollout.jsonl"); std::fs::write(&source, "").unwrap();
        let source = source.canonicalize().unwrap(); let cwd = dir.path().canonicalize().unwrap();
        let binding = NativeSessionBinding {session_id:"s".into(), provider:"codex".into(), native_id:"native".into(), home:cwd.display().to_string(),source_path:source.display().to_string(),cwd:cwd.display().to_string()};
        assert!(verify_dormant_metadata(&binding, &json!({"thread":{"id":"native","path":source,"cwd":cwd}})).is_ok());
        assert_eq!(verify_dormant_metadata(&binding, &json!({"thread":{"id":"other","path":source,"cwd":cwd}})), Err("sourceMismatch"));
        assert_eq!(verify_dormant_metadata(&binding, &json!({"thread":{"id":"native","path":source,"cwd":source}})), Err("sourceMismatch"));
        assert_eq!(verify_dormant_metadata(&binding, &json!({"thread":{"id":"native","path":cwd,"cwd":cwd}})), Err("sourceMismatch"));
    }

    #[test]
    fn queue_requires_matching_loaded_source_and_supported_list() {
        let dir=tempfile::tempdir().unwrap();
        let source=dir.path().join("rollout.jsonl");std::fs::write(&source,"").unwrap();
        let source=source.canonicalize().unwrap();let cwd=dir.path().canonicalize().unwrap();
        let b=NativeSessionBinding{session_id:"s".into(),provider:"codex".into(),native_id:"native".into(),home:cwd.to_string_lossy().into(),source_path:source.to_string_lossy().into(),cwd:cwd.to_string_lossy().into()};
        let mut rpc=RecordedAppServer::new().respond("thread/read",json!({"thread":{"id":"native","path":source,"cwd":cwd}})).respond("thread/loaded/list",json!({"data":["native"]})).respond("thread/queue/list",json!({"data":[]})).respond("thread/queue/add",json!({"queuedSubmission":{"id":"accepted","clientUserMessageId":client_id(&b,"request")}}));
        verify(&mut rpc,&b).unwrap();
        assert_eq!(submit(&mut rpc,&b,"hello","request").as_deref(),Some("accepted"));
        assert_eq!(rpc.methods(),["thread/read","thread/loaded/list","thread/queue/list","thread/queue/add"]);
        let mut bad_ack=RecordedAppServer::new().respond("thread/queue/add",json!({"queuedSubmission":{"id":"accepted","clientUserMessageId":"wrong"}}));
        assert!(submit(&mut bad_ack,&b,"hello","request").is_none());
        let mut wrong=RecordedAppServer::new().respond("thread/read",json!({"thread":{"id":"other","path":source,"cwd":cwd}}));
        assert_eq!(verify(&mut wrong,&b),Err("sourceMismatch"));
        assert_eq!(wrong.methods(),["thread/read"]);
        let mut not_loaded=RecordedAppServer::new().respond("thread/read",json!({"thread":{"id":"native","path":source,"cwd":cwd}})).respond("thread/loaded/list",json!({"data":[]}));
        assert_eq!(verify(&mut not_loaded,&b),Err("threadNotLoaded"));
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
