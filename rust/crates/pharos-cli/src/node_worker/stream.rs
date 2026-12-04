//! Stream transport for the existing journalled worker, with WebSocket-only outage recovery.
use super::*;
use pharos_protocol::node_stream::{CommandAction, NodeStreamClientFrame};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};

#[derive(Default)]
pub(crate) struct Link {
    sender: Mutex<Option<mpsc::Sender<NodeStreamClientFrame>>>,
    pending: Mutex<HashMap<String, mpsc::Sender<Option<Value>>>>,
    sequence: AtomicU64,
    generation: AtomicU64,
    cancels: Mutex<HashSet<String>>,
    changed: Condvar,
}
impl Link {
    pub(crate) fn attach(self: &Arc<Self>, tx: mpsc::Sender<NodeStreamClientFrame>) -> Attachment {
        let mut sender = self.sender.lock().unwrap();
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        *sender = Some(tx);
        Attachment(self.clone(), generation)
    }
    pub(crate) fn connected(&self) -> bool {
        self.sender.lock().unwrap().is_some()
    }
    pub(crate) fn call(
        &self,
        op: &str,
        action: CommandAction,
        body: Value,
    ) -> Result<Value, &'static str> {
        let id = format!("command-{}", self.sequence.fetch_add(1, Ordering::Relaxed));
        let (tx, rx) = mpsc::channel();
        self.pending.lock().unwrap().insert(id.clone(), tx);
        let sent = self.sender.lock().unwrap().as_ref().is_some_and(|tx| {
            let frame = if action == CommandAction::Receipt {
                NodeStreamClientFrame::OperationReceipt {
                    operation_id: op.into(),
                    ok: true,
                    result: Some(json!({"requestId":id,"commandReceipt":body})),
                    error_code: None,
                    error_message: None,
                }
            } else {
                NodeStreamClientFrame::CommandRequest {
                    request_id: id.clone(),
                    operation_id: op.into(),
                    action,
                    body,
                }
            };
            tx.send(frame).is_ok()
        });
        let reply = if sent {
            rx.recv_timeout(Duration::from_secs(10)).ok().flatten()
        } else {
            None
        };
        self.pending.lock().unwrap().remove(&id);
        reply.ok_or("stream receipt unavailable; reconciliation required")
    }
    pub(crate) fn result(&self, id: &str, result: Option<Value>) {
        if let Some(tx) = self.pending.lock().unwrap().remove(id) {
            let _ = tx.send(result);
        }
    }
    pub(crate) fn cancel(&self, op: &str) {
        self.cancels.lock().unwrap().insert(op.into());
        self.changed.notify_all();
    }
    pub(super) fn wait_cancel(&self, op: &str, done: &std::sync::atomic::AtomicBool) -> bool {
        let mut pending = self.cancels.lock().unwrap();
        while !pending.contains(op) && self.connected() && !done.load(Ordering::Acquire) {
            pending = self
                .changed
                .wait_timeout(pending, Duration::from_millis(100))
                .unwrap()
                .0;
        }
        pending.contains(op) || !self.connected()
    }
    fn disconnect(&self, generation: u64) {
        let mut sender = self.sender.lock().unwrap();
        if self.generation.load(Ordering::SeqCst) != generation { return; }
        *sender = None;
        self.pending.lock().unwrap().clear();
        self.changed.notify_all();
    }
}
enum Work {
    Connected { node: String, token: String, generation: u64 },
    Command(Value),
}
pub(crate) struct StreamWorker {
    pub(crate) link: Arc<Link>,
    work: mpsc::Sender<Work>,
}
pub(crate) struct Attachment(Arc<Link>, u64);
impl Drop for Attachment {
    fn drop(&mut self) {
        self.0.disconnect(self.1);
    }
}
impl StreamWorker {
    pub(crate) fn open(
        device: &Path,
        grant: &Path,
        journal: &Path,
        policy: &Path,
    ) -> Result<Self, String> {
        let mut worker = Worker::open_with_options(device, grant, journal, Some(policy), None)
            .map_err(str::to_owned)?;
        let link = Arc::new(Link::default());
        worker.stream = Some(link.clone());
        let (tx, rx) = mpsc::channel();
        let runner = link.clone();
        thread::spawn(move || {
            let mut reconcile = false;
            let mut advertise = false;
            let mut generation = 0;
            let mut identity_valid = false;
            loop {
                match rx.recv_timeout(Duration::from_secs(3)) {
                    Ok(Work::Command(c)) => {
                        if !identity_valid || reconcile || !runner.connected() || runner.generation.load(Ordering::SeqCst) != generation {
                            eprintln!("Node command rejected before reconciliation");
                            continue;
                        }
                        if let Err(error) = worker.process(c) {
                            eprintln!("Node command requires reconciliation: {error}");
                            reconcile = true;
                        }
                    }
                    Ok(Work::Connected { node, token, generation: connected_generation }) => {
                        generation = connected_generation;
                        identity_valid = node == worker.node && !token.is_empty() && !token.contains(['\r', '\n']);
                        if identity_valid { worker.token = token; }
                        reconcile = true;
                        advertise = true;
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        if worker.has_unresolved_requests() { reconcile = true; }
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
                // No HTTP reconciliation while disconnected; recovery runs on the next stream attach.
                if reconcile && identity_valid && runner.connected() && runner.generation.load(Ordering::SeqCst) == generation {
                    match worker.step() {
                        Ok(()) => {
                            reconcile = false;
                            if advertise && runner.connected() {
                                if let Ok(g) = worker.grant() {
                                    let sender = runner.sender.lock().unwrap();
                                    if runner.generation.load(Ordering::SeqCst) == generation {
                                      if let Some(tx) = sender.as_ref() {
                                        let _ = tx.send(NodeStreamClientFrame::CommandReady {
                                            grant_id: g["grantId"]
                                                .as_str()
                                                .unwrap_or_default()
                                                .into(),
                                        });
                                        advertise = false;
                                      }
                                    }
                                }
                            }
                        }
                        Err(error) => eprintln!("Node command recovery pending: {error}"),
                    }
                }
            }
        });
        Ok(Self { link, work: tx })
    }
    pub(crate) fn attach(&self, tx: mpsc::Sender<NodeStreamClientFrame>, node: &str, token: &str) -> Attachment {
        let attachment = self.link.attach(tx);
        let _ = self.work.send(Work::Connected { node: node.into(), token: token.into(), generation: attachment.1 });
        attachment
    }
    pub(crate) fn dispatch(&self, c: Value) {
        let _ = self.work.send(Work::Command(c));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn reconnect_uses_authenticated_token_before_ready() {
        let temp = tempfile::tempdir().unwrap();
        let tmp = temp.path().join("private");
        pharos_platform::create_private_dir(&tmp).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let device = json!({"base":base,"origin":base,"tenant":"tenant","nodeId":"node","credential":"old"});
        let grant = json!({"base":base,"origin":base,"tenant":"tenant","nodeId":"node","grantId":"grant","channelId":"channel","sessionRef":"opaque","sessionId":"session","projectRef":null,"ownerBase":base,"ownerTokenFile":tmp.join("token"),"allowedOperations":["session.send"],"expiresAt":now()+3600,"revision":1,"enabled":true});
        for (name, value) in [("device",device.to_string()),("grant",grant.to_string()),("token","owner".into())] {
            let path=tmp.join(name); pharos_platform::create_private_file(&path).unwrap().write_all(value.as_bytes()).unwrap();
        }
        let dir=tmp.join("journal"); pharos_platform::create_private_dir(&dir).unwrap();
        let policy=tmp.join("policy"); CapabilityPolicy::new(&[], [Capability::SessionChat]).unwrap().save_to_file(&policy).unwrap();
        let stop=Arc::new(AtomicBool::new(false)); let stopped=stop.clone();
        let server=thread::spawn(move || {
            while !stopped.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut stream,_)) => {
                        // Winsock inherits the listener's nonblocking mode.
                        // Header reads below are intentionally blocking and bounded.
                        stream.set_nonblocking(false).unwrap();
                        stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                        let mut data=Vec::new(); let mut buf=[0;1024];
                        while !data.windows(4).any(|w| w==b"\r\n\r\n") { let n=stream.read(&mut buf).unwrap(); if n==0 {break} data.extend_from_slice(&buf[..n]); }
                        let request=String::from_utf8_lossy(&data).to_ascii_lowercase();
                        let valid=request.contains("authorization: bearer new");
                        let body=if valid { if request.starts_with("get ") {"{\"nodeId\":\"node\"}"} else {"{}"} } else {"{}"};
                        write!(stream,"HTTP/1.1 {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",if valid {"200 OK"} else {"401 Unauthorized"},body.len(),body).unwrap();
                    }
                    Err(e) if e.kind()==std::io::ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(5)),
                    Err(e) => panic!("{e}"),
                }
            }
        });
        let worker=StreamWorker::open(&tmp.join("device"),&tmp.join("grant"),&dir,&policy).unwrap();
        let (tx,rx)=mpsc::channel(); let old=worker.attach(tx,"node","old");
        assert!(rx.recv_timeout(Duration::from_millis(500)).is_err());
        drop(old);
        let (tx,rx)=mpsc::channel(); let attachment=worker.attach(tx,"node","new");
        assert!(matches!(rx.recv_timeout(Duration::from_secs(5)),Ok(NodeStreamClientFrame::CommandReady { .. })));
        drop(attachment); drop(worker); stop.store(true,Ordering::Release); server.join().unwrap();
    }
}
