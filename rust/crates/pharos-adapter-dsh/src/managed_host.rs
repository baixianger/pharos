//! DSH provider configuration for the shared direct-child HTTP supervisor.
//!
//! This path never opens the user's DSH home, launch token or control socket.
use crate::host::{DEFAULT_MODEL_PATCH, DshHostConfig, dirs_dsh_user_home};
use pharos_agent_session::AdapterError;
use pharos_agent_session::http_host::{AcquireError, HttpServerBackend, HttpServerManager};
use pharos_agent_session::http_worker::{
    HealthProtocol, ManagedBackend, PrivateEndpoint, WorkerSpec, runtime_state_dir,
};
use std::fs;
use std::path::Path;

pub struct ManagedDshHost {
    backend: ManagedBackend,
    endpoint: PrivateEndpoint,
}
impl ManagedDshHost {
    pub fn start(config: DshHostConfig) -> Result<Self, AdapterError> {
        if !config.extra_env.is_empty() {
            return Err(AdapterError::new(
                "managed DSH does not accept inline environment values",
            ));
        }
        // Refuse explicit accidental selection of the user's real DSH home.
        if let Some(home) = std::env::var_os("HOME") {
            let user_dsh = Path::new(&home).join(".dsh");
            if config.dsh_home == user_dsh
                || (config.dsh_home.exists()
                    && user_dsh.exists()
                    && config.dsh_home.canonicalize().ok() == user_dsh.canonicalize().ok())
            {
                return Err(AdapterError::new(
                    "managed DSH home must not be the user's DSH home",
                ));
            }
        }
        fs::create_dir_all(&config.dsh_home)
            .map_err(|_| AdapterError::new("cannot create isolated DSH home"))?;
        fs::create_dir_all(&config.workspace)
            .map_err(|_| AdapterError::new("cannot create isolated DSH workspace"))?;
        let patch = match config.model_patch {
            Some(path) => path,
            None => {
                let path = config.dsh_home.join("pharos-model.patch.yml");
                if !path.exists() {
                    fs::write(&path, DEFAULT_MODEL_PATCH)
                        .map_err(|_| AdapterError::new("cannot write isolated DSH model patch"))?;
                }
                path
            }
        };
        let root = runtime_state_dir(&config.dsh_home, "dsh", "default")
            .map_err(|_| AdapterError::new("cannot create private DSH runtime"))?;
        let backend = ManagedBackend::new(WorkerSpec {
            instance: "dsh:default".into(),
            state_dir: root.clone(),
            executable: config.executable,
            arguments: vec![
                "--profile".into(),
                "web".into(),
                "--patch".into(),
                patch.to_string_lossy().into_owned(),
                "--no-open".into(),
                "--port".into(),
                "{port}".into(),
                "--host".into(),
                "127.0.0.1".into(),
            ],
            working_dir: config.workspace,
            isolated_home: Some(config.dsh_home),
            env_aliases: vec![("OPENCODE_API_KEY".into(), "OPENCODE_GO_API_KEY".into())],
            // The managed Host never inherits the user's environment, and the
            // provider key usually lives in ~/.dsh/.credentials.yaml rather
            // than in an env var. Read it at spawn time; the ledger sees only
            // this path.
            env_from_file: vec![(
                dirs_dsh_user_home().map(|home| home.join(".credentials.yaml")).unwrap_or_default(),
                "OPENCODE_GO_API_KEY".into(),
            )],
            protocol: HealthProtocol::LaunchTokenRpc {
                startup_marker: "dsh web: http://127.0.0.1:".into(),
                method: "session/list".into(),
                args: serde_json::json!({"_request":{}}),
            },
        });
        let manager = HttpServerManager::new(&root);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(25);
        let endpoint = loop {
            match manager.acquire(&backend) {
                Ok((_, endpoint)) => break endpoint,
                Err(AcquireError::Unhealthy(_)) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(std::time::Duration::from_millis(250));
                }
                Err(_) => {
                    return Err(AdapterError::new(
                        "managed DSH server unavailable; inspect its private ownership state",
                    ));
                }
            }
        };
        Ok(Self { backend, endpoint })
    }
    pub fn port(&self) -> u16 {
        self.endpoint.identity.port
    }
    pub fn token(&self) -> &str {
        &self.endpoint.credential
    }
    /// False if the worker restarted its server: callers must rebuild the
    /// cookie and event stream before submitting any further input.
    pub fn is_running(&mut self) -> bool {
        self.backend
            .connect_and_check(&self.endpoint.identity)
            .is_ok_and(|(identity, _)| identity == self.endpoint.identity)
    }
}
