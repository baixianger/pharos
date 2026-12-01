//! Shared daemon startup for the headless CLI and the existing web entry.
use crate::AuthToken;
use clap::Parser;
use pharos_http::services::SessionAdapterChoice;
use std::{net::SocketAddr, path::PathBuf};
use tracing_subscriber::EnvFilter;

pub use pharos_agent_session::http_worker::run_guarded_child_if_requested;

type Error = Box<dyn std::error::Error + Send + Sync>;

pub struct DaemonOptions {
    pub addr: SocketAddr,
    pub data_dir: Option<PathBuf>,
    pub session_adapter: String,
    pub fake: bool,
    pub token: Option<String>,
}

#[derive(Parser)]
#[command(
    name = "pharos serve",
    about = "Run the single Pharos daemon without a UI"
)]
struct HeadlessArgs {
    #[arg(long, env = "PHAROS_ADDR", default_value = "127.0.0.1:18790")]
    addr: SocketAddr,
    #[arg(long, env = "PHAROS_DATA_DIR")]
    data_dir: Option<PathBuf>,
    #[arg(long, env = "PHAROS_SESSION_ADAPTER", default_value = "none")]
    session_adapter: String,
    /// Bearer token for the combined daemon API.
    #[arg(
        long,
        env = "PHAROS_TOKEN",
        hide_env_values = true,
        conflicts_with = "owner_token_file"
    )]
    token: Option<String>,
    /// Private owner token file; required for Node. Combined listeners may use --token.
    #[arg(long)]
    owner_token_file: Option<PathBuf>,
    /// Runtime role; combined is the default. Node requires a private owner
    /// token and loopback HTTP. Stop Node before changing paired configuration.
    #[arg(long, value_parser = ["combined", "node"], default_value = "combined")]
    role: String,
    /// Dedicated Node data root, separate from the combined daemon root.
    #[arg(long)]
    node_data_dir: Option<PathBuf>,
    /// Explicitly run Node locally without paired control transport.
    #[arg(long)]
    disable_control: bool,
}

fn validate_headless_args(args: &HeadlessArgs) -> Result<(), &'static str> {
    if args.role == "node" {
        if args.token.is_some() {
            return Err(
                "--token / PHAROS_TOKEN is for combined mode; use --owner-token-file for Node",
            );
        }
        if args.node_data_dir.is_none() {
            return Err("--node-data-dir is required for --role node");
        }
        if args.owner_token_file.is_none() {
            return Err("--owner-token-file is required for --role node");
        }
        if args.data_dir.is_some() {
            return Err(
                "--data-dir / PHAROS_DATA_DIR is for combined mode; use --node-data-dir for Node",
            );
        }
        if !args.addr.ip().is_loopback() {
            return Err("Node HTTP must bind loopback");
        }
    } else if args.node_data_dir.is_some() || args.disable_control {
        return Err("--node-data-dir and --disable-control require --role node");
    }
    Ok(())
}

