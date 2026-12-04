//! Native proof of the production gated-child Job Object adapter.
#[path = "../../rust/crates/pharos-agent-session/src/process_identity.rs"]
mod process_identity;
#[path = "../../rust/crates/pharos-agent-session/src/http_worker/windows_process.rs"]
mod windows_process;
use std::{
    io::{BufRead, BufReader, Read, Write},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
use windows_process::{CheckedOwnedGroup, GroupCheckError};

struct Cleanup(Child);
impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn command(role: &str) -> Command {
    let mut c = Command::new(std::env::current_exe().unwrap());
    c.arg(role);
    c
}
fn read_pid(stdout: std::process::ChildStdout) -> u32 {
    let (tx, rx) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        let mut line = String::new();
        let result = BufReader::new(stdout).read_line(&mut line).map(|_| line);
        let _ = tx.send(result);
    });
    let pid = rx
        .recv_timeout(Duration::from_secs(10))
        .unwrap()
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    reader.join().unwrap();
    pid
}
fn tree() -> (CheckedOwnedGroup, u32) {
    let child = command("child")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    // The test uses the same gate as the provider supervisor: attach before G.
    let mut owned = CheckedOwnedGroup::new(child).expect("assign gated child to job");
    owned.child.stdin.take().unwrap().write_all(b"G").unwrap();
    let leaf = read_pid(owned.child.stdout.take().unwrap());
    (owned, leaf)
}
fn gone(pid: u32) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while process_identity::observe_start_time(pid).unwrap().is_some() {
        assert!(Instant::now() < deadline, "owned process survived shutdown");
        std::thread::sleep(Duration::from_millis(10));
    }
}
fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("leaf") => {
            std::thread::sleep(Duration::from_secs(60));
            return;
        }
        Some("child") => {
            let mut gate = [0];
            if std::io::stdin().read_exact(&mut gate).is_err() || gate != *b"G" {
                return;
            }
            let mut leaf = Cleanup(command("leaf").spawn().unwrap());
            println!("{}", leaf.0.id());
            leaf.0.wait().unwrap();
            return;
        }
        Some("owner") => {
            let (_owned, leaf) = tree();
            println!("{leaf}");
            std::thread::sleep(Duration::from_secs(60));
            return;
        }
        None => {}
        _ => panic!("unknown role"),
    }
    let mut foreign = Cleanup(command("leaf").spawn().unwrap());
    let (mut owned, leaf) = tree();
    let leader = owned.child.id();
    assert_eq!(owned.close(Instant::now()), Err(GroupCheckError::Timeout));
    assert!(
        process_identity::observe_start_time(leader)
            .unwrap()
            .is_some()
    );
    assert!(
        process_identity::observe_start_time(leaf)
            .unwrap()
            .is_some()
    );
    owned
        .close(Instant::now() + Duration::from_secs(5))
        .unwrap();
    assert!(owned.leader_status.is_some());
    gone(leader);
    gone(leaf);
    assert!(
        process_identity::observe_start_time(foreign.0.id())
            .unwrap()
            .is_some(),
        "foreign process was terminated"
    );
    owned
        .close(Instant::now() + Duration::from_secs(5))
        .unwrap();
    let mut owner = Cleanup(command("owner").stdout(Stdio::piped()).spawn().unwrap());
    let orphan_leaf = read_pid(owner.0.stdout.take().unwrap());
    owner.0.kill().unwrap();
    owner.0.wait().unwrap();
    gone(orphan_leaf);
    assert!(
        process_identity::observe_start_time(foreign.0.id())
            .unwrap()
            .is_some()
    );
    foreign.0.kill().unwrap();
    foreign.0.wait().unwrap();
    println!(
        "PASS: deadline retains owned tree; close and owner crash reap descendants; foreign process survives"
    );
}
