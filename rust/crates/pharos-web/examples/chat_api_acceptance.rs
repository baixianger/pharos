//! Owned, provider-disabled HTTP/store acceptance. No real Agent is executed.
use pharos_http::{RealOptions, build_real_app_state};
use pharos_web::{AuthToken, resolve_webui_dir, serve_ephemeral_with_token};
use serde_json::{Value, json};
use std::path::PathBuf;
const OWNER: &str = "non-secret-local-acceptance-fixture";
async fn request(
    client: &reqwest::Client,
    method: reqwest::Method,
    url: &str,
    body: Value,
    member: Option<&str>,
) -> (reqwest::StatusCode, Value) {
    let builder = client.request(method, url).json(&body);
    let builder = if let Some(token) = member {
        builder.header("x-pharos-member-token", token)
    } else {
        builder.bearer_auth(OWNER)
    };
    let r = builder.send().await.expect("local HTTP request");
    let status = r.status();
    let value = r.json().await.expect("API JSON");
    (status, value)
}
#[tokio::main]
async fn main() {
    let output = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .expect("explicit owned output directory required");
    std::fs::create_dir(&output)
        .expect("new owned output directory; existing evidence is never replaced");
    let data = output.join("data");
    let state =
        build_real_app_state(RealOptions::new(&data)).expect("owned provider-disabled state");
    let mut events = state.events.subscribe();
    let (addr, server) = serve_ephemeral_with_token(
        resolve_webui_dir(None).unwrap(),
        state,
        Some(AuthToken::new(OWNER).unwrap()),
    )
    .await
    .unwrap();
    let base = format!("http://{addr}");
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .unwrap();
    let (status,c)=request(&client,reqwest::Method::POST,&format!("{base}/api/v1/channels"),json!({"title":"Owned HTTP acceptance","memberIds":["agent"],"projectIds":[],"idempotencyKey":"channel"}),None).await;
    assert_eq!(status, 201);
    let channel = c["channelId"].as_str().unwrap();
    let mut destinations = vec![(
        format!("{base}/api/v1/channels/{channel}"),
        json!({"kind":"channel","channelId":channel}),
        "MAIN_HTTP_MARKER",
    )];
    for (key, marker) in [("a", "CHILD_A_HTTP_MARKER"), ("b", "CHILD_B_HTTP_MARKER")] {
        let (status, t) = request(
            &client,
            reqwest::Method::POST,
            &format!("{base}/api/v1/channels/{channel}/threads"),
            json!({"title":key,"idempotencyKey":key}),
            None,
        )
        .await;
        assert_eq!(status, 201);
        let thread = t["threadId"].as_str().unwrap();
        destinations.push((
            format!("{base}/api/v1/channels/{channel}/threads/{thread}"),
            json!({"kind":"thread","channelId":channel,"threadId":thread}),
            marker,
        ));
    }
    let mut ids = vec![];
    let mut receipts = vec![];
    for (prefix, scope, marker) in &destinations {
        let (status, message) = request(
            &client,
            reqwest::Method::POST,
            &format!("{prefix}/messages"),
            json!({"text":marker,"targetMemberIds":[],"idempotencyKey":"same-key-in-every-scope"}),
            None,
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(&message["conversation"], scope);
        ids.push(message["id"].clone());
        receipts.push(message["receipt"].clone());
        let (status, list) = request(
            &client,
            reqwest::Method::GET,
            &format!("{prefix}/messages"),
            Value::Null,
            None,
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(list["messages"].as_array().unwrap().len(), 1);
        assert_eq!(list["messages"][0]["text"], *marker);
    }
    let (child, scope, _) = &destinations[1];
    let (status, enrolled) = request(
        &client,
        reqwest::Method::POST,
        &format!("{child}/members/agent/join"),
        json!({"nick":"Test Agent"}),
        None,
    )
    .await;
    assert_eq!(status, 200);
    let token = enrolled["memberToken"]
        .as_str()
        .expect("owned scoped capability");
    let reply = json!({"asMember":"agent","text":"EXPLICIT_AGENT_API_REPLY","messageId":ids[1]});
    let (status, replied) = request(
        &client,
        reqwest::Method::POST,
        &format!("{child}/reply"),
        reply.clone(),
        Some(token),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(&replied["conversation"], scope);
    let (_, retry) = request(
        &client,
        reqwest::Method::POST,
        &format!("{child}/reply"),
        reply,
        Some(token),
    )
    .await;
    assert_eq!(replied["id"], retry["id"]);
    let (cross, _) = request(
        &client,
        reqwest::Method::POST,
        &format!("{}/messages", destinations[0].0),
        json!({"text":"MUST_NOT_PUBLISH"}),
        Some(token),
    )
    .await;
    assert!(cross.is_client_error());
    let (status, _) = request(
        &client,
        reqwest::Method::POST,
        &format!("{child}/members/human/ack"),
        json!({"upToMessageId":replied["id"]}),
        None,
    )
    .await;
    assert_eq!(status, 200);
    let (status, _) = request(
        &client,
        reqwest::Method::POST,
        &format!("{child}/members/agent/revoke"),
        json!({}),
        None,
    )
    .await;
    assert_eq!(status, 200);
    let (revoked, _) = request(
        &client,
        reqwest::Method::GET,
        &format!("{child}/messages"),
        Value::Null,
        Some(token),
    )
    .await;
    assert!(revoked.is_client_error());
    let legacy = client
        .post(format!("{base}/api/v1/threads/old/messages"))
        .json(&json!({"text":"MUST_NOT_PUBLISH"}))
        .send()
        .await
        .unwrap()
        .status();
    assert_eq!(legacy, 410);
    let (_, spec) = request(
        &client,
        reqwest::Method::GET,
        &format!("{base}/openapi.json"),
        Value::Null,
        None,
    )
    .await;
    std::fs::write(
        output.join("openapi.json"),
        serde_json::to_vec_pretty(&spec).unwrap(),
    )
    .unwrap();
    let mut captured = vec![];
    while let Ok(Ok(event)) =
        tokio::time::timeout(std::time::Duration::from_millis(20), events.recv()).await
    {
        captured.push(serde_json::to_value(event).unwrap());
    }
    std::fs::write(
        output.join("events.json"),
        serde_json::to_vec_pretty(&captured).unwrap(),
    )
    .unwrap();
    server.abort();
    let _ = server.await;
    let conn = rusqlite::Connection::open(pharos_chat::resolve_db_path(&data)).unwrap();
    let rows=conn.prepare("SELECT id,channel_id,thread_id,text FROM chat_messages ORDER BY rowid").unwrap().query_map([],|r|Ok(json!({"id":r.get::<_,String>(0)?,"channelId":r.get::<_,String>(1)?,"threadId":r.get::<_,Option<String>>(2)?,"text":r.get::<_,String>(3)?}))).unwrap().collect::<Result<Vec<_>,_>>().unwrap();
    assert_eq!(rows.len(), 4);
    assert!(rows.iter().all(|r| r["text"] != "MUST_NOT_PUBLISH"));
    let integrity: String = conn
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .unwrap();
    assert_eq!(integrity, "ok");
    let fk_count = conn
        .prepare("PRAGMA foreign_key_check")
        .unwrap()
        .query_map([], |_| Ok(()))
        .unwrap()
        .count();
    assert_eq!(fk_count, 0);
    let cursor_count: i64 = conn
        .query_row("SELECT count(*) FROM chat_read_cursors", [], |r| r.get(0))
        .unwrap();
    assert_eq!(cursor_count, 1);
    let result = json!({"boundary":"actual authenticated local HTTP and persisted SQLite; explicit API Agent reply only, no provider execution","contractsVersion":pharos_api::CONTRACTS_VERSION,"destinations":destinations.iter().map(|(_,s,_)|s).collect::<Vec<_>>(),"messageIds":ids,"receipts":receipts,"crossScopeStatus":cross.as_u16(),"revokedStatus":revoked.as_u16(),"legacyStatus":legacy.as_u16(),"replyId":replied["id"],"replyRetryId":retry["id"],"eventCount":captured.len(),"readCursorCount":cursor_count,"integrity":integrity,"foreignKeyViolations":fk_count,"rows":rows});
    std::fs::write(
        output.join("acceptance.json"),
        serde_json::to_vec_pretty(&result).unwrap(),
    )
    .unwrap();
    println!("Owned HTTP/store acceptance saved in {}", output.display());
}