pub fn run_cli(arguments: Vec<String>) -> std::process::ExitCode {
    let args = match HeadlessArgs::try_parse_from(
        std::iter::once("pharos serve".to_owned()).chain(arguments),
    ) {
        Ok(args) => args,
        Err(error) => {
            let code = error.exit_code();
            let _ = error.print();
            return std::process::ExitCode::from(code as u8);
        }
    };
    let result = (|| -> Result<(), Error> {
        validate_headless_args(&args)?;
        if args.role == "node" {
            let data_dir = args
                .node_data_dir
                .ok_or("--node-data-dir is required for --role node")?;
            let token_file = args
                .owner_token_file
                .ok_or("--owner-token-file is required for --role node")?;
            if args.data_dir.is_some() {
                return Err("--data-dir / PHAROS_DATA_DIR is for combined mode; use --node-data-dir for Node".into());
            }
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()?;
            return runtime.block_on(crate::node_daemon::run(
                crate::node_daemon::NodeDaemonOptions {
                    addr: args.addr,
                    data_dir,
                    token_file,
                    session_adapter: args.session_adapter,
                    control_enabled: !args.disable_control,
                },
            ));
        }
        if args.node_data_dir.is_some() || args.disable_control {
            return Err("--node-data-dir and --disable-control require --role node".into());
        }
        let token = args
            .owner_token_file
            .map(std::fs::read_to_string)
            .transpose()?
            .or(args.token);
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()?;
        runtime.block_on(run(DaemonOptions {
            addr: args.addr,
            data_dir: args.data_dir,
            session_adapter: args.session_adapter,
            fake: false,
            token,
        }))
    })();
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("pharos serve: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}

pub async fn run(options: DaemonOptions) -> Result<(), Error> {
    let _instance = pharos_mesh::HostDaemonLease::acquire()?;
    let _ = tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(EnvFilter::from_default_env().add_directive("info".parse()?))
        .try_init();
    // Single data dir for Thread replica, goals and the pending-approval store.
    // The explicit data directory and PHAROS_DATA_DIR take precedence.
    let data_dir = crate::resolve_data_dir(options.data_dir)?;

    // A blank token is a configuration error, not "no auth".
    let token = match options.token.as_deref() {
        Some(raw) => {
            Some(AuthToken::new(raw).map_err(|error| format!("invalid --token: {error}"))?)
        }
        None => None,
    };

    crate::validate_bind(options.addr, token.as_ref())?;
    if !options.addr.ip().is_loopback() && token.is_some() {
        tracing::warn!(
            addr = %options.addr,
            "Pharos daemon binding a non-loopback address; API requires the bearer token"
        );
    }
    if options.addr.ip().is_unspecified() {
        tracing::warn!(
            addr = %options.addr,
            "Pharos daemon binding 0.0.0.0/::; make sure the token is only shared over a trusted network"
        );
    }

    let session_adapter = SessionAdapterChoice::parse(&options.session_adapter)?;

    let mut state = if options.fake {
        if options.session_adapter != "none" {
            tracing::warn!(
                session_adapter = %options.session_adapter,
                "Pharos daemon --fake: --session-adapter is ignored (fake in-memory sessions are used)"
            );
        }
        tracing::warn!(
            data_dir = %data_dir.display(),
            "Pharos daemon --fake: using in-memory SqliteChatStore + FakeSessionService; \
             Thread/Session data will NOT persist (pending approvals still persist)"
        );
        crate::warn_fake_services();
        crate::persistent_app_state(&data_dir)?
    } else {
        tracing::info!(
            data_dir = %data_dir.display(),
            session_adapter = session_adapter.as_str(),
            "Pharos daemon using real durable S1/S2 services"
        );
        crate::real_app_state(&data_dir, session_adapter)?
    };

    let machine_mesh = if options.fake {
        None
    } else {
        pharos_http::machine_mesh::start_machine_mesh(&mut state, &data_dir.join("mesh"))
            .await
            .map_err(|error| {
                pharos_agent_session::http_worker::shutdown_owned_servers();
                format!("{error:?}")
            })?;
        state.machine_mesh_controller()
    };

    tracing::info!(
        addr = %options.addr,
        data_dir = %data_dir.display(),
        fake = options.fake,
        auth = token.is_some(),
        "Pharos daemon listening"
    );

    let result = crate::serve_with_token(options.addr, state, token).await;
    let mesh_result = match machine_mesh {
        Some(controller) => controller
            .shutdown()
            .await
            .map_err(|error| format!("{error:?}")),
        None => Ok(()),
    };
    pharos_agent_session::http_worker::shutdown_owned_servers();
    result?;
    mesh_result?;
    Ok(())
}

#[cfg(test)]
mod node_role_tests {
    use super::*;
    #[test]
    fn headless_role_is_explicit_and_defaults_to_combined() {
        let combined = HeadlessArgs::try_parse_from(["pharos serve"]).unwrap();
        assert_eq!(combined.role, "combined");
        let node = HeadlessArgs::try_parse_from([
            "pharos serve",
            "--role",
            "node",
            "--node-data-dir",
            "/tmp/node",
            "--owner-token-file",
            "/tmp/owner",
            "--disable-control",
        ])
        .unwrap();
        assert_eq!(node.role, "node");
        assert!(node.disable_control);
        assert!(HeadlessArgs::try_parse_from(["pharos serve", "--role", "invalid"]).is_err());
        assert!(
            validate_headless_args(
                &HeadlessArgs::try_parse_from(["pharos serve", "--role", "node"]).unwrap()
            )
            .is_err()
        );
        assert!(
            validate_headless_args(
                &HeadlessArgs::try_parse_from([
                    "pharos serve",
                    "--role",
                    "node",
                    "--node-data-dir",
                    "/tmp/node"
                ])
                .unwrap()
            )
            .is_err()
        );
        assert!(
            validate_headless_args(
                &HeadlessArgs::try_parse_from([
                    "pharos serve",
                    "--role",
                    "node",
                    "--node-data-dir",
                    "/tmp/node",
                    "--owner-token-file",
                    "/tmp/token",
                    "--addr",
                    "0.0.0.0:18790"
                ])
                .unwrap()
            )
            .is_err()
        );
        assert!(
            validate_headless_args(
                &HeadlessArgs::try_parse_from(["pharos serve", "--disable-control"]).unwrap()
            )
            .is_err()
        );
    }
}
