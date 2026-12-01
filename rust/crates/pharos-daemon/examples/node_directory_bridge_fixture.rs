//! Synthetic owner Node with the production directory resolver and fake sessions.
//! Arguments are private test paths; no personal Node state is opened.
use pharos_http::services::{CreateSessionRequest, FakeSessionService, SessionService};
use std::{path::PathBuf, sync::Arc};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let node_dir = PathBuf::from(args.next().ok_or("node directory required")?);
    let device = PathBuf::from(args.next().ok_or("device file required")?);
    let mapping = PathBuf::from(args.next().ok_or("mapping file required")?);
    let owner_token_file = PathBuf::from(args.next().ok_or("owner token file required")?);
    if args.next().is_some()
        || ![&node_dir, &device, &mapping, &owner_token_file]
            .iter()
            .all(|p| p.is_absolute())
    {
        return Err("absolute synthetic fixture paths required".into());
    }
    let identity = pharos_mesh::load_identity(&node_dir)?;
    let signing = pharos_mesh::load_signing_key(&node_dir)?;
    let key = signing.verifying_key();
    let server_node = format!(
        "ed25519:{}",
        key.as_bytes()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    );
    let enrollment = pharos_http::node_directory_mapping::load_enrollment(
        device,
        &identity.device_id,
        &server_node,
    )?;
    let local_id = identity.device_id.clone();
    let discovery = node_dir.join("synthetic-discovery");
    std::fs::create_dir(&discovery)?;
    let mut state = pharos_http::build_node_state(pharos_http::NodeOptions {
        data_dir: node_dir,
        identity,
        session_adapter: pharos_http::SessionAdapterChoice::None,
    })?;
    state.hosts.set_discovery_root(discovery);
    let sessions = Arc::new(FakeSessionService::new(state.events.clone()));
    let session = sessions
        .create_session(CreateSessionRequest {
            host_id: Some(local_id),
            workspace_path: "/tmp/synthetic-directory-fixture".into(),
            ..Default::default()
        })
        .await
        .map_err(|e| format!("cannot create synthetic session: {e:?}"))?;
    state.sessions = sessions;
    let owner_token = pharos_http::node_hitl_grants::read_private_bytes(&owner_token_file)?;
    let owner_token = std::str::from_utf8(&owner_token)?.trim();
    let resolver =
        pharos_http::node_directory_mapping::owner_router(state.clone(), mapping, enrollment)?;
    let app = pharos_daemon::node_daemon::with_node_owner_directory_auth(
        pharos_http::node_router(state).merge(resolver),
        pharos_daemon::AuthToken::new(owner_token)?,
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    println!(
        "{}",
        serde_json::json!({"base":format!("http://{}/",listener.local_addr()?),"sessionId":session.session_id})
    );
    axum::serve(listener, app).await?;
    Ok(())
}
