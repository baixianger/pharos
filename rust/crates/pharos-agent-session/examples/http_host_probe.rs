//! Manual, test-owned managed-server smoke probe; never prints credentials.
use pharos_agent_session::http_host::HttpServerManager;
use pharos_agent_session::http_worker::{HealthProtocol, ManagedBackend, WorkerSpec};
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
fn main() -> Result<(), Box<dyn std::error::Error>> {
    if pharos_agent_session::http_worker::run_guarded_child_if_requested()? {
        return Ok(());
    }
    let args: Vec<_> = std::env::args_os().collect();
    if args.len() != 5 {
        return Err("usage: http_host_probe <root> <worker> <opencode> <acquire|shutdown>".into());
    }
    let root = PathBuf::from(&args[1]);
    if args[4] == "shutdown" {
        let mut stream = UnixStream::connect(root.join("control.sock"))?;
        stream.write_all(b"shutdown\n")?;
        let mut response = String::new();
        stream.read_to_string(&mut response)?;
        if response.trim() != "ok" {
            return Err("worker did not acknowledge shutdown".into());
        }
        println!("shutdown acknowledged");
        return Ok(());
    }
    let backend = ManagedBackend::new(WorkerSpec {
        instance: "test-opencode".into(),
        state_dir: root.clone(),
        executable: PathBuf::from(&args[3]),
        arguments: vec![
            "serve".into(),
            "--hostname".into(),
            "127.0.0.1".into(),
            "--port".into(),
            "{port}".into(),
        ],
        working_dir: root.clone(),
        isolated_home: None,
        env_aliases: Vec::new(),
        env_from_file: Vec::new(),
        protocol: HealthProtocol::JsonBasic {
            path: "/api/info".into(),
            password_env: "OPENCODE_PASSWORD".into(),
            username: "opencode".into(),
        },
    });
    std::fs::create_dir_all(&root)?;
    let (identity, _credential) = HttpServerManager::new(&root)
        .acquire(&backend)
        .map_err(|_| "acquire failed")?;
    println!(
        "{} {} {}",
        identity.worker_pid, identity.server_pid, identity.port
    );
    if args[4] == "idle" {
        drop(backend);
        std::thread::sleep(std::time::Duration::from_secs(34));
        let alive = pharos_agent_session::http_host::identity_matches(
            identity.server_pid,
            &identity.server_started,
        )?;
        println!("idle server alive: {alive}");
        if alive {
            return Err("idle server was not stopped".into());
        }
        return Ok(());
    }
    if args[4] == "watchdog" {
        std::fs::write(root.join("stall.once"), b"stall")?;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(45);
        loop {
            std::thread::sleep(std::time::Duration::from_millis(500));
            if let Ok((current, _)) = HttpServerManager::new(&root).acquire(&backend)
                && current.server_pid != identity.server_pid
            {
                println!("restarted {} {}", current.worker_pid, current.server_pid);
                break;
            }
            if std::time::Instant::now() > deadline {
                return Err("watchdog did not restart the stalled server".into());
            }
        }
    }
    Ok(())
}
