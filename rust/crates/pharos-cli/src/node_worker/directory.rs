//! Explicit owner-selected directory publication; never scans local sessions.
#[path = "../../../pharos-http/src/node_directory_files.rs"]
mod directory_files;

use super::*;
use base64::Engine;
use ed25519_dalek::SigningKey;
use std::collections::HashMap;

pub(crate) fn run(args: Vec<String>) -> ExitCode {
    if args.as_slice() == ["--help"] {
        println!(
            "Explicitly share selected Sessions; this command never uploads an inventory.\n\npharos node-directory grant --device-file PATH --node-dir PATH --mapping-dir PRIVATE_DIR --owner-base LOOPBACK --owner-token-file PATH --session-id ID --name NAME --expires-at UNIX_SECONDS [--channel-id ID] [--provider-type NAME] [--project-ref ID]\npharos node-directory presence --device-file PATH --node-dir PATH --display-name NAME\npharos node-directory publish --device-file PATH --node-dir PATH --mapping-dir PRIVATE_DIR --session-ref REF --owner-base LOOPBACK --owner-token-file PATH\npharos node-directory unpublish --device-file PATH --node-dir PATH --mapping-dir PRIVATE_DIR --session-ref REF\npharos node-directory revoke --device-file PATH --node-dir PATH --mapping-dir PRIVATE_DIR --session-ref REF --revision REV\npharos node-directory import --device-file PATH --node-dir PATH --mapping-dir PRIVATE_DIR --from PRIVATE_FILE\n\nDevice, owner token and mapping files are private. A grant permits owner-only local session resolution; it does not grant session.send, session.cancel or HITL authority."
        );
        return ExitCode::SUCCESS;
    }
    match execute(args) {
        Ok(v) => {
            println!("{v}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("node-directory: {e}");
            ExitCode::FAILURE
        }
    }
}
fn execute(mut args: Vec<String>) -> Result<Value, &'static str> {
    if args.is_empty() {
        return Err("expected presence, publish or unpublish");
    }
    let operation = args.remove(0);
    let mut opts = HashMap::new();
    let mut it = args.into_iter();
    while let Some(k) = it.next() {
        if !k.starts_with("--") || opts.contains_key(&k) {
            return Err("invalid option");
        }
        let v = it.next().ok_or("missing option")?;
        opts.insert(k, v);
    }
    let get = |key: &str| {
        opts.get(key)
            .map(String::as_str)
            .filter(|x| !x.is_empty())
            .ok_or("missing option")
    };
    let allowed: &[&str] = match operation.as_str() {
        "presence" => &["--device-file", "--node-dir", "--display-name"],
        "grant" => &[
            "--device-file",
            "--node-dir",
            "--mapping-dir",
            "--owner-base",
            "--owner-token-file",
            "--session-id",
            "--name",
            "--channel-id",
            "--provider-type",
            "--project-ref",
            "--expires-at",
        ],
        "publish" => &[
            "--device-file",
            "--node-dir",
            "--mapping-dir",
            "--session-ref",
            "--owner-base",
            "--owner-token-file",
        ],
        "unpublish" => &[
            "--device-file",
            "--node-dir",
            "--mapping-dir",
            "--session-ref",
        ],
        "import" => &["--device-file", "--node-dir", "--mapping-dir", "--from"],
        "revoke" => &[
            "--device-file",
            "--node-dir",
            "--mapping-dir",
            "--session-ref",
            "--revision",
        ],
        _ => return Err("unknown operation"),
    };
    if opts.keys().any(|k| !allowed.contains(&k.as_str())) {
        return Err("unknown option");
    }
    let device = read_json(Path::new(get("--device-file")?))?;
    if device["bindingVersion"] != 1 {
        return Err("legacy enrollment; reverify or re-enroll");
    }
    let base = Url::parse(text(&device, "base")?).map_err(|_| "invalid server")?;
    let origin = Url::parse(text(&device, "origin")?).map_err(|_| "invalid origin")?;
    let host_header = server_origin(&base, &origin)?;
    let node_dir = Path::new(get("--node-dir")?);
    if !node_dir.is_absolute() {
        return Err("node directory must be absolute");
    }
    let identity = read_json(&node_dir.join("node-identity.json"))?;
    let bytes = private(&node_dir.join("signing.key"))?;
    let raw: [u8; 32] = bytes.try_into().map_err(|_| "invalid signing key")?;
    let signing = SigningKey::from_bytes(&raw);
    let public = signing.verifying_key();
    if identity["signingPublicKeyB64"]
        != base64::engine::general_purpose::STANDARD.encode(public.as_bytes())
        || identity["deviceId"] != device["localNodeId"]
        || device["nodeId"] != format!("ed25519:{}", hex::encode(public.as_bytes()))
    {
        return Err("enrollment identity mismatch");
    }
    let tenant = text(&device, "tenant")?;
    let node = text(&device, "nodeId")?;
    let local_id = text(&device, "localNodeId")?;
    let token = text(&device, "credential")?;
    let server =
        |method: &str, tail: &[&str], body: Option<Value>| -> Result<Value, &'static str> {
            let mut path = vec!["api", "v1", "tenants", tenant, "nodes", "me"];
            path.extend_from_slice(tail);
            http_with_host(method, &endpoint(&base, &path)?, token, Some(&origin.origin().ascii_serialization()), host_header.as_deref(), body, 30)
        };
    if operation == "import" {
        let bytes = private(Path::new(get("--from")?))?;
        let map: Value = serde_json::from_slice(&bytes).map_err(|_| "invalid mapping")?;
        let reference = text(&map, "sessionRef")?;
        if !directory_files::valid_ref(reference)
            || map["version"] != 1
            || map["serverOrigin"] != base.origin().ascii_serialization()
            || map["tenantId"] != tenant
            || map["serverNodeId"] != node
            || map["localNodeId"] != local_id
            || map["revision"]
                .as_u64()
                .filter(|x| *x > 0 && *x <= 9_007_199_254_740_991)
                .is_none()
        {
            return Err("mapping denied");
        }
        let directory = directory_files::Directory::open(Path::new(get("--mapping-dir")?))?;
        let _guard = directory.lock()?;
        directory.create(reference, &bytes)?;
        return Ok(json!({"sessionRef":reference,"revision":map["revision"]}));
    }
    // Revocation is a local CAS and remains available while the Server is offline.
    if operation == "revoke" {
        let directory = directory_files::Directory::open(Path::new(get("--mapping-dir")?))?;
        let reference = get("--session-ref")?;
        let _guard = directory.lock()?;
        let bytes = directory.read(reference)?;
        let mut map: Value = serde_json::from_slice(&bytes).map_err(|_| "invalid mapping")?;
        let revision = get("--revision")?
            .parse::<u64>()
            .map_err(|_| "invalid revision")?;
        if revision == 0
            || revision >= 9_007_199_254_740_991
            || map["revision"] != revision
            || map["sessionRef"] != reference
            || map["serverOrigin"] != base.origin().ascii_serialization()
            || map["tenantId"] != tenant
            || map["serverNodeId"] != node
            || map["localNodeId"] != local_id
            || map["enabled"] != true
        {
            return Err("mapping changed or denied");
        }
        map["enabled"] = json!(false);
        map["revision"] = json!(revision + 1);
        directory.replace(reference, &bytes, map.to_string().as_bytes())?;
        return Ok(json!({"sessionRef":reference,"revision":revision + 1,"enabled":false}));
    }
    let active = server("GET", &[], None)?;
    if active["status"] != "active" || active["nodeId"] != node || active["localNodeId"] != local_id
    {
        return Err("enrollment not active or identity mismatch");
    }
    if operation == "presence" {
        let display = get("--display-name")?;
        if display.len() > 200 || display.chars().any(char::is_control) {
            return Err("invalid display name");
        }
        return server("PUT", &["presence"], Some(json!({"displayName":display})));
    }
    if operation == "grant" {
        let session = get("--session-id")?;
        let name = get("--name")?;
        if name.len() > 200 || name.chars().any(char::is_control) || name.contains(['/', '\\']) {
            return Err("invalid public name");
        }
        let expiry = get("--expires-at")?
            .parse::<u64>()
            .map_err(|_| "invalid expiry")?;
        if expiry <= now() {
            return Err("grant expired");
        }
        verify_owner(
            get("--owner-base")?,
            Path::new(get("--owner-token-file")?),
            local_id,
            session,
        )?;
        if read_json(Path::new(get("--device-file")?))? != device {
            return Err("device file changed");
        }
        #[cfg(unix)]
        let reference = {
            let mut random = [0u8; 24];
            File::open("/dev/urandom")
                .and_then(|mut f| f.read_exact(&mut random))
                .map_err(|_| "cannot create opaque reference")?;
            hex::encode(random)
        };
        #[cfg(windows)]
        let reference = {
            use sha2::{Digest, Sha256};
            // Two independently generated UUIDs supply more than 192 random bits.
            let mut digest = Sha256::new();
            digest.update(uuid::Uuid::new_v4().as_bytes());
            digest.update(uuid::Uuid::new_v4().as_bytes());
            hex::encode(&digest.finalize()[..24])
        };
        let channels = opts
            .get("--channel-id")
            .map(|s| vec![s.clone()])
            .unwrap_or_default();
        let doc = json!({"version":1,"serverOrigin":base.origin().ascii_serialization(),"tenantId":tenant,"serverNodeId":node,"localNodeId":local_id,"sessionRef":reference,"sessionId":session,"revision":1,"expiresAt":expiry,"enabled":true,"allowedOperations":["session.open"],"name":name,"providerType":opts.get("--provider-type"),"projectRef":opts.get("--project-ref"),"channelIds":channels});
        let directory = directory_files::Directory::open(Path::new(get("--mapping-dir")?))?;
        let _guard = directory.lock()?;
        directory.create(&reference, doc.to_string().as_bytes())?;
        return Ok(json!({"sessionRef":reference,"revision":1}));
    }
    let directory = directory_files::Directory::open(Path::new(get("--mapping-dir")?))?;
    let reference = get("--session-ref")?;
    let _guard = directory.lock()?;
    let bytes = directory.read(reference)?;
    let map: Value = serde_json::from_slice(&bytes).map_err(|_| "invalid mapping")?;
    let now = now();
    if map["version"] != 1
        || map["serverOrigin"] != base.origin().ascii_serialization()
        || map["tenantId"] != tenant
        || map["serverNodeId"] != node
        || map["localNodeId"] != local_id
        || map["revision"]
            .as_u64()
            .filter(|x| *x > 0 && *x <= 9_007_199_254_740_991)
            .is_none()
    {
        return Err("mapping denied");
    }
    let opaque = text(&map, "sessionRef")?;
    if !directory_files::valid_ref(opaque) || opaque != reference {
        return Err("invalid opaque session reference");
    }
    if operation == "unpublish" {
        return server("DELETE", &["sessions", opaque], None);
    }
    if map["enabled"] != true
        || map["expiresAt"].as_u64().filter(|x| *x > now).is_none()
        || map["allowedOperations"] != json!(["session.open"])
    {
        return Err("mapping denied");
    }
    let session = text(&map, "sessionId")?;
    verify_owner(
        get("--owner-base")?,
        Path::new(get("--owner-token-file")?),
        local_id,
        session,
    )?;
    // Re-read the exact mapping and device after owner checks before publishing.
    if directory.read(reference)? != bytes || read_json(Path::new(get("--device-file")?))? != device
    {
        return Err("mapping changed");
    }
    let name = text(&map, "name")?;
    if name.contains(['/', '\\']) {
        return Err("invalid public name");
    }
    if map["providerType"]
        .as_str()
        .is_some_and(|s| s.contains(['/', '\\']))
    {
        return Err("invalid provider metadata");
    }
    if !map["channelIds"].is_array()
        || !(map["providerType"].is_null() || map["providerType"].is_string())
        || !(map["projectRef"].is_null() || map["projectRef"].is_string())
    {
        return Err("invalid public metadata");
    }
    server(
        "PUT",
        &["sessions", opaque],
        Some(
            json!({"name":name,"providerType":map["providerType"],"projectRef":map["projectRef"],"channelIds":map["channelIds"]}),
        ),
    )
}

