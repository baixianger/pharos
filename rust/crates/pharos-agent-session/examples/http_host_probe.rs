//! Manual, test-owned managed-server smoke probe; never prints credentials.
use pharos_agent_session::http_host::HttpServerManager;
use pharos_agent_session::http_worker::{HealthProtocol, TmuxBackend, WorkerSpec};
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
fn main() -> Result<(), Box<dyn std::error::Error>> {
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
    let backend = TmuxBackend {
        worker_executable: PathBuf::from(&args[2]),
        spec: WorkerSpec {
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
            protocol: HealthProtocol::JsonBasic {
                path: "/api/info".into(),
                password_env: "OPENCODE_PASSWORD".into(),
                username: "opencode".into(),
            },
        },
    };
    std::fs::create_dir_all(&root)?;
    let (identity, _credential) = HttpServerManager::new(&root)
        .acquire(&backend)
        .map_err(|_| "acquire failed")?;
    println!(
        "{} {} {}",
        identity.worker_pid, identity.server_pid, identity.port
    );
    Ok(())
}
