//! Opt-in acceptance against the signed-in local Codex; creates only a temporary Node-owned session.
use axum::{Router, body::Body, http::{Request, StatusCode}};
use http_body_util::BodyExt;
use pharos_http::{RealOptions,SessionAdapterChoice,api_router,build_real_app_state};
use serde_json::{Value,json};
use tower::ServiceExt;

async fn call(app:&Router, method:&str, path:&str, value:Option<Value>)->(StatusCode,Value) {
    let body=value.map(|v|v.to_string()).unwrap_or_default();
    let response=app.clone().oneshot(Request::builder().method(method).uri(path).header("content-type","application/json").body(Body::from(body)).unwrap()).await.unwrap();
    let status=response.status();let body=response.into_body().collect().await.unwrap().to_bytes();
    (status,serde_json::from_slice(&body).unwrap_or(Value::Null))
}
#[tokio::test(flavor="multi_thread",worker_threads=2)]
#[ignore = "requires real signed-in Codex and sends two harmless marker prompts"]
async fn real_node_config_controls_next_codex_turn() {
    let dir=tempfile::tempdir().unwrap();
    let options=RealOptions::new(dir.path()).with_session_adapter(SessionAdapterChoice::parse("codex").unwrap());
    let app=api_router(build_real_app_state(options).expect("isolated node state"));
    let (status,session)=call(&app,"POST","/api/v1/sessions",Some(json!({"workspacePath":dir.path().to_str().unwrap(),"mode":"safe"}))).await;
    if status != StatusCode::OK { let msg=session["error"]["message"].as_str().unwrap_or(""); println!("create_error_code={} permission_denied={} codex_spawn={} busy={} thread_start={} activity_lock={} data_dir={} sandbox={} credentials={}",session["error"]["code"].as_str().unwrap_or("unknown"),msg.contains("permission denied") || msg.contains("Operation not permitted"),msg.contains("spawn"),msg.contains("busy"),msg.contains("thread/start"),msg.contains("activity"),msg.contains("data dir"),msg.contains("sandbox"),msg.contains("credential")); }
    assert_eq!(status,StatusCode::OK,"create session");
    let sid=session["sessionId"].as_str().expect("session id");
    let path=format!("/api/v1/sessions/{sid}/config");
    let (status,config)=call(&app,"GET",&path,None).await;assert_eq!(status,StatusCode::OK);
    let model=config["inputConfig"]["models"].as_array().unwrap().iter().find(|m|m["reasoningEfforts"].as_array().is_some_and(|a|!a.is_empty())).expect("real model with effort");
    let model_id=model["id"].as_str().unwrap();let effort=model["reasoningEfforts"][0].as_str().unwrap();
    let (status,config)=call(&app,"PATCH",&path,Some(json!({"model":model_id,"reasoningEffort":effort}))).await;assert_eq!(status,StatusCode::OK,"patch config");
    assert_eq!(config["inputConfig"]["model"]["pending"],model_id);assert_eq!(config["inputConfig"]["reasoningEffort"]["pending"],effort);
    for marker in ["PHAROS_INPUT_CONFIG_A", "PHAROS_INPUT_CONFIG_B"] {
        let prompt=format!("Reply with only {marker}. Do not use tools or access files.");
        let (status,turn)=call(&app,"POST",&format!("/api/v1/sessions/{sid}/messages"),Some(json!({"text":prompt}))).await;
        assert_eq!(status,StatusCode::OK,"send marker");
        assert_eq!(turn["sessionId"],sid,"same session");
        assert_eq!(turn["status"],"completed","provider did not complete marker turn");
    }
    let (status,config)=call(&app,"GET",&path,None).await;assert_eq!(status,StatusCode::OK);
    assert!(config["inputConfig"]["model"]["pending"].is_null());assert!(config["inputConfig"]["reasoningEffort"]["pending"].is_null());
    assert_eq!(config["inputConfig"]["model"]["current"],model_id);assert_eq!(config["inputConfig"]["reasoningEffort"]["current"],effort);
    println!("real_node_config: provider_directory=yes patch_pending=yes two_same_session_completed=yes pending_cleared=yes");
}