fn verify_owner(
    base: &str,
    token_path: &Path,
    local_id: &str,
    session: &str,
) -> Result<(), &'static str> {
    let owner = Url::parse(base).map_err(|_| "invalid owner")?;
    if owner.scheme() != "http"
        || !matches!(owner.host_str(), Some("localhost" | "127.0.0.1" | "::1"))
        || !owner.username().is_empty()
        || owner.password().is_some()
        || owner.query().is_some()
        || owner.fragment().is_some()
    {
        return Err("owner must be loopback");
    }
    let bytes = private(token_path)?;
    let token = std::str::from_utf8(&bytes)
        .map_err(|_| "invalid owner token")?
        .trim();
    let hosts = http(
        "GET",
        &endpoint(&owner, &["api", "v1", "hosts"])?,
        token,
        None,
        None,
        30,
    )?;
    if !hosts["hosts"].as_array().is_some_and(|h| {
        h.iter()
            .any(|v| v["hostId"] == local_id && v["isThisHost"] == true)
    }) {
        return Err("owner identity mismatch");
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(45);
    let mut snapshot: Option<String> = None;
    let mut cursor: Option<String> = None;
    let mut seen = std::collections::HashSet::new();
    let mut found = false;
    for _ in 0..1000 {
        if std::time::Instant::now() >= deadline {
            return Err("owner inventory deadline exceeded");
        }
        let mut url = endpoint(&owner, &["api", "v1", "machines", local_id, "sessions"])?;
        {
            let mut query = url.query_pairs_mut();
            query.append_pair("archived", "include");
            query.append_pair("limit", "20");
            if let Some(c) = &cursor {
                query.append_pair("cursor", c);
            }
        }
        let page = http("GET", &url, token, None, None, 5)?;
        if page["machineId"] != local_id {
            return Err("owner inventory identity mismatch");
        }
        let id = text(&page, "snapshotId")?;
        if snapshot.as_deref().is_some_and(|previous| previous != id) {
            return Err("owner inventory snapshot changed");
        }
        if snapshot.is_none() {
            snapshot = Some(id.to_owned());
        }
        let items = page["sessions"]
            .as_array()
            .ok_or("invalid owner inventory")?;
        if items
            .iter()
            .any(|s| s["sessionId"] == session && s["machineId"] == local_id)
        {
            found = true;
            break;
        }
        match page.get("nextCursor") {
            Some(Value::Null) => break,
            Some(Value::String(next))
                if !next.is_empty() && next.len() <= 512 && seen.insert(next.clone()) =>
            {
                cursor = Some(next.clone())
            }
            _ => return Err("invalid owner inventory cursor"),
        }
    }
    if !found {
        return Err("session not present in bounded owner inventory");
    }
    let actual = http(
        "GET",
        &endpoint(&owner, &["api", "v1", "sessions", session])?,
        token,
        None,
        None,
        30,
    )?;
    if actual["sessionId"] != session {
        return Err("session identity mismatch");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{net::TcpListener, sync::mpsc};
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    fn private_write(path: &Path, bytes: &[u8]) {
        #[cfg(unix)]
        {
            fs::write(path, bytes).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
        }
        #[cfg(windows)]
        pharos_platform::create_private_file(path).unwrap().write_all(bytes).unwrap();
    }
    #[test]
    fn explicit_publication_uses_distinct_ids_and_never_sends_local_session() { publication(false); }
    #[test]
    fn split_loopback_public_origin_sends_public_host_and_origin() { publication(true); }
    fn publication(split: bool) {
        let dir = tempfile::tempdir().unwrap();
        let node_dir = dir.path().join("node");
        #[cfg(unix)]
        fs::create_dir(&node_dir).unwrap();
        #[cfg(windows)]
        pharos_platform::create_private_dir(&node_dir).unwrap();
        let key = SigningKey::from_bytes(&[7; 32]);
        let node = format!("ed25519:{}", hex::encode(key.verifying_key().as_bytes()));
        private_write(&node_dir.join("signing.key"), &[7; 32]);
        private_write(&node_dir.join("node-identity.json"),json!({"deviceId":"local-uuid","signingPublicKeyB64":base64::engine::general_purpose::STANDARD.encode(key.verifying_key().as_bytes())}).to_string().as_bytes());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let (tx, rx) = mpsc::channel();
        let expected = node.clone();
        let peer = thread::spawn(move || {
            for _ in 0..19 {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut data = Vec::new();
                let mut buf = [0; 4096];
                loop {
                    let n = stream.read(&mut buf).unwrap();
                    if n == 0 {
                        break;
                    }
                    data.extend_from_slice(&buf[..n]);
                    if let Some(pos) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                        let h = String::from_utf8_lossy(&data[..pos]);
                        let len = h
                            .lines()
                            .find_map(|l| {
                                l.split_once(':')
                                    .filter(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                                    .and_then(|(_, v)| v.trim().parse::<usize>().ok())
                            })
                            .unwrap_or(0);
                        if data.len() >= pos + 4 + len {
                            break;
                        }
                    }
                }
                let request = String::from_utf8(data).unwrap();
                let first = request.lines().next().unwrap();
                if split && first.contains("/api/v1/tenants/") {
                    let headers = request.split("\r\n\r\n").next().unwrap().to_ascii_lowercase();
                    assert!(headers.lines().any(|h| h == "host: node.example.test"));
                    assert!(headers.lines().any(|h| h == "origin: https://node.example.test"));
                }
                let body = if first.contains("/nodes/me HTTP/") {
                    json!({"status":"active","nodeId":expected,"localNodeId":"local-uuid"})
                } else if first.contains("/api/v1/hosts ") {
                    json!({"hosts":[{"hostId":"local-uuid","isThisHost":true}]})
                } else if first.contains("/api/v1/machines/local-uuid/sessions?") {
                    if first.contains("cursor=") { json!({"machineId":"local-uuid","snapshotId":"snapshot","nextCursor":null,"sessions":[{"sessionId":"private-session-id","machineId":"local-uuid"}]}) }
                    else {json!({"machineId":"local-uuid","snapshotId":"snapshot","nextCursor":"snapshot:20","sessions":[{"sessionId":"other","machineId":"local-uuid"}]})}
                } else if first.contains("/api/v1/sessions/") {
                    json!({"sessionId":"private-session-id"})
                } else {
                    json!({"ok":true})
                }
                .to_string();
                tx.send(request).unwrap();
                write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
            }
        });
        let device = dir.path().join("device");
        let token = dir.path().join("token");
        let mapping = dir.path().join("mappings");
        #[cfg(unix)]
        {
            std::fs::create_dir(&mapping).unwrap();
            std::fs::set_permissions(&mapping, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        #[cfg(windows)]
        pharos_platform::create_private_dir(&mapping).unwrap();
        private_write(&device,json!({"bindingVersion":1,"base":base,"origin":if split {"https://node.example.test/"} else {&base},"tenant":"tenant","nodeId":node,"localNodeId":"local-uuid","credential":"synthetic-node-secret"}).to_string().as_bytes());
        private_write(&token, b"synthetic-owner-secret");
        let common = vec![
            "--device-file".to_string(),
            device.display().to_string(),
            "--node-dir".into(),
            node_dir.display().to_string(),
        ];
        let mut grant = vec!["grant".to_string()];
        grant.extend(common.clone());
        grant.extend([
            "--mapping-dir".into(),
            mapping.display().to_string(),
            "--owner-base".into(),
            base.clone(),
            "--owner-token-file".into(),
            token.display().to_string(),
            "--session-id".into(),
            "private-session-id".into(),
            "--name".into(),
            "Synthetic".into(),
            "--channel-id".into(),
            "channel".into(),
            "--expires-at".into(),
            (now() + 300).to_string(),
        ]);
        let mut remote = grant.clone();
        let index = remote.iter().position(|v| v == "--session-id").unwrap() + 1;
        remote[index] = "remote-session-id".into();
        assert!(execute(remote).is_err());
        assert_eq!(std::fs::read_dir(&mapping).unwrap().count(), 0);
        let created = execute(grant).unwrap();
        let opaque = created["sessionRef"].as_str().unwrap();
        assert_ne!(opaque, "private-session-id");
        let mut presence = vec!["presence".to_string()];
        presence.extend(common.clone());
        presence.extend(["--display-name".into(), "Synthetic Node".into()]);
        execute(presence).unwrap();
        let mut publish = vec!["publish".to_string()];
        publish.extend(common.clone());
        publish.extend([
            "--mapping-dir".into(),
            mapping.display().to_string(),
            "--session-ref".into(),
            opaque.into(),
            "--owner-base".into(),
            base.clone(),
            "--owner-token-file".into(),
            token.display().to_string(),
        ]);
        execute(publish).unwrap();
        let mut unpublish = vec!["unpublish".to_string()];
        unpublish.extend(common);
        unpublish.extend([
            "--mapping-dir".into(),
            mapping.display().to_string(),
            "--session-ref".into(),
            opaque.into(),
        ]);
        execute(unpublish).unwrap();
        let mut revoke = vec!["revoke".to_string()];
        revoke.extend([
            "--device-file".into(),
            device.display().to_string(),
            "--node-dir".into(),
            node_dir.display().to_string(),
            "--mapping-dir".into(),
            mapping.display().to_string(),
            "--session-ref".into(),
            opaque.into(),
            "--revision".into(),
            "1".into(),
        ]);
        assert_eq!(execute(revoke.clone()).unwrap()["revision"], 2);
        assert!(execute(revoke).is_err());
        let saved = read_json(&mapping.join(opaque)).unwrap();
        assert_eq!(saved["enabled"], false);
        assert_eq!(saved["revision"], 2);
        let requests: Vec<_> = (0..19).map(|_| rx.recv().unwrap()).collect();
        assert!(
            !requests
                .iter()
                .any(|r| r.starts_with("GET /api/v1/sessions/remote-session-id"))
        );
        let published = requests
            .iter()
            .find(|r| r.starts_with("PUT ") && r.contains("/nodes/me/sessions/"))
            .unwrap();
        let body = published.split_once("\r\n\r\n").unwrap().1;
        assert!(!body.contains("private-session-id"));
        assert!(!body.contains("synthetic-owner-secret"));
        assert!(!body.contains(&node_dir.display().to_string()));
        assert!(published.contains(opaque));
        assert!(
            requests
                .iter()
                .any(|r| r.starts_with("DELETE ") && r.contains(opaque))
        );
        peer.join().unwrap();
    }
}
