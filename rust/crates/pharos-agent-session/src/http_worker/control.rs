//! Private control for the process-owned supervisor. Credentials cross only
//! in-memory channels; no filesystem socket, TCP port or Windows pipe is exposed.
use super::{OwnedShutdownError, PrivateEndpoint};
use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, Weak, mpsc},
    time::{Duration, Instant},
};

pub(super) enum Request {
    Status(mpsc::SyncSender<io::Result<PrivateEndpoint>>),
    Shutdown(mpsc::SyncSender<()>),
}
struct Endpoint(mpsc::SyncSender<Request>);
type Registry = Mutex<HashMap<PathBuf, Weak<Endpoint>>>;
static ENDPOINTS: OnceLock<Registry> = OnceLock::new();
fn registry() -> &'static Registry {
    ENDPOINTS.get_or_init(Default::default)
}
pub(super) struct Listener {
    key: PathBuf,
    endpoint: Arc<Endpoint>,
    receiver: mpsc::Receiver<Request>,
}
impl Listener {
    pub(super) fn bind(key: &Path) -> io::Result<Self> {
        let mut entries = registry()
            .lock()
            .map_err(|_| io::Error::other("control registry unavailable"))?;
        if entries.get(key).and_then(Weak::upgrade).is_some() {
            return Err(io::Error::new(
                io::ErrorKind::AddrInUse,
                "managed control already exists",
            ));
        }
        let (sender, receiver) = mpsc::sync_channel(1);
        let endpoint = Arc::new(Endpoint(sender));
        entries.insert(key.to_owned(), Arc::downgrade(&endpoint));
        Ok(Self {
            key: key.to_owned(),
            endpoint,
            receiver,
        })
    }
    pub(super) fn accept(&self) -> io::Result<Request> {
        self.receiver.try_recv().map_err(|e| {
            io::Error::from(match e {
                mpsc::TryRecvError::Empty => io::ErrorKind::WouldBlock,
                mpsc::TryRecvError::Disconnected => io::ErrorKind::BrokenPipe,
            })
        })
    }
}
impl Drop for Listener {
    fn drop(&mut self) {
        let mut entries = registry().lock().unwrap_or_else(|e| e.into_inner());
        if entries
            .get(&self.key)
            .and_then(Weak::upgrade)
            .is_some_and(|p| Arc::ptr_eq(&p, &self.endpoint))
        {
            entries.remove(&self.key);
        }
    }
}
fn remaining(deadline: Instant) -> io::Result<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|d| !d.is_zero())
        .ok_or_else(|| io::ErrorKind::TimedOut.into())
}
pub(super) fn send(key: &Path, mut request: Request, deadline: Instant) -> io::Result<()> {
    remaining(deadline)?;
    let endpoint = registry()
        .lock()
        .map_err(|_| io::Error::other("control registry unavailable"))?
        .get(key)
        .and_then(Weak::upgrade)
        .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
    loop {
        let left = remaining(deadline)?;
        match endpoint.0.try_send(request) {
            Ok(()) => return Ok(()),
            Err(mpsc::TrySendError::Disconnected(_)) => {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            Err(mpsc::TrySendError::Full(value)) => request = value,
        }
        std::thread::sleep(left.min(Duration::from_millis(2)));
    }
}
pub(super) fn status(key: &Path, deadline: Instant) -> io::Result<PrivateEndpoint> {
    let (sender, receiver) = mpsc::sync_channel(1);
    send(key, Request::Status(sender), deadline)?;
    receiver.recv_timeout(remaining(deadline)?).map_err(|e| {
        io::Error::from(match e {
            mpsc::RecvTimeoutError::Timeout => io::ErrorKind::TimedOut,
            mpsc::RecvTimeoutError::Disconnected => io::ErrorKind::BrokenPipe,
        })
    })?
}
pub(super) fn shutdown(key: &Path, deadline: Instant) -> Result<(), OwnedShutdownError> {
    let (sender, receiver) = mpsc::sync_channel(1);
    let classify = |e: io::Error| {
        if e.kind() == io::ErrorKind::TimedOut {
            OwnedShutdownError::Timeout
        } else {
            OwnedShutdownError::Control
        }
    };
    send(key, Request::Shutdown(sender), deadline).map_err(classify)?;
    receiver
        .recv_timeout(remaining(deadline).map_err(classify)?)
        .map_err(|e| match e {
            mpsc::RecvTimeoutError::Timeout => OwnedShutdownError::Timeout,
            mpsc::RecvTimeoutError::Disconnected => OwnedShutdownError::BadAck,
        })
}
#[cfg(test)]
pub(super) fn is_bound(key: &Path) -> bool {
    registry()
        .lock()
        .unwrap()
        .get(key)
        .and_then(Weak::upgrade)
        .is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn key() -> PathBuf {
        PathBuf::from(format!("control-test-{}", uuid::Uuid::new_v4()))
    }
    #[test]
    fn duplicate_listener_is_rejected_and_drop_releases_only_its_key() {
        let key = key();
        let first = Listener::bind(&key).unwrap();
        assert!(matches!(Listener::bind(&key), Err(e) if e.kind() == io::ErrorKind::AddrInUse));
        drop(first);
        drop(Listener::bind(&key).unwrap());
        assert!(!is_bound(&key));
    }
    #[test]
    fn full_queue_and_missing_reply_share_one_deadline() {
        let key = key();
        let listener = Listener::bind(&key).unwrap();
        let start = Instant::now();
        assert_eq!(
            shutdown(&key, start + Duration::from_millis(30)),
            Err(OwnedShutdownError::Timeout)
        );
        // The first request remains queued; a second must time out rather than
        // create an unbounded queue or restart its deadline after sending.
        assert_eq!(
            shutdown(&key, Instant::now() + Duration::from_millis(30)),
            Err(OwnedShutdownError::Timeout)
        );
        assert!(start.elapsed() < Duration::from_secs(1));
        drop(listener);
    }
    #[test]
    fn lost_ack_is_unknown_and_cannot_reach_a_replacement_generation() {
        let key = key();
        let listener = Listener::bind(&key).unwrap();
        let caller_key = key.clone();
        let caller = std::thread::spawn(move || {
            shutdown(&caller_key, Instant::now() + Duration::from_secs(2))
        });
        let deadline = Instant::now() + Duration::from_secs(2);
        let request = loop {
            match listener.accept() {
                Ok(request) => break request,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                    std::thread::yield_now()
                }
                Err(e) => panic!("{e}"),
            }
        };
        drop(listener);
        let replacement = Listener::bind(&key).unwrap();
        drop(request);
        assert_eq!(caller.join().unwrap(), Err(OwnedShutdownError::BadAck));
        assert!(matches!(replacement.accept(), Err(e) if e.kind()==io::ErrorKind::WouldBlock));
    }
}
