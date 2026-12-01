//! `pharos-web` — S4 static Web UI + HTTP/WS API binary.
//!
//! By default the binary serves **real** durable S1/S2 services built through
//! `pharos_http::services::build_real_app_state` (Thread replica under
//! `--data-dir`, optional live Session adapter via `--session-adapter`).
//! `--fake` is an explicit, logged opt-in to the in-memory fixture Thread /
//! Session services; pending HITL approvals are **still persisted** to
//! `<data-dir>/pending-approvals.json` in both modes.
//!
//! Non-loopback binds require `--token` / `PHAROS_WEB_TOKEN`; the API then
//! requires a bearer token while the static page and `/health` stay reachable.
//!
//! Data dir env priority: `--data-dir` > `PHAROS_WEB_DATA_DIR` (primary) >
//! `PHAROS_DATA_DIR` (legacy compat) > platform default.

use std::net::SocketAddr;
use std::path::PathBuf;

use clap::Parser;
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(
    name = "pharos-web",
    about = "Pharos S4 web server (HTTP/WS + static UI)"
)]
struct Args {
    /// Listen address (default 127.0.0.1:18790). Non-loopback binds require a token.
    #[arg(long, env = "PHAROS_WEB_ADDR", default_value = "127.0.0.1:18790")]
    addr: SocketAddr,

    /// Static Web UI root (defaults to repo `apps/web/dist`). Overrides PHAROS_WEBUI_DIR.
    #[arg(long, env = "PHAROS_WEBUI_DIR")]
    webui_dir: Option<PathBuf>,

    /// Host data dir (Thread replica + goals + pending-approvals.json).
    /// Primary env: PHAROS_WEB_DATA_DIR; legacy PHAROS_DATA_DIR still honored.
    #[arg(long, env = "PHAROS_WEB_DATA_DIR")]
    data_dir: Option<PathBuf>,

    /// Use in-memory *fake* Thread/Session services instead of the real durable
    /// backend. Pending HITL approvals are still persisted to `--data-dir`.
    #[arg(long)]
    fake: bool,

    /// Bearer token required on API routes. Also PHAROS_WEB_TOKEN.
    #[arg(long, env = "PHAROS_WEB_TOKEN")]
    token: Option<String>,

    /// Live vendor Session adapter: `none`, `codex`, `dsh`, `cursor-acp`,
    /// `cursor` (argv, no HITL), `claude`, or `agy` (default `none`).
    #[arg(long, env = "PHAROS_WEB_SESSION_ADAPTER", default_value = "none")]
    session_adapter: String,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    if pharos_agent_session::http_worker::run_guarded_child_if_requested()? {
        return Ok(());
    }
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env().add_directive("info".parse()?))
        .init();

    let args = Args::parse();
    let webui_dir = pharos_web::resolve_webui_dir(args.webui_dir)?;

    pharos_web::daemon::run(pharos_web::daemon::DaemonOptions {
        addr: args.addr,
        data_dir: args.data_dir,
        session_adapter: args.session_adapter,
        fake: args.fake,
        token: args.token,
        webui_dir: Some(webui_dir),
    })
    .await
}
