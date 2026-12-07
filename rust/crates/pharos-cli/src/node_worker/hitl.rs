//! Independent explicitly configured native HITL outbound worker.
use super::*;

struct HitlWorker {
    grant_path: PathBuf,
    owner: Url,
    owner_token: PathBuf,
    base: Url,
    origin: String,
    host_header: Option<String>,
    journal: PathBuf,
    token: String,
    tenant: String,
    node: String,
    #[cfg(unix)]
    _lock: File,
    #[cfg(windows)]
    durable: durable::Journal,
}
impl HitlWorker {
    fn open(
        device_path: &Path,
        grant_path: &Path,
        owner: &str,
        owner_token: &Path,
        dir: &Path,
    ) -> Result<Self, &'static str> {
        let device = read_json(device_path)?;
        let base = Url::parse(text(&device, "base")?).map_err(|_| "invalid server")?;
        let origin = Url::parse(text(&device, "origin")?).map_err(|_| "invalid origin")?;
        let host_header = server_origin(&base, &origin)?;
        let owner = Url::parse(owner).map_err(|_| "invalid owner")?;
        if owner.scheme() != "http"
            || !matches!(owner.host_str(), Some("127.0.0.1" | "::1" | "localhost"))
            || !owner.username().is_empty()
            || owner.password().is_some()
            || owner.query().is_some()
            || owner.fragment().is_some()
        {
            return Err("owner must be loopback");
        }
        if !dir.is_absolute() {
            return Err("journal must be absolute");
        }
        #[cfg(unix)]
        let m = fs::symlink_metadata(dir).map_err(|_| "journal unavailable")?;
        #[cfg(unix)]
        if !m.is_dir()
            || m.file_type().is_symlink()
            || m.uid() != unsafe { libc::geteuid() }
            || m.mode() & 0o077 != 0
        {
            return Err("insecure journal");
        }
        #[cfg(unix)]
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(dir.join("hitl-worker.lock"))
            .map_err(|_| "lock unavailable")?;
        #[cfg(unix)]
        let m = lock.metadata().map_err(|_| "lock unavailable")?;
        #[cfg(unix)]
        if !m.is_file()
            || m.uid() != unsafe { libc::geteuid() }
            || m.mode() & 0o077 != 0
            || m.nlink() != 1
            || unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0
        {
            return Err("worker locked");
        }
        let token = text(&device, "credential")?.to_owned();
        let tenant = text(&device, "tenant")?.to_owned();
        let node = text(&device, "nodeId")?.to_owned();
        if !safe_id(&tenant) {
            return Err("invalid tenant");
        }
        #[cfg(windows)]
        let durable = durable::Journal::open(dir, "hitl.sqlite3", "hitl-worker.lock", Some("hitl-"), &format!("hitl:{tenant}:{node}"))?;
        Ok(Self {
            grant_path: grant_path.into(),
            owner,
            owner_token: owner_token.into(),
            origin: origin.origin().ascii_serialization(),
            host_header,
            base,
            journal: dir.into(),
            token,
            tenant,
            node,
            #[cfg(unix)]
            _lock: lock,
            #[cfg(windows)]
            durable,
        })
    }
    fn server(&self, tail: &[&str], body: Value) -> Result<Value, &'static str> {
        let mut path = vec!["api", "v1", "tenants", &self.tenant, "nodes", "me"];
        path.extend_from_slice(tail);
        http_with_host(
            "POST",
            &endpoint(&self.base, &path)?,
            &self.token,
            Some(&self.origin),
            self.host_header.as_deref(),
            if matches!(tail, ["hitl", "claim"] | ["hitl", "read", "claim"]) {
                None
            } else {
                Some(body)
            },
            30,
        )
    }
    fn owner(&self, body: Value) -> Result<Value, &'static str> {
        let raw = private(&self.owner_token)?;
        let token = std::str::from_utf8(&raw)
            .map_err(|_| "invalid owner token")?
            .trim();
        if token.is_empty() {
            return Err("invalid owner token");
        }
        http(
            "POST",
            &endpoint(&self.owner, &["api", "v1", "node", "hitl", "bridge"])?,
            token,
            None,
            Some(body),
            60,
        )
    }
    #[cfg(unix)]
    fn save(&self, op: &str, j: &Value) -> Result<(), &'static str> {
        if !safe_id(op) {
            return Err("invalid operation");
        }
        let temp = self.journal.join(format!(".hitl-{op}.tmp"));
        let target = self.journal.join(format!("hitl-{op}.json"));
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&temp)
            .map_err(|_| "journal write blocked")?;
        f.write_all(&serde_json::to_vec(j).map_err(|_| "journal encoding")?)
            .and_then(|_| f.sync_all())
            .map_err(|_| "journal sync")?;
        fs::rename(temp, target).map_err(|_| "journal rename")?;
        File::open(&self.journal)
            .and_then(|d| d.sync_all())
            .map_err(|_| "journal sync")
    }
    #[cfg(windows)]
    fn save(&self, op: &str, j: &Value) -> Result<(), &'static str> {
        if !safe_id(op) { return Err("invalid operation"); }
        self.durable.put_durable(op, j)
    }
    fn journal_list(&self) -> Result<Vec<Value>, &'static str> {
        #[cfg(windows)] { self.durable.list().map(|records| records.into_iter().map(|(_, v)| v).collect()) }
        #[cfg(unix)] {
            let mut values = Vec::new();
            for entry in fs::read_dir(&self.journal).map_err(|_| "journal unavailable")? {
                let path = entry.map_err(|_| "journal unavailable")?.path();
                if path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("hitl-") && n.ends_with(".json")) { values.push(read_json(&path)?); }
            }
            Ok(values)
        }
    }
    fn binding(&self, c: &Value, g: &Value) -> Result<Value, &'static str> {
        let fields = [
            ("tenantId", "tenant"),
            ("channelId", "channel"),
            ("nodeId", "nodeId"),
            ("sessionRef", "sessionRef"),
            ("grantId", "grantId"),
            ("grantRevision", "revision"),
            ("humanId", "ownerPrincipal"),
        ];
        if fields.iter().any(|(a, b)| c[*a] != g[*b])
            || c["tenantId"] != self.tenant
            || c["nodeId"] != self.node
            || g["enabled"] != true
            || g["expiresAt"].as_u64().filter(|n| *n > now()).is_none()
            || c["expiresAt"].as_u64().filter(|n| *n > now()).is_none()
            || c["leaseExpiresAt"]
                .as_u64()
                .filter(|n| *n > now())
                .is_none()
            || c["leaseEpoch"].as_u64().filter(|n| *n > 0).is_none()
            || !safe_id(text(c, "operationId")?)
            || !matches!(c["kind"].as_str(), Some("approval" | "question"))
        {
            return Err("command scope rejected");
        }
        let transit = match c.get("transitMode") {
            None => "hitl.server_durable_transit",
            Some(Value::String(mode)) if mode == "serverDurable" => "hitl.server_durable_transit",
            Some(Value::String(mode)) if mode == "ephemeral" => "hitl.server_ephemeral_transit",
            _ => return Err("invalid transit mode"),
        };
        if !["hitl.read", "hitl.answer", transit].iter().all(|cap| {
            g["capabilities"]
                .as_array()
                .is_some_and(|v| v.iter().any(|x| x == cap))
        }) {
            return Err("grant rejected");
        }
        Ok(
            json!({"tenant":g["tenant"],"channel":g["channel"],"nodeId":g["nodeId"],"sessionRef":g["sessionRef"],"grantId":g["grantId"],"revision":g["revision"],"ownerPrincipal":g["ownerPrincipal"]}),
        )
    }
    fn finish(&self, c: &Value, binding: &Value) -> Result<(), &'static str> {
        let op = text(c, "operationId")?;
        let status=self.owner(json!({"binding":binding,"action":"status","kind":c["kind"],"interactionId":c["interactionId"],"operationId":op}))
            .ok().and_then(|v|v["status"].as_str().map(str::to_owned)).unwrap_or_else(||"unknown".into());
        let status = match status.as_str() {
            "acknowledged" | "sentUnconfirmed" | "withdrawn" | "rejected" => status.as_str(),
            _ => "unknown",
        };
        self.server(
            &["hitl", op, "receipt"],
            json!({"leaseEpoch":c["leaseEpoch"],"status":status}),
        )?;
        // Keep receipt only; remove sensitive answer from the private journal.
        self.save(
            op,
            &json!({"state":"reported","operationId":op,"status":status}),
        )
    }
    // Explicit hitl.read permits a one-shot transfer of the selected card.
    // Only typed decision context is copied; never log or persist this response.
    fn read_once(&self, g: &Value, binding: &Value) -> Result<(), &'static str> {
        let response = self.server(&["hitl", "read", "claim"], json!({}))?;
        let c = &response["request"];
        if c.is_null() {
            return Ok(());
        }
        let fields = [
            ("tenantId", "tenant"),
            ("channelId", "channel"),
            ("nodeId", "nodeId"),
            ("sessionRef", "sessionRef"),
            ("grantId", "grantId"),
            ("grantRevision", "revision"),
            ("humanId", "ownerPrincipal"),
        ];
        if fields.iter().any(|(a, b)| c[*a] != g[*b])
            || c["tenantId"] != self.tenant
            || c["nodeId"] != self.node
            || c["expiresAt"].as_u64().filter(|n| *n > now()).is_none()
            || c["epoch"].as_u64().filter(|n| *n > 0).is_none()
            || !matches!(c["kind"].as_str(), Some("approval" | "question"))
        {
            return Err("read scope rejected");
        }
        let request = text(c, "requestId")?;
        if !safe_id(request) {
            return Err("invalid read request");
        }
        let inspected = self.owner(json!({"binding":binding,"action":"inspect","kind":c["kind"],"interactionId":c["interactionId"]}))?;
        let card = &inspected["card"]["card"];
        if card["revision"] != c["revision"] || card["fingerprint"] != c["fingerprint"] {
            return Err("read card stale");
        }
        if card["state"] != "pending"
            || card["withdrawn"] != false
            || card["deliveryState"] != "pending"
        {
            return Err("read card is not answerable");
        }
        let mut safe = json!({"kind":c["kind"],"interactionId":c["interactionId"],"revision":c["revision"],"fingerprint":c["fingerprint"],"state":card["state"],"deliveryState":card["deliveryState"],"withdrawn":card["withdrawn"],"expiresAt":card["expiresAt"]});
        let out = safe.as_object_mut().ok_or("invalid card")?;
        match c["kind"].as_str() {
            Some("approval") => {
                if !matches!(
                    card["kind"]["type"].as_str(),
                    Some("toolPermission" | "structuredQuestionnaire")
                ) {
                    return Err("unsupported approval card");
                }
                out.insert("context".into(), card["kind"].clone());
                out.insert("availableChoices".into(), card["availableChoices"].clone());
            }
            Some("question") => {
                if !card["questions"].is_array() || card["answerable"] != true {
                    return Err("unsupported question card");
                }
                out.insert("context".into(), json!({"type":"question", "title":card["title"], "intent":card["intent"], "questions":card["questions"], "isBlocking":card["isBlocking"]}));
            }
            _ => return Err("unsupported card"),
        }
        if serde_json::to_vec(&safe).map_err(|_| "invalid card")?.len() > 15 * 1024 {
            return Err("card too large");
        }
        self.server(
            &["hitl", "read", request, "response"],
            json!({"epoch":c["epoch"],"card":safe}),
        )?;
        Ok(())
    }
    fn step(&self) -> Result<(), &'static str> {
        for j in self.journal_list()? {
            if j["state"] == "expired_unknown" {
                return Err("expired command outcome unresolved");
            }
            if j["state"] == "reported" {
                continue;
            }
            let c = &j["command"];
            let binding = &j["binding"];
            // A lost start or provider response never authorizes another dispatch.
            let state = self.server(
                &["hitl", text(c, "operationId")?, "status"],
                json!({"leaseEpoch":c["leaseEpoch"]}),
            );
            if state.as_ref().ok().is_some_and(|s| {
                s["leaseEpoch"] == c["leaseEpoch"]
                    && (s["state"] == "started" || s["state"] == "unknown")
            }) {
                self.finish(c, binding)?;
            } else if let Some(status) = state
                .as_ref()
                .ok()
                .filter(|s| s["leaseEpoch"] == c["leaseEpoch"])
                .and_then(|s| s["state"].as_str())
                .filter(|s| {
                    matches!(
                        *s,
                        "acknowledged" | "sentUnconfirmed" | "withdrawn" | "rejected"
                    ) || (*s == "not_sent" && c["transitMode"] == "ephemeral")
                })
            {
                self.save(
                    text(c, "operationId")?,
                    &json!({"state":"reported","operationId":c["operationId"],"status":status}),
                )?;
            } else if c["expiresAt"]
                .as_u64()
                .is_some_and(|expiry| expiry <= now())
            {
                self.save(
                    text(c, "operationId")?,
                    &json!({"state":"expired_unknown","operationId":c["operationId"]}),
                )?;
                return Err("expired command outcome unresolved");
            } else {
                return Err("start outcome unresolved; no redispatch");
            }
        }
        let g = read_json(&self.grant_path)?;
        if g["tenant"] != self.tenant
            || g["nodeId"] != self.node
            || g["enabled"] != true
            || g["expiresAt"].as_u64().filter(|n| *n > now()).is_none()
        {
            return Err("grant rejected");
        }
        let grant_id = text(&g, "grantId")?;
        let binding = json!({"tenant":g["tenant"],"channel":g["channel"],"nodeId":g["nodeId"],"sessionRef":g["sessionRef"],"grantId":grant_id,"revision":g["revision"],"ownerPrincipal":g["ownerPrincipal"]});
        let refs = self.owner(json!({"binding":binding,"action":"references"}))?;
        let cards = refs["cards"].as_array().ok_or("invalid references")?;
        let grant_url = endpoint(
            &self.base,
            &[
                "api",
                "v1",
                "tenants",
                &self.tenant,
                "nodes",
                "me",
                "hitl-grants",
                grant_id,
            ],
        )?;
        http(
            "PUT",
            &grant_url,
            &self.token,
            None,
            Some(
                json!({"revision":g["revision"],"channelId":g["channel"],"sessionRef":g["sessionRef"],"expiresAt":g["expiresAt"],"enabled":true,"allowedOperations":g["capabilities"]}),
            ),
            30,
        )?;
        for card in cards {
            self.server(&["hitl-cards"],json!({"grantId":grant_id,"grantRevision":g["revision"],"channelId":g["channel"],"sessionRef":g["sessionRef"],"kind":card["kind"],"interactionId":card["id"],"revision":card["revision"],"fingerprint":card["fingerprint"]}))?;
        }
        // The optional read router may be absent until the hosted side is enabled.
        let _ = self.read_once(&g, &binding);
        let claim = self.server(&["hitl", "claim"], json!({}))?;
        let c = &claim["command"];
        if c.is_null() {
            return Ok(());
        }
        let b = self.binding(c, &g)?;
        let op = text(c, "operationId")?;
        let mut answer = c["answer"].as_object().cloned().ok_or("invalid answer")?;
        if c["transitMode"] == "ephemeral" && answer.get("notes").is_some_and(|v| !v.is_null()) {
            return Err("notes are not permitted for ephemeral answers");
        }
        // Restart never replays a decision, so the durable command needs only
        // correlation metadata. Keep the answer exclusively in this process.
        // Whitelist metadata rather than copying arbitrary command fields: a
        // future transport extension must never accidentally journal values.
        let mut journal_command = serde_json::Map::new();
        for key in [
            "operationId",
            "leaseEpoch",
            "expiresAt",
            "kind",
            "interactionId",
            "revision",
            "fingerprint",
            "transitMode",
        ] {
            if let Some(value) = c.get(key) {
                journal_command.insert(key.to_owned(), value.clone());
            }
        }
        let journal_command = Value::Object(journal_command);
        self.save(
            op,
            &json!({"state":"prepared","command":journal_command,"binding":b}),
        )?;
        if read_json(&self.grant_path)? != g || self.binding(c, &g)? != b {
            return Err("grant changed before start");
        }
        let started = self.server(
            &["hitl", op, "start"],
            json!({"leaseEpoch":c["leaseEpoch"]}),
        )?;
        if started["state"] != "started" || started["leaseEpoch"] != c["leaseEpoch"] {
            return Err("start uncertain");
        }
        self.save(
            op,
            &json!({"state":"started","command":journal_command,"binding":b}),
        )?;
        if read_json(&self.grant_path)? != g || self.binding(c, &g)? != b {
            return Err("grant changed before answer");
        }
        answer.insert("revision".into(), c["revision"].clone());
        answer.insert("fingerprint".into(), c["fingerprint"].clone());
        answer.insert("operationId".into(), c["operationId"].clone());
        if c["kind"] == "approval" {
            answer.insert("approvalId".into(), c["interactionId"].clone());
        }
        let _ = self.owner(json!({"binding":b,"action":"answer","kind":c["kind"],"interactionId":c["interactionId"],"transitMode":c.get("transitMode").cloned().unwrap_or(json!("serverDurable")),"answer":answer}));
        self.finish(c, &b)
    }
}
pub(crate) fn run(args: Vec<String>) -> ExitCode {
    if args.as_slice() == ["--help"] {
        println!(
            "node-hitl-worker --device-file PATH --grant-file PATH --owner-base URL --owner-token-file PATH --journal-dir PATH [--once]\n\nThe explicit hitl.read grant permits the selected approval or question content to pass temporarily through the Server when its owner requests it. The answer, server_durable_transit, and server_ephemeral_transit capabilities are separate and explicitly granted. Use a private grant and journal directory."
        );
        return ExitCode::SUCCESS;
    }
    let result = (|| -> Result<(), &'static str> {
        let mut device = None;
        let mut grant = None;
        let mut owner = None;
        let mut token = None;
        let mut journal = None;
        let mut once = false;
        let mut it = args.iter();
        while let Some(a) = it.next() {
            match a.as_str() {
                "--device-file" if device.is_none() => device = it.next(),
                "--grant-file" if grant.is_none() => grant = it.next(),
                "--owner-base" if owner.is_none() => owner = it.next(),
                "--owner-token-file" if token.is_none() => token = it.next(),
                "--journal-dir" if journal.is_none() => journal = it.next(),
                "--once" if !once => once = true,
                _ => return Err("invalid arguments"),
            }
        }
        let worker = HitlWorker::open(
            Path::new(device.ok_or("device required")?),
            Path::new(grant.ok_or("grant required")?),
            owner.ok_or("owner required")?,
            Path::new(token.ok_or("owner token required")?),
            Path::new(journal.ok_or("journal required")?),
        )?;
        loop {
            worker.step()?;
            if once {
                break;
            }
            thread::sleep(Duration::from_secs(3));
        }
        Ok(())
    })();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("node-hitl-worker: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{net::TcpListener, os::unix::fs::PermissionsExt, sync::mpsc};

    fn private_write(path: &Path, data: &str) {
        fs::write(path, data).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }
    fn peer(
        responses: Vec<&'static str>,
    ) -> (String, mpsc::Receiver<String>, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let (tx, rx) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            for body in responses {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut data = Vec::new();
                let mut buf = [0u8; 4096];
                loop {
                    let n = stream.read(&mut buf).unwrap();
                    if n == 0 {
                        break;
                    }
                    data.extend_from_slice(&buf[..n]);
                    if let Some(pos) = data.windows(4).position(|x| x == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&data[..pos]);
                        let len = head
                            .lines()
                            .find_map(|line| {
                                line.split_once(':')
                                    .filter(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                                    .and_then(|(_, v)| v.trim().parse::<usize>().ok())
                            })
                            .unwrap_or(0);
                        if data.len() >= pos + 4 + len {
                            break;
                        }
                    }
                }
                tx.send(String::from_utf8(data).unwrap()).unwrap();
                if body == "__CLOSE__" {
                    continue;
                }
                write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
            }
        });
        (base, rx, thread)
    }
    #[test]
    fn claim_requests_are_bodyless_and_other_actions_keep_json() {
        let dir = tempfile::tempdir().unwrap();
        let journal = dir.path().join("journal");
        fs::create_dir(&journal).unwrap();
        fs::set_permissions(&journal, fs::Permissions::from_mode(0o700)).unwrap();
        let (server, server_rx, server_thread) = peer(vec!["{}", "{}", "{}"]);
        let (owner, owner_rx, owner_thread) = peer(vec!["{}"]);
        let device = dir.path().join("device");
        let token = dir.path().join("token");
        private_write(&device, &json!({"base":server,"origin":server,"credential":"synthetic","tenant":"t","nodeId":"n"}).to_string());
        private_write(&token, "synthetic");
        let worker = HitlWorker::open(&device, &dir.path().join("grant"), &owner, &token, &journal).unwrap();
        worker.server(&["hitl", "claim"], json!({})).unwrap();
        worker.server(&["hitl", "read", "claim"], json!({})).unwrap();
        worker.server(&["hitl", "read", "r", "response"], json!({"marker":"value"})).unwrap();
        worker.owner(json!({"action":"inspect"})).unwrap();
        for path in ["/hitl/claim", "/hitl/read/claim"] {
            let raw = server_rx.recv().unwrap();
            let (head, body) = raw.split_once("\r\n\r\n").unwrap();
            assert!(head.lines().next().unwrap().contains(path));
            assert!(body.is_empty());
            assert!(!head.to_ascii_lowercase().contains("content-type: application/json"));
        }
        let raw = server_rx.recv().unwrap();
        let (_, body) = raw.split_once("\r\n\r\n").unwrap();
        assert_eq!(serde_json::from_str::<Value>(body).unwrap(), json!({"marker":"value"}));
        let raw = owner_rx.recv().unwrap();
        let (_, body) = raw.split_once("\r\n\r\n").unwrap();
        assert_eq!(serde_json::from_str::<Value>(body).unwrap(), json!({"action":"inspect"}));
        server_thread.join().unwrap();
        owner_thread.join().unwrap();
    }
    #[test]
    fn restart_after_start_only_queries_receipt_and_never_dispatches_answer() {
        let dir = tempfile::tempdir().unwrap();
        let journal = dir.path().join("journal");
        fs::create_dir(&journal).unwrap();
        fs::set_permissions(&journal, fs::Permissions::from_mode(0o700)).unwrap();
        let (server, server_rx, server_thread) = peer(vec![
            r#"{"state":"started","leaseEpoch":1}"#,
            r#"{"state":"unknown","leaseEpoch":1}"#,
        ]);
        let (owner, owner_rx, owner_thread) = peer(vec![r#"{"status":"unknown"}"#]);
        let device = dir.path().join("device");
        let grant = dir.path().join("grant");
        let token = dir.path().join("token");
        private_write(&device,&json!({"base":server,"origin":server,"credential":"synthetic","tenant":"t","nodeId":"n"}).to_string());
        private_write(&token, "synthetic");
        let worker = HitlWorker::open(&device, &grant, &owner, &token, &journal).unwrap();
        let command = json!({"operationId":"op","leaseEpoch":1,"expiresAt":now()+60,"kind":"approval","interactionId":"opaque"});
        worker
            .save(
                "op",
                &json!({"state":"started","command":command,"binding":{}}),
            )
            .unwrap();
        assert!(worker.step().is_err()); // The absent grant stops further polling after receipt.
        let local = owner_rx.recv().unwrap();
        assert!(local.contains("\"action\":\"status\""));
        assert!(!local.contains("\"action\":\"answer\""));
        assert!(server_rx.recv().unwrap().contains("/hitl/op/status"));
        assert!(server_rx.recv().unwrap().contains("/hitl/op/receipt"));
        let receipt = read_json(&journal.join("hitl-op.json")).unwrap();
        assert_eq!(receipt["state"], "reported");
        assert!(receipt.get("command").is_none());
        server_thread.join().unwrap();
        owner_thread.join().unwrap();
    }
    #[test]
    #[cfg(feature = "daemon")]
    fn outbound_start_persists_before_real_owner_http_and_records_delivery() {
        let dir = tempfile::tempdir().unwrap();
        let journal = dir.path().join("journal");
        fs::create_dir(&journal).unwrap();
        fs::set_permissions(&journal, fs::Permissions::from_mode(0o700)).unwrap();
        let grant_path = dir.path().join("grant");
        let token_path = dir.path().join("owner-token");
        let device_path = dir.path().join("device");
        let grant = json!({"grantId":"g","revision":1,"enabled":true,"expiresAt":now()+3600,"tenant":"t","channel":"c","nodeId":"n","sessionRef":"opaque-session","sessionId":"fake-session-1","ownerPrincipal":"person","capabilities":["hitl.read","hitl.answer","hitl.server_durable_transit"]});
        private_write(&grant_path, &grant.to_string());
        private_write(&token_path, "synthetic-owner");
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let identity = serde_json::from_value(json!({"deviceId":"n","displayName":"Synthetic","trustGroupId":"g","membershipEpoch":1,"signingPublicKeyB64":"fixture","roles":["host"]})).unwrap();
        fs::create_dir_all(dir.path().join("node")).unwrap();
        let mut node = pharos_http::build_node_state(pharos_http::NodeOptions {
            data_dir: dir.path().join("node"),
            identity,
            session_adapter: pharos_http::SessionAdapterChoice::None,
        })
        .unwrap();
        node.sessions = std::sync::Arc::new(pharos_http::services::FakeSessionService::new(
            node.events.clone(),
        ));
        rt.block_on(node.approvals.record(pharos_api::ApprovalRequest {
            approval_id: "native-synthetic".into(),
            session_id: "fake-session-1".into(),
            native: pharos_api::NativeRef::new(
                pharos_api::Provider::Dsh,
                pharos_api::Transport::EventWaterfall,
                "approval/request",
            ),
            kind: pharos_api::ApprovalKind::ToolPermission {
                tool_name: "synthetic".into(),
                params: json!({}),
                explanation: None,
            },
            available_choices: Some(vec!["rejected".into()]),
        }))
        .unwrap();
        let binding = pharos_http::node_hitl_grants::HitlBinding {
            grant_id: "g".into(),
            revision: 1,
            tenant: "t".into(),
            channel: "c".into(),
            node_id: "n".into(),
            session_ref: "opaque-session".into(),
            owner_principal: "person".into(),
        };
        let authority =
            pharos_http::node_hitl_grants::LocalHitlGrants::new(&grant_path, "n").unwrap();
        let refs = rt.block_on(authority.references(&node, &binding)).unwrap();
        let reference = serde_json::to_value(&refs[0]).unwrap();
        let app = pharos_daemon::auth::with_node_owner_auth(
            pharos_http::node_hitl_grants::owner_bridge(
                node.clone(),
                grant_path.clone(),
                "n".into(),
            )
            .unwrap(),
            pharos_daemon::AuthToken::new("synthetic-owner").unwrap(),
        );
        let listener = rt
            .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
            .unwrap();
        let owner = format!("http://{}/", listener.local_addr().unwrap());
        let task = rt.spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let server = format!("http://{}/", listener.local_addr().unwrap());
        private_write(&device_path,&json!({"base":server,"origin":server,"credential":"synthetic-node","tenant":"t","nodeId":"n"}).to_string());
        let observed_journal = journal.clone();
        let command = json!({"tenantId":"t","channelId":"c","nodeId":"n","sessionRef":"opaque-session","grantId":"g","grantRevision":1,"humanId":"person","humanMembership":"m","kind":"approval","interactionId":reference["id"],"revision":reference["revision"],"fingerprint":reference["fingerprint"],"operationId":"operation","expiresAt":now()+120,"answer":{"decision":"rejected"},"leaseEpoch":1,"leaseExpiresAt":now()+60});
        let (tx, rx) = mpsc::channel();
        let peer = std::thread::spawn(move || {
            for index in 0..6 {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut request = Vec::new();
                let mut buf = [0; 4096];
                loop {
                    let n = stream.read(&mut buf).unwrap();
                    if n == 0 {
                        break;
                    }
                    request.extend_from_slice(&buf[..n]);
                    if let Some(pos) = request.windows(4).position(|x| x == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&request[..pos]);
                        let len = headers
                            .lines()
                            .find_map(|line| {
                                line.split_once(':')
                                    .filter(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                                    .and_then(|(_, v)| v.trim().parse::<usize>().ok())
                            })
                            .unwrap_or(0);
                        if request.len() >= pos + 4 + len {
                            break;
                        }
                    }
                }
                let request = String::from_utf8(request).unwrap();
                if index == 4 {
                    let j = read_json(&observed_journal.join("hitl-operation.json")).unwrap();
                    assert_eq!(j["state"], "prepared");
                    assert!(j["command"].get("answer").is_none());
                }
                let body = match index {
                    0 | 1 => json!({"ok":true}),
                    2 => json!({"request":null}),
                    3 => json!({"command":command}),
                    4 => json!({"state":"started","leaseEpoch":1}),
                    _ => json!({"state":"sentUnconfirmed","leaseEpoch":1}),
                }
                .to_string();
                tx.send(request).unwrap();
                write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
            }
        });
        let worker =
            HitlWorker::open(&device_path, &grant_path, &owner, &token_path, &journal).unwrap();
        worker.step().unwrap();
        let requests: Vec<_> = (0..6).map(|_| rx.recv().unwrap()).collect();
        assert!(requests[4].contains("/hitl/operation/start"));
        assert!(requests[5].contains("/hitl/operation/receipt"));
        assert!(requests[5].contains("sentUnconfirmed"));
        let saved = read_json(&journal.join("hitl-operation.json")).unwrap();
        assert_eq!(saved["status"], "sentUnconfirmed");
        assert!(saved.get("command").is_none());
        peer.join().unwrap();
        task.abort();
    }
    #[test]
    fn ephemeral_transit_requires_independent_live_grant_and_unknown_mode_fails() {
        let dir = tempfile::tempdir().unwrap();
        let journal = dir.path().join("journal");
        fs::create_dir(&journal).unwrap();
        fs::set_permissions(&journal, fs::Permissions::from_mode(0o700)).unwrap();
        let device = dir.path().join("device");
        let grant = dir.path().join("grant");
        let token = dir.path().join("token");
        private_write(&device, &json!({"base":"http://127.0.0.1:1/","origin":"http://127.0.0.1:1/","credential":"synthetic","tenant":"t","nodeId":"n"}).to_string());
        private_write(&token, "synthetic");
        let worker =
            HitlWorker::open(&device, &grant, "http://127.0.0.1:1/", &token, &journal).unwrap();
        let mut g = json!({"grantId":"g","revision":1,"enabled":true,"expiresAt":now()+60,"tenant":"t","channel":"c","nodeId":"n","sessionRef":"ref","ownerPrincipal":"human","capabilities":["hitl.read","hitl.answer","hitl.server_durable_transit"]});
        let mut c = json!({"tenantId":"t","channelId":"c","nodeId":"n","sessionRef":"ref","grantId":"g","grantRevision":1,"humanId":"human","kind":"question","operationId":"op","expiresAt":now()+60,"leaseEpoch":1,"leaseExpiresAt":now()+60,"transitMode":"ephemeral"});
        assert!(worker.binding(&c, &g).is_err());
        g["capabilities"]
            .as_array_mut()
            .unwrap()
            .push(json!("hitl.server_ephemeral_transit"));
        assert!(worker.binding(&c, &g).is_ok());
        c["transitMode"] = json!("unexpected");
        assert!(worker.binding(&c, &g).is_err());
        c.as_object_mut().unwrap().remove("transitMode");
        assert!(worker.binding(&c, &g).is_ok());
        g["expiresAt"] = json!(now().saturating_sub(1));
        assert!(worker.binding(&c, &g).is_err());
    }
    #[test]
    fn ephemeral_command_sends_once_after_start_and_never_journals_answer() {
        let dir = tempfile::tempdir().unwrap();
        let journal = dir.path().join("journal");
        fs::create_dir(&journal).unwrap();
        fs::set_permissions(&journal, fs::Permissions::from_mode(0o700)).unwrap();
        let (server, server_rx, server_thread) = peer(vec![
            r#"{}"#,
            r#"{"request":null}"#,
            r#"{"command":{"tenantId":"t","channelId":"c","nodeId":"n","sessionRef":"ref","grantId":"g","grantRevision":1,"humanId":"human","kind":"question","interactionId":"opaque","revision":1,"fingerprint":"fingerprint","operationId":"op","expiresAt":4102444800,"leaseEpoch":1,"leaseExpiresAt":4102444800,"transitMode":"ephemeral","answer":{"outcome":"answered","answers":[{"questionId":"secret","selected":[],"text":"SYNTHETIC_SECRET_MARKER"}]}}}"#,
            r#"{"state":"started","leaseEpoch":1}"#,
            r#"{"state":"sentUnconfirmed"}"#,
        ]);
        let (owner, owner_rx, owner_thread) = peer(vec![
            r#"{"cards":[]}"#,
            r#"{"status":"sentUnconfirmed"}"#,
            r#"{"status":"sentUnconfirmed"}"#,
        ]);
        let device = dir.path().join("device");
        let grant = dir.path().join("grant");
        let token = dir.path().join("token");
        private_write(&device, &json!({"base":server,"origin":server,"credential":"synthetic","tenant":"t","nodeId":"n"}).to_string());
        private_write(&token, "synthetic");
        private_write(&grant, &json!({"grantId":"g","revision":1,"enabled":true,"expiresAt":4102444800_u64,"tenant":"t","channel":"c","nodeId":"n","sessionRef":"ref","ownerPrincipal":"human","capabilities":["hitl.read","hitl.answer","hitl.server_ephemeral_transit"]}).to_string());
        let worker = HitlWorker::open(&device, &grant, &owner, &token, &journal).unwrap();
        worker.step().unwrap();
        let local: Vec<_> = (0..3).map(|_| owner_rx.recv().unwrap()).collect();
        assert_eq!(
            local
                .iter()
                .filter(|r| r.contains("\"action\":\"answer\""))
                .count(),
            1
        );
        assert!(local.iter().any(|r| r.contains("SYNTHETIC_SECRET_MARKER")
            && r.contains("\"transitMode\":\"ephemeral\"")));
        let remote: Vec<_> = (0..5).map(|_| server_rx.recv().unwrap()).collect();
        assert!(remote[3].contains("/hitl/op/start"));
        assert!(!remote.iter().any(|r| r.contains("SYNTHETIC_SECRET_MARKER")));
        let disk = fs::read_to_string(journal.join("hitl-op.json")).unwrap();
        assert!(!disk.contains("SYNTHETIC_SECRET_MARKER"));
        assert!(!disk.contains("3208ad25e1d6bce037d5f6b8bdf8064d80366e55818a3f24ee1d1a8eb3ff482e"));
        assert_eq!(
            serde_json::from_str::<Value>(&disk).unwrap()["status"],
            "sentUnconfirmed"
        );
        server_thread.join().unwrap();
        owner_thread.join().unwrap();
    }
    #[test]
    fn ephemeral_restart_requires_matching_epoch_before_not_sent_and_never_replays() {
        let dir = tempfile::tempdir().unwrap();
        let journal = dir.path().join("journal");
        fs::create_dir(&journal).unwrap();
        fs::set_permissions(&journal, fs::Permissions::from_mode(0o700)).unwrap();
        let (server, server_rx, server_thread) = peer(vec![
            r#"{"state":"not_sent","leaseEpoch":2}"#,
            r#"{"state":"not_sent","leaseEpoch":1}"#,
        ]);
        let (owner, owner_rx, owner_thread) = peer(vec![]);
        let device = dir.path().join("device");
        let grant = dir.path().join("absent-grant");
        let token = dir.path().join("token");
        private_write(&device, &json!({"base":server,"origin":server,"credential":"synthetic","tenant":"t","nodeId":"n"}).to_string());
        private_write(&token, "synthetic");
        let worker = HitlWorker::open(&device, &grant, &owner, &token, &journal).unwrap();
        let command = json!({"operationId":"op","leaseEpoch":1,"expiresAt":now()+60,"kind":"question","interactionId":"opaque","transitMode":"ephemeral"});
        worker
            .save(
                "op",
                &json!({"state":"prepared","command":command,"binding":{}}),
            )
            .unwrap();
        assert!(worker.step().is_err());
        assert_eq!(
            read_json(&journal.join("hitl-op.json")).unwrap()["state"],
            "prepared"
        );
        assert!(worker.step().is_err()); // Missing grant stops the next poll, after recording proof.
        let result = read_json(&journal.join("hitl-op.json")).unwrap();
        assert_eq!(result["state"], "reported");
        assert_eq!(result["status"], "not_sent");
        assert!(owner_rx.try_recv().is_err());
        assert!(server_rx.recv().unwrap().contains("/hitl/op/status"));
        assert!(server_rx.recv().unwrap().contains("/hitl/op/status"));
        server_thread.join().unwrap();
        owner_thread.join().unwrap();
    }
    #[test]
    fn lost_start_ack_checks_canonical_receipt_and_never_sends_answer() {
        let dir = tempfile::tempdir().unwrap();
        let journal = dir.path().join("journal");
        fs::create_dir(&journal).unwrap();
        fs::set_permissions(&journal, fs::Permissions::from_mode(0o700)).unwrap();
        let (server, server_rx, server_thread) = peer(vec![
            r#"{}"#,
            r#"{"request":null}"#,
            r#"{"command":{"tenantId":"t","channelId":"c","nodeId":"n","sessionRef":"ref","grantId":"g","grantRevision":1,"humanId":"human","kind":"question","interactionId":"opaque","revision":1,"fingerprint":"fingerprint","operationId":"op","expiresAt":4102444800,"leaseEpoch":1,"leaseExpiresAt":4102444800,"transitMode":"ephemeral","answer":{"outcome":"answered","answers":[{"questionId":"secret","text":"SYNTHETIC_LOST_ACK_SECRET"}]}}}"#,
            "__CLOSE__",
            r#"{"state":"unknown","leaseEpoch":1}"#,
            r#"{"state":"unknown","leaseEpoch":1}"#,
        ]);
        let (owner, owner_rx, owner_thread) =
            peer(vec![r#"{"cards":[]}"#, r#"{"status":"unknown"}"#]);
        let device = dir.path().join("device");
        let grant = dir.path().join("grant");
        let token = dir.path().join("token");
        private_write(&device,&json!({"base":server,"origin":server,"credential":"synthetic","tenant":"t","nodeId":"n"}).to_string());
        private_write(&token, "synthetic");
        private_write(&grant,&json!({"grantId":"g","revision":1,"enabled":true,"expiresAt":4102444800_u64,"tenant":"t","channel":"c","nodeId":"n","sessionRef":"ref","ownerPrincipal":"human","capabilities":["hitl.read","hitl.answer","hitl.server_ephemeral_transit"]}).to_string());
        let worker = HitlWorker::open(&device, &grant, &owner, &token, &journal).unwrap();
        assert!(worker.step().is_err());
        let persisted = fs::read_to_string(journal.join("hitl-op.json")).unwrap();
        assert!(!persisted.contains("SYNTHETIC_LOST_ACK_SECRET"));
        fs::remove_file(&grant).unwrap();
        assert!(worker.step().is_err());
        let owner_calls: Vec<_> = (0..2).map(|_| owner_rx.recv().unwrap()).collect();
        assert!(owner_calls[1].contains("\"action\":\"status\""));
        assert!(
            !owner_calls
                .iter()
                .any(|s| s.contains("\"action\":\"answer\""))
        );
        let server_calls: Vec<_> = (0..6).map(|_| server_rx.recv().unwrap()).collect();
        assert!(server_calls[3].contains("/hitl/op/start"));
        assert!(server_calls[4].contains("/hitl/op/status"));
        assert!(server_calls[5].contains("/hitl/op/receipt"));
        assert!(
            !server_calls
                .iter()
                .any(|s| s.contains("SYNTHETIC_LOST_ACK_SECRET"))
        );
        assert_eq!(
            read_json(&journal.join("hitl-op.json")).unwrap()["status"],
            "unknown"
        );
        server_thread.join().unwrap();
        owner_thread.join().unwrap();
    }
}

#[cfg(all(test, unix))]
mod split_origin_tests {
    use super::*;
    use std::{net::TcpListener, os::unix::fs::PermissionsExt};
    #[test]
    fn split_loopback_public_origin_sends_public_host_and_origin() {
        let tmp = tempfile::tempdir().unwrap();
        let journal = tmp.path().join("journal");fs::create_dir(&journal).unwrap();fs::set_permissions(&journal,fs::Permissions::from_mode(0o700)).unwrap();
        let listener=TcpListener::bind("127.0.0.1:0").unwrap();
        let base=format!("http://{}/",listener.local_addr().unwrap());
        let device=tmp.path().join("device");
        fs::write(&device,json!({"base":base,"origin":"https://node.example.test/","tenant":"tenant","nodeId":"node","credential":"synthetic"}).to_string()).unwrap();
        fs::set_permissions(&device,fs::Permissions::from_mode(0o600)).unwrap();
        let server=thread::spawn(move || {
            let (mut socket,_)=listener.accept().unwrap();socket.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut raw=Vec::new();let mut b=[0;4096];
            let (end,length)=loop {
                let n=socket.read(&mut b).unwrap();assert!(n>0);raw.extend_from_slice(&b[..n]);
                if let Some(i)=raw.windows(4).position(|w|w==b"\r\n\r\n") {
                    let headers=String::from_utf8_lossy(&raw[..i]);
                    let length=headers.lines().find_map(|line|line.split_once(':').filter(|(k,_)|k.eq_ignore_ascii_case("content-length")).and_then(|(_,v)|v.trim().parse::<usize>().ok())).unwrap_or(0);
                    break (i+4,length);
                }
            };
            while raw.len()<end+length {let n=socket.read(&mut b).unwrap();assert!(n>0);raw.extend_from_slice(&b[..n]);}
            let headers=String::from_utf8_lossy(&raw[..end]).to_ascii_lowercase();
            assert!(headers.lines().any(|h|h=="host: node.example.test"));
            assert!(headers.lines().any(|h|h=="origin: https://node.example.test"));
            write!(socket,"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}").unwrap();
        });
        let worker=HitlWorker::open(&device,&tmp.path().join("grant"),&base,&tmp.path().join("owner"),&journal).unwrap();
        worker.server(&["hitl","claim"],json!({})).unwrap();server.join().unwrap();
    }
    #[test]
    fn nonloopback_mismatch_and_malformed_origins_are_rejected() {
        for (base,origin) in [("https://one.example/","https://two.example/"),("http://127.0.0.1:12345/","http://two.example/"),("http://127.0.0.1:12345/","https://two.example/path"),("http://127.0.0.1:12345/","https://user@two.example/")] {
            assert!(server_origin(&Url::parse(base).unwrap(),&Url::parse(origin).unwrap()).is_err());
        }
    }
}
