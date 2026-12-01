//! Synthetic-only owner Node for the cross-component HITL HTTP fixture.
//! All paths, credentials and card contents must be disposable test inputs.
use pharos_http::node_hitl_grants::{HitlBinding, LocalHitlGrants};
use serde_json::json;
use std::{path::PathBuf, sync::Arc};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let root = PathBuf::from(args.next().ok_or("fixture root required")?);
    let grant_path = PathBuf::from(args.next().ok_or("fixture grant required")?);
    let node_id = args.next().ok_or("fixture node ID required")?;
    if args.next().is_some() || !root.is_absolute() || !grant_path.is_absolute() {
        return Err("invalid fixture arguments".into());
    }
    std::fs::create_dir_all(&root)?;
    let identity = serde_json::from_value(
        json!({"deviceId":node_id,"displayName":"Synthetic fixture","trustGroupId":"fixture","membershipEpoch":1,"signingPublicKeyB64":"fixture","roles":["host"]}),
    )?;
    let mut state = pharos_http::build_node_state(pharos_http::NodeOptions {
        data_dir: root,
        identity,
        session_adapter: pharos_http::SessionAdapterChoice::None,
    })?;
    state.sessions = Arc::new(pharos_http::services::FakeSessionService::new(
        state.events.clone(),
    ));
    state
        .approvals
        .record(pharos_api::ApprovalRequest {
            approval_id: "fixture-native-approval".into(),
            session_id: "fake-session-1".into(),
            native: pharos_api::NativeRef::new(
                pharos_api::Provider::Dsh,
                pharos_api::Transport::EventWaterfall,
                "approval/request",
            ),
            kind: pharos_api::ApprovalKind::ToolPermission {
                tool_name: "synthetic-tool".into(),
                params: json!({"command":"SYNTHETIC_SELECTED_COMMAND"}),
                explanation: Some("Synthetic test only".into()),
            },
            available_choices: Some(vec!["rejected".into()]),
        })
        .await
        .map_err(|_| "cannot create synthetic approval")?;
    // The test supplies only synthetic owner/scope values in the private grant.
    let grant: serde_json::Value = serde_json::from_slice(&std::fs::read(&grant_path)?)?;
    let get = |key: &str| -> Result<String, Box<dyn std::error::Error>> {
        Ok(grant[key]
            .as_str()
            .ok_or("invalid fixture grant")?
            .to_owned())
    };
    let binding = HitlBinding {
        grant_id: get("grantId")?,
        revision: grant["revision"].as_u64().ok_or("invalid revision")?,
        tenant: get("tenant")?,
        channel: get("channel")?,
        node_id: get("nodeId")?,
        session_ref: get("sessionRef")?,
        owner_principal: get("ownerPrincipal")?,
    };
    let refs = LocalHitlGrants::new(&grant_path, node_id.clone())?
        .references(&state, &binding)
        .await?;
    let router = pharos_daemon::auth::with_node_owner_auth(
        pharos_http::node_hitl_grants::owner_bridge(state, grant_path, node_id)?,
        pharos_daemon::AuthToken::new("synthetic-owner-token")?,
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    println!(
        "{}",
        json!({"base":format!("http://{}/",listener.local_addr()?),"cards":refs})
    );
    axum::serve(listener, router).await?;
    Ok(())
}
