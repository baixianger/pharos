//! Native Windows proof against the production lease implementation.
#[path = "../../rust/crates/pharos-mesh/src/daemon_lease.rs"]
mod daemon_lease;
use std::{
    io::{BufRead, BufReader},
    process::{Command, Stdio},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

fn main() {
    if let Ok(mode) = std::env::var("PHAROS_LEASE_PROBE_MODE") {
        match mode.as_str() {
            "hold" => {
                let lease = daemon_lease::HostDaemonLease::acquire().unwrap();
                std::thread::spawn(move || {
                    let _lease = lease;
                    println!("locked");
                    std::thread::sleep(Duration::from_secs(60));
                })
                .join()
                .unwrap();
            }
            "busy" => assert!(
                matches!(daemon_lease::HostDaemonLease::acquire(), Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists)
            ),
            "free" => {
                let _lease = daemon_lease::HostDaemonLease::acquire().unwrap();
            }
            _ => panic!("unknown probe mode"),
        }
        return;
    }
    let exe = std::env::current_exe().unwrap();
    let name = format!(
        "native-lease-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let command = |mode: &str| {
        let mut c = Command::new(&exe);
        c.env("PHAROS_LEASE_PROBE_MODE", mode)
            .env("PHAROS_TEST_DAEMON_LOCK", &name);
        c
    };
    let mut child = command("hold").stdout(Stdio::piped()).spawn().unwrap();
    struct KillOnDrop(std::process::Child);
    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let stdout = child.stdout.take().unwrap();
    let mut child = KillOnDrop(child);
    let (tx, rx) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        let mut line = String::new();
        let result = BufReader::new(stdout).read_line(&mut line).map(|_| line);
        let _ = tx.send(result);
    });
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(10))
            .unwrap()
            .unwrap()
            .trim(),
        "locked"
    );
    assert!(
        command("busy").status().unwrap().success(),
        "second process acquired the live lease"
    );
    child.0.kill().unwrap();
    child.0.wait().unwrap();
    reader.join().unwrap();
    assert!(
        command("free").status().unwrap().success(),
        "process death left a stale lease"
    );
    assert!(
        command("free").status().unwrap().success(),
        "normal drop left a stale lease"
    );
    println!(
        "PASS: host lease excludes a second process, crosses threads, and releases on process death and normal drop"
    );
}
