mod agent_status_openapi;
mod chat_openapi;
mod kanban_openapi;
mod node_directory_resolve_schema;
mod node_ios_priority_openapi;
mod node_lan_schema;
mod node_receipt_schema;
mod node_update_schema;
mod server_agent_schema;
mod server_auth_schema;
mod server_channel_stream_schema;
mod server_collaboration_schema;
mod server_connection_schema;
mod server_directory_schema;
mod server_feedback_schema;
mod server_feedback_security_schema;
mod server_files_schema;
mod server_guest_invitation_schema;
mod server_guest_pending_schema;
mod server_guest_stream_schema;
mod server_human_request_schema;
mod server_identity_openapi;
mod server_invitation_schema;
mod server_model_keys_schema;
mod server_native_human_schema;
mod server_node_stream_schema;
mod server_nodes_openapi;
mod server_organization_schema;
mod server_product_feedback_evidence_schema;
mod server_superagent_schema;
mod server_task_schema;
mod server_webhook_schema;
mod session_creation_schema;
mod tenant_projects_openapi;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OpenApiAuthProfile {
    #[default]
    Bare,
    Protected,
}

pub fn openapi_json() -> serde_json::Value {
    openapi_json_for_profile(OpenApiAuthProfile::Bare)
}

pub fn openapi_json_for_profile(profile: OpenApiAuthProfile) -> serde_json::Value {
    let mut doc = crate::openapi_stub_json();
    doc["x-pharos-openapi-auth-profile"] = serde_json::json!(match profile {
        OpenApiAuthProfile::Bare => "bare",
        OpenApiAuthProfile::Protected => "protected",
    });
    // Additive: the frozen Phase-0 stub lacks the S2 approval snapshot route.
    if let Some(paths) = doc.get_mut("paths").and_then(|value| value.as_object_mut()) {
        paths.insert(
            "/api/v1/approvals".to_string(),
            serde_json::json!({
                "get": {
                    "operationId": "listPendingApprovals",
                    "description": "Durable current pending HITL approvals (page load / WS reconnect snapshot)",
                    "parameters": [
                        {
                            "name": "state",
                            "in": "query",
                            "required": false,
                            "schema": { "type": "string", "enum": ["pending"] }
                        },
                        {
                            "name": "sessionId",
                            "in": "query",
                            "required": false,
                            "schema": { "type": "string" }
                        }
                    ],
                    "responses": { "200": { "description": "PendingApprovalListResponse" } }
                }
            }),
        );
    }
    // Additive: web-endpoints routes (thread bindings, session config,
    // lifecycle, attachments, member settings). The frozen stub above is not
    // modified.
    if let Some(paths) = doc.get_mut("paths").and_then(|value| value.as_object_mut()) {
        for (path, spec) in web_endpoint_openapi_paths() {
            paths.insert(path, spec);
        }
    }
    install_session_config_schemas(&mut doc);
    // Additive: routes the router has always served but the frozen Phase-0
    // stub omits. Operations are merged into existing path objects so the
    // methods the base stub documents stay intact. The canonical collaboration
    // installer below supplies Channel/child routes and legacy 410 responses.
    for (path, method, spec) in router_served_openapi_operations() {
        merge_openapi_operation(&mut doc, path, method, spec);
    }
    chat_openapi::install(&mut doc);
    agent_status_openapi::install(&mut doc);
    kanban_openapi::install(&mut doc, profile);
    node_directory_resolve_schema::install(&mut doc);
    node_receipt_schema::install(&mut doc);
    complete_local_session_contracts(&mut doc);
    node_ios_priority_openapi::install(&mut doc);
    node_lan_schema::install(&mut doc);
    node_update_schema::install(&mut doc);
    session_creation_schema::install(&mut doc, false);
    finalize(&mut doc);
    doc
}

fn complete_local_session_contracts(doc: &mut serde_json::Value) {
    use serde_json::json;
    let paths = [
        ("/api/v1/sessions/{sessionId}/delivery-options", "get"),
        ("/api/v1/sessions/{sessionId}/history-page", "get"),
        ("/api/v1/sessions/{sessionId}/queue/native", "post"),
        (
            "/api/v1/sessions/{sessionId}/queue/native/requests/{requestId}",
            "get",
        ),
        ("/api/v1/sessions/{sessionId}/messages/live", "post"),
        ("/api/v1/sessions/{sessionId}/commands/native", "post"),
    ];
    doc["paths"][paths[1].0]["get"]["responses"]["200"]["content"]["application/json"]["schema"]["properties"]["turns"]["items"] = json!({"$ref":"#/components/schemas/NodeReceiptTurn"});
    doc["paths"][paths[4].0]["post"]["responses"]["200"]["content"] = json!({"application/json":{"schema":{"$ref":"#/components/schemas/NodeReceiptTurn"}}});
    doc["paths"][paths[5].0]["post"]["responses"]["200"]["content"] = json!({"application/json":{"schema":{"$ref":"#/components/schemas/NodeReceiptTurn"}}});
    // SendSessionMessageRequest accepts unknown fields, unlike NativeQueueRequest.
    doc["paths"][paths[4].0]["post"]["requestBody"]["content"]["application/json"]["schema"]
        .as_object_mut().unwrap().remove("additionalProperties");
    for (path, method) in paths {
        let op = &mut doc["paths"][path][method];
        op["x-pharos-schema-status"] = json!("complete");
        op["x-pharos-role"] = json!("node");
        op["security"] = json!([{"PharosOwnerBearer":[]}]);
        for status in ["400", "401", "403", "404", "409", "502", "503"] {
            if op["responses"].get(status).is_none() {
                op["responses"][status] = json!({"description":"Request failed"});
            }
            op["responses"][status]["content"] = json!({"application/json":{"schema":{"$ref":"#/components/schemas/NodeReceiptError"}},"text/plain":{"schema":{"type":"string"}}});
        }
        op["responses"]["401"] = json!({"description":"Owner authentication required","content":{"application/json":{"schema":{"type":"object","required":["error"],"properties":{"error":{"type":"object","required":["code","message"],"properties":{"code":{"const":"unauthorized"},"message":{"type":"string"}}}}}}}});
        if method == "post" {
            op["responses"]["422"] = json!({"description":"Invalid JSON request body","content":{"text/plain":{"schema":{"type":"string"}}}});
            op["responses"]["415"] = json!({"description":"Unsupported request content type","content":{"text/plain":{"schema":{"type":"string"}}}});
        }
    }
}

/// Separate Server role document; does not claim Node or combined routes.
pub fn server_openapi_json() -> serde_json::Value {
    let mut doc = crate::openapi_stub_json();
    doc["paths"] = serde_json::json!({});
    doc["openapi"] = serde_json::json!("3.1.0");
    doc["x-pharos-role"] = serde_json::json!("server");
    server_identity_openapi::install(&mut doc);
    tenant_projects_openapi::install(&mut doc);
    server_nodes_openapi::install(&mut doc);
    server_collaboration_schema::install(&mut doc);
    server_channel_stream_schema::install(&mut doc);
    server_agent_schema::install(&mut doc);
    server_invitation_schema::install(&mut doc);
    server_task_schema::install(&mut doc);
    server_superagent_schema::install(&mut doc);
    server_human_request_schema::install(&mut doc);
    server_product_feedback_evidence_schema::install(&mut doc);
    server_organization_schema::install(&mut doc);
    server_guest_pending_schema::install(&mut doc);
    server_guest_invitation_schema::install(&mut doc);
    server_guest_stream_schema::install(&mut doc);
    server_feedback_schema::install(&mut doc);
    server_native_human_schema::install(&mut doc);
    server_feedback_security_schema::install(&mut doc);
    server_directory_schema::install(&mut doc);
    server_webhook_schema::install(&mut doc);
    server_connection_schema::install(&mut doc);
    server_model_keys_schema::install(&mut doc);
    server_auth_schema::install(&mut doc);
    server_files_schema::install(&mut doc);
    server_node_stream_schema::install(&mut doc);
    session_creation_schema::install(&mut doc, true);
    finalize(&mut doc);
    doc
}

/// OpenAPI operations served by the HTTP router but absent from the frozen stub.
fn router_served_openapi_operations() -> Vec<(&'static str, &'static str, serde_json::Value)> {
    vec![
        (
            "/api/v1/sessions",
            "post",
            serde_json::json!({
                "operationId": "createSession",
                "responses": {
                    "200": {"description": "SessionSummary"},
                    "400": {"description": "invalidRequest"}
                }
            }),
        ),
        (
            "/api/v1/sessions/{sessionId}",
            "get",
            serde_json::json!({
                "operationId": "getSession",
                "responses": {
                    "200": {"description": "SessionSummary"},
                    "404": {"description": "sessionNotFound"}
                }
            }),
        ),
        (
            "/api/v1/sessions/{sessionId}",
            "delete",
            serde_json::json!({
                "operationId": "deleteSession",
                "responses": {
                    "200": {"description": "SessionLifecycleResponse"},
                    "400": {"description": "invalidRequest"},
                    "404": {"description": "sessionNotFound"},
                    "409": {"description": "sessionActive | idempotencyConflict"},
                    "502": {"description": "unsupportedOperation"}
                }
            }),
        ),
        (
            "/api/v1/sessions/{sessionId}/history",
            "get",
            serde_json::json!({
                "operationId": "sessionHistory",
                "responses": {
                    "200": {"description": "CanonicalTurn[] (Pharos-managed turns only)"},
                    "400": {"description": "invalidRequest (including ambiguous native identity)"},
                    "404": {"description": "sessionNotFound"},
                    "502": {"description": "unsupportedOperation (native transcript reading unsupported) or backendUnreachable"}
                }
            }),
        ),
        (
            "/api/v1/sessions/{sessionId}/delivery-options",
            "get",
            serde_json::json!({"operationId":"sessionDeliveryOptions","parameters":[{"name":"sessionId","in":"path","required":true,"schema":{"type":"string"}}],"responses":{"200":{"description":"Owner-scoped delivery options","content":{"application/json":{"schema":{"type":"object","required":["sessionId","provider","mode","reason"],"properties":{"sessionId":{"type":"string"},"provider":{"type":"string"},"mode":{"enum":["live","nativeQueue","dormant","readOnly"]},"reason":{"type":["string","null"]}}}}}},"404":{"description":"sessionNotFound"}}}),
        ),
        (
            "/api/v1/sessions/{sessionId}/queue/native",
            "post",
            serde_json::json!({"operationId":"enqueueNativeSessionMessage","description":"At most one native queue/add per scoped requestId. queued means accepted, not completed; unknown must not be replayed.","parameters":[{"name":"sessionId","in":"path","required":true,"schema":{"type":"string"}}],"requestBody":{"required":true,"content":{"application/json":{"schema":{"type":"object","additionalProperties":false,"required":["text","requestId"],"properties":{"text":{"type":"string","maxLength":65536},"requestId":{"type":"string","maxLength":128}}}}}},"responses":{"200":{"description":"NativeQueueReceipt: queued or unknown","content":{"application/json":{"schema":{"type":"object","required":["sessionId","requestId","state","submissionId"],"properties":{"sessionId":{"type":"string"},"requestId":{"type":"string"},"state":{"enum":["queued","unknown"]},"submissionId":{"type":["string","null"]}}}}}},"400":{"description":"invalidRequest"},"409":{"description":"idempotencyConflict"},"502":{"description":"unsupportedOperation"}}}),
        ),
        (
            "/api/v1/sessions/{sessionId}/queue/native/requests/{requestId}",
            "get",
            serde_json::json!({"operationId":"getNativeSessionQueueReceipt","parameters":[{"name":"sessionId","in":"path","required":true,"schema":{"type":"string"}},{"name":"requestId","in":"path","required":true,"schema":{"type":"string"}}],"responses":{"200":{"description":"NativeQueueReceipt: queued or unknown","content":{"application/json":{"schema":{"type":"object","required":["sessionId","requestId","state","submissionId"],"properties":{"sessionId":{"type":"string"},"requestId":{"type":"string"},"state":{"enum":["queued","unknown"]},"submissionId":{"type":["string","null"]}}}}}},"404":{"description":"receipt not found"}}}),
        ),
        (
            "/api/v1/sessions/{sessionId}/messages/live",
            "post",
            serde_json::json!({"operationId":"sendLiveSessionMessage", "description":"Owner-only: by default sends only to a currently owned live session. resumeSourceBound explicitly consents to recovery with on-request approval and read-only sandbox; unknown outcomes must not be retried.",
                "parameters":[{"name":"sessionId","in":"path","required":true,"schema":{"type":"string"}}],
                "requestBody":{"required":true,"content":{"application/json":{"schema":{"type":"object","additionalProperties":false,"required":["text"],"properties":{"text":{"type":"string"},"requestId":{"type":["string","null"]},"resumeSourceBound":{"type":"boolean","default":false,"description":"Explicitly consent to on-request approval and read-only sandbox; requires requestId."}}}}}},
                "responses":{"200":{"description":"CanonicalTurn"},"400":{"description":"invalidRequest"},"404":{"description":"sessionNotFound"},"422":{"description":"invalid request body"},"502":{"description":"unsupportedOperation"},"503":{"description":"notDispatched or maintenance"}}
            }),
        ),
        (
            "/api/v1/sessions/{sessionId}/commands/native",
            "post",
            serde_json::json!({"operationId":"sendNativeSessionCommand", "description":"Owner-only: dispatch an advertised command to the currently owned live provider session. Never retry an unknown outcome.",
                "parameters":[{"name":"sessionId","in":"path","required":true,"schema":{"type":"string"}}],
                "requestBody":{"required":true,"content":{"application/json":{"schema":{"type":"object","additionalProperties":false,"required":["text","requestId"],"properties":{"text":{"type":"string"},"requestId":{"type":"string"}}}}}},
                "responses":{"200":{"description":"CanonicalTurn"},"400":{"description":"invalidRequest"},"404":{"description":"sessionNotFound"},"502":{"description":"unsupportedOperation"}}
            }),
        ),
        (
            "/api/v1/sessions/{sessionId}/history-page",
            "get",
            serde_json::json!({
                "operationId": "sessionHistoryPage",
                "parameters": [
                    {"name":"sessionId","in":"path","required":true,"schema":{"type":"string"}},
                    {"name":"cursor","in":"query","required":false,"schema":{"type":"string","maxLength":4096}},
                    {"name":"limit","in":"query","required":false,"schema":{"type":"integer","minimum":1,"maximum":100,"default":30}}
                ],
                "responses": {
                    "200": {"description":"Owner-local chronological history page; nextCursor reads older turns. Native Codex projects user and assistant text only; empty createdAt and turnNumber 0 mean unavailable.", "content":{"application/json":{"schema":{"type":"object","required":["turns","nextCursor","capabilities"],"properties":{"turns":{"type":"array","items":{"type":"object"}},"nextCursor":{"type":["string","null"]},"capabilities":{"type":"object","required":["readHistory","sendMessage"],"properties":{"readHistory":{"type":"boolean"},"sendMessage":{"type":"boolean"}}}}}}}},
                    "400": {"description":"invalidRequest"}, "404": {"description":"sessionNotFound"},
                    "502": {"description":"unsupportedOperation"}
                }
            }),
        ),
        (
            "/api/v1/sessions/{sessionId}/steer",
            "post",
            serde_json::json!({
                "operationId": "steerSession",
                "responses": {
                    "200": {"description": "ok"},
                    "404": {"description": "sessionNotFound"}
                }
            }),
        ),
        (
            "/api/v1/inventory/sessions",
            "get",
            serde_json::json!({
                "operationId": "sessionInventory",
                "responses": {
                    "200": {"description": "Session inventory snapshot"}
                }
            }),
        ),
        (
            "/api/v1/questions",
            "get",
            serde_json::json!({
                "operationId": "listPendingQuestions",
                "description": "Durable pending questions (separate family from approvals)",
                "parameters": [
                    {"name": "state", "in": "query", "required": false, "schema": {"type": "string", "enum": ["pending", "resolved"]}},
                    {"name": "sessionId", "in": "query", "required": false, "schema": {"type": "string"}}
                ],
                "responses": {"200": {"description": "QuestionListResponse"}}
            }),
        ),
        (
            "/api/v1/server-questions/{requestId}/resolve",
            "post",
            serde_json::json!({"operationId":"resolveServerQuestion", "responses":{"200":{"description":"Server-scoped question answered"},"409":{"description":"Already answered or no live request"}}}),
        ),
        (
            "/api/v1/server-questions/{requestId}/dismiss",
            "post",
            serde_json::json!({"operationId":"dismissServerQuestion", "responses":{"200":{"description":"Stale server question dismissed"},"409":{"description":"Question is still active"}}}),
        ),
        (
            "/api/v1/server-questions/{requestId}/external/{fieldId}",
            "get",
            serde_json::json!({"operationId":"serverQuestionExternalUrl", "responses":{"200":{"description":"Ephemeral external link; no-store"},"409":{"description":"Question is no longer active"}}}),
        ),
        (
            "/api/v1/agent-instances",
            "get",
            serde_json::json!({"operationId":"listAgentInstances", "responses":{"200":{"description":"Configured local ACP instances"}}}),
        ),
        (
            "/api/v1/sessions/{sessionId}/questions/{requestId}/dismiss",
            "post",
            serde_json::json!({"operationId":"dismissStaleQuestion", "responses":{"200":{"description":"Stale question dismissed without sending an answer"},"409":{"description":"Question is still active"}}}),
        ),
        (
            "/api/v1/sessions/{sessionId}/questions/{requestId}/resolve",
            "post",
            serde_json::json!({
                "operationId": "resolveQuestion",
                "responses": {
                    "200": {"description": "ResolveQuestionResponse"},
                    "400": {"description": "invalidRequest"},
                    "409": {"description": "conflict (already resolved / expired / not answerable)"}
                }
            }),
        ),
        (
            "/api/v1/sessions/{sessionId}/interactions",
            "get",
            serde_json::json!({
                "operationId": "sessionInteractions",
                "description": "Hydration for page load / reconnect: {approvals, questions}",
                "responses": {
                    "200": {"description": "SessionInteractionsResponse"},
                    "404": {"description": "sessionNotFound"}
                }
            }),
        ),
        (
            "/api/v1/sessions/{id}/queue/drain",
            "post",
            serde_json::json!({
                "operationId": "drainSessionQueue",
                "responses": {"200": {"description": "SessionQueueListResponse"}}
            }),
        ),
        (
            "/api/v1/github/webhooks",
            "post",
            serde_json::json!({
                "operationId": "receiveGitHubWebhook",
                "responses": {"200": {"description": "WebhookAck"}}
            }),
        ),
        (
            "/api/v1/github/webhooks/recover",
            "post",
            serde_json::json!({
                "operationId": "recoverGitHubWebhooks",
                "responses": {"200": {"description": "WebhookRecovery"}}
            }),
        ),
    ]
}

/// Merge one operation into a path object, creating the path when absent.
fn merge_openapi_operation(
    doc: &mut serde_json::Value,
    path: &str,
    method: &str,
    spec: serde_json::Value,
) {
    let Some(paths) = doc.get_mut("paths").and_then(|value| value.as_object_mut()) else {
        return;
    };
    let entry = paths
        .entry(path.to_string())
        .or_insert_with(|| serde_json::json!({}));
    if let Some(entry) = entry.as_object_mut() {
        entry.insert(method.to_string(), spec);
    }
}

fn install_session_config_schemas(doc: &mut serde_json::Value) {
    let input_field = serde_json::json!({"type":"object","required":["current","pending","options","writable","reason","scope"],"properties":{"current":{"type":["string","null"]},"pending":{"type":["string","null"]},"options":{"type":"array","items":{"type":"string"}},"writable":{"type":"boolean"},"reason":{"type":["string","null"]},"scope":{"type":"string","enum":["nextTurn","session"]}}});
    let input_config = serde_json::json!({"type":"object","required":["model","reasoningEffort","approvalPolicy","sandbox","mode","models"],"properties":{"supportsCombinedModelAndEffort":{"type":"boolean","default":false},"model":{"$ref":"#/components/schemas/NodeSessionInputField"},"reasoningEffort":{"$ref":"#/components/schemas/NodeSessionInputField"},"approvalPolicy":{"$ref":"#/components/schemas/NodeSessionInputField"},"sandbox":{"$ref":"#/components/schemas/NodeSessionInputField"},"mode":{"$ref":"#/components/schemas/NodeSessionInputField"},"models":{"type":"array","items":{"type":"object","required":["id","reasoningEfforts","defaultReasoningEffort"],"properties":{"id":{"type":"string"},"reasoningEfforts":{"type":"array","items":{"type":"string"}},"defaultReasoningEffort":{"type":["string","null"]}}}}}});
    let response = serde_json::json!({"type":"object","required":["sessionId","supported","supportedFields","models","modes","capabilities","readonly"],"properties":{"sessionId":{"type":"string"},"supported":{"type":"boolean"},"supportedFields":{"type":"array","items":{"type":"string"}},"model":{"type":"string"},"mode":{"type":"string"},"models":{"type":"array","items":{"type":"string"}},"modes":{"type":"array","items":{"type":"object","required":["value","name"],"properties":{"value":{"type":"string"},"name":{"type":"string"}}}},"capabilities":{"type":"object"},"readonly":{"type":"boolean"},"nativeCommands":{"type":"array","items":{"type":"object","required":["name","description"],"properties":{"name":{"type":"string"},"description":{"type":"string"},"inputHint":{"type":"string"}}}},"inputConfig":{"$ref":"#/components/schemas/NodeSessionInputConfig"}}});
    doc["components"]["schemas"]["NodeSessionInputField"] = input_field;
    doc["components"]["schemas"]["NodeSessionInputConfig"] = input_config;
    doc["components"]["schemas"]["NodeSessionConfig"] = response;
}

/// OpenAPI path specs for the routes added by the web-endpoints stream.
fn web_endpoint_openapi_paths() -> serde_json::Map<String, serde_json::Value> {
    let mut paths = serde_json::Map::new();
    let response = serde_json::json!({"$ref":"#/components/schemas/NodeSessionConfig"});
    let mut insert = |path: &str, value: serde_json::Value| {
        paths.insert(path.to_string(), value);
    };
    insert(
        "/api/v1/sessions/{sessionId}/config",
        serde_json::json!({
            "get": {"operationId": "getSessionConfig", "responses": {"200": {"description": "SessionConfigView", "content":{"application/json":{"schema":response}}}, "404": {"description": "sessionNotFound"}, "502": {"description": "unsupportedOperation"}}},
            "patch": {"operationId": "patchSessionConfig", "requestBody":{"required":true,"content":{"application/json":{"schema":{"type":"object","properties":{"model":{"type":["string","null"]},"reasoningEffort":{"type":["string","null"]},"mode":{"type":["string","null"]}}}}}}, "responses": {"200": {"description": "SessionConfigView", "content":{"application/json":{"schema":response}}}, "400": {"description": "invalidRequest"}, "404": {"description": "sessionNotFound"}, "502": {"description": "unsupportedField"}}}
        }),
    );
    insert(
        "/api/v1/sessions/{sessionId}/stop",
        serde_json::json!({
            "post": {"operationId": "stopSession", "responses": {"200": {"description": "SessionLifecycleResponse"}, "404": {"description": "sessionNotFound"}, "502": {"description": "unsupportedOperation"}}}
        }),
    );
    insert(
        "/api/v1/sessions/{sessionId}/revive",
        serde_json::json!({
            "post": {"operationId": "reviveSession", "responses": {"200": {"description": "SessionLifecycleResponse"}, "404": {"description": "sessionNotFound"}, "502": {"description": "unsupportedOperation"}}}
        }),
    );
    insert(
        "/api/v1/sessions/{sessionId}/archive",
        serde_json::json!({
            "post": {"operationId": "archiveSession", "responses": {"200": {"description": "SessionLifecycleResponse"}, "400": {"description": "invalidRequest"}, "404": {"description": "sessionNotFound"}, "409": {"description": "sessionActive | idempotencyConflict"}, "502": {"description": "unsupportedOperation"}}}
        }),
    );
    insert(
        "/api/v1/sessions/{sessionId}/restore",
        serde_json::json!({
            "post": {"operationId": "restoreSession", "responses": {"200": {"description": "SessionLifecycleResponse"}, "400": {"description": "invalidRequest"}, "404": {"description": "sessionNotFound"}, "409": {"description": "idempotencyConflict"}, "502": {"description": "unsupportedOperation"}}}
        }),
    );
    insert(
        "/api/v1/sessions/{sessionId}/queue",
        serde_json::json!({
            "get": {"operationId": "listSessionQueue", "responses": {"200": {"description": "SessionQueueListResponse"}, "404": {"description": "sessionNotFound"}, "502": {"description": "unsupportedOperation"}}},
            "post": {"operationId": "enqueueSessionPrompt", "responses": {"200": {"description": "SessionQueueListResponse"}, "400": {"description": "invalidRequest"}, "404": {"description": "sessionNotFound"}, "502": {"description": "unsupportedOperation"}}}
        }),
    );
    insert(
        "/api/v1/sessions/{sessionId}/queue/{itemId}",
        serde_json::json!({
            "patch": {"operationId": "updateSessionQueueItem", "responses": {"200": {"description": "SessionQueueListResponse"}, "400": {"description": "invalidRequest"}, "404": {"description": "sessionNotFound"}, "502": {"description": "unsupportedOperation"}}},
            "delete": {"operationId": "deleteSessionQueueItem", "responses": {"200": {"description": "SessionQueueListResponse"}, "404": {"description": "sessionNotFound"}, "502": {"description": "unsupportedOperation"}}}
        }),
    );
    insert(
        "/api/v1/sessions/{sessionId}/hooks",
        serde_json::json!({
            "post": {"operationId": "recordSessionProviderHook", "responses": {"200": {"description": "ProviderHookResponse"}, "400": {"description": "invalidRequest"}, "404": {"description": "sessionNotFound"}, "502": {"description": "unsupportedOperation"}}}
        }),
    );
    insert(
        "/api/v1/sessions/{sessionId}/git",
        serde_json::json!({
            "get": {"operationId": "getSessionGitStatus", "responses": {"200": {"description": "SessionGitStatusResponse"}, "400": {"description": "invalidRequest"}, "404": {"description": "sessionNotFound"}, "502": {"description": "unsupportedOperation"}}}
        }),
    );
    insert(
        "/api/v1/sessions/{sessionId}/git/commit",
        serde_json::json!({
            "post": {"operationId": "commitSessionGit", "responses": {"200": {"description": "SessionGitCommitResponse"}, "400": {"description": "invalidRequest"}, "404": {"description": "sessionNotFound"}, "502": {"description": "unsupportedOperation"}}}
        }),
    );
    insert(
        "/api/v1/sessions/{sessionId}/git/push",
        serde_json::json!({
            "post": {"operationId": "pushSessionGit", "responses": {"200": {"description": "SessionGitPushResponse"}, "400": {"description": "invalidRequest | noRemote"}, "404": {"description": "sessionNotFound"}, "502": {"description": "unsupportedOperation"}}}
        }),
    );
    insert(
        "/api/v1/sessions/{sessionId}/git/pr",
        serde_json::json!({
            "post": {"operationId": "createSessionPr", "responses": {"200": {"description": "SessionGitPrResponse"}, "400": {"description": "invalidRequest | noRemote"}, "404": {"description": "sessionNotFound"}, "502": {"description": "unsupportedOperation"}}}
        }),
    );
    insert(
        "/api/v1/sessions/{sessionId}/worktree",
        serde_json::json!({
            "delete": {"operationId": "deleteSessionWorktree", "responses": {"200": {"description": "SessionWorktreeDeleteResponse"}, "400": {"description": "invalidRequest"}, "404": {"description": "sessionNotFound"}, "409": {"description": "worktreeDirty"}, "502": {"description": "unsupportedOperation"}}}
        }),
    );
    insert(
        "/api/v1/hosts",
        serde_json::json!({
            "get": {"operationId": "listHosts", "responses": {"200": {"description": "HostDescriptor[]"}}}
        }),
    );
    insert(
        "/api/v1/hosts/{hostId}",
        serde_json::json!({
            "get": {"operationId": "getHost", "responses": {"200": {"description": "HostDescriptor"}, "404": {"description": "hostNotFound"}}}
        }),
    );
    insert(
        "/api/v1/hosts/{hostId}/agents",
        serde_json::json!({
            "get": {"operationId": "listHostAgents", "responses": {"200": {"description": "AgentPresence[]"}, "404": {"description": "hostNotFound"}, "502": {"description": "hostUnreachable"}}}
        }),
    );
    insert(
        "/api/v1/hosts/{hostId}/fs",
        serde_json::json!({
            "get": {"operationId": "listHostFs", "responses": {"200": {"description": "DirectoryListing"}, "400": {"description": "invalidRequest | directoryUnreadable"}, "404": {"description": "hostNotFound"}, "502": {"description": "hostUnreachable"}}}
        }),
    );
    insert(
        "/api/v1/hosts/{hostId}/fs/mkdir",
        serde_json::json!({
            "post": {"operationId": "mkdirHostFs", "responses": {"200": {"description": "DirectoryEntry"}, "400": {"description": "invalidRequest | directoryUnreadable"}, "404": {"description": "hostNotFound"}, "409": {"description": "directoryExists"}, "502": {"description": "hostUnreachable"}}}
        }),
    );
    insert(
        "/api/v1/hosts/{hostId}/worktrees",
        serde_json::json!({
            "get": {"operationId": "listHostWorktrees", "responses": {"200": {"description": "GitWorktree[]"}, "400": {"description": "invalidRequest | directoryUnreadable"}, "404": {"description": "hostNotFound"}, "502": {"description": "hostUnreachable"}}}
        }),
    );
    insert(
        "/api/v1/machines/{hostId}/usage",
        serde_json::json!({
            "get": {"operationId": "getMachineUsage", "description":"Owning-machine observations with independent sample times. Unconnected remote owners return unavailable data; partial session tokens are not account quota.", "parameters":[{"name":"refresh","in":"query","schema":{"type":"string","enum":["1","true","yes"]},"description":"Explicit on-demand local resampling; passive reads retain cached sample times."}], "responses": {"200": {"description": "MachineUsageSnapshot with optional section observation metadata"}, "404": {"description": "hostNotFound"},"502":{"description":"backend source unavailable"}}}
        }),
    );
    insert(
        "/api/v1/machines/{hostId}/sessions",
        serde_json::json!({
            "get": {"operationId": "listMachineSessions", "description":"Read-only bounded owning-host discovery. Unreadable providers retain stale known inventory; an unconnected owner is not a fresh empty inventory.", "responses": {"200": {"description": "MachineSessionsResponse with optional observation metadata"}, "404": {"description": "hostNotFound"},"502":{"description":"backend source unavailable"}}}
        }),
    );
    insert(
        "/api/v1/machines/{hostId}/projects",
        serde_json::json!({
            "get": {"operationId": "listMachineProjects", "description":"Project locations discovered read-only from this machine's session workspaces, grouped by Git worktree root with credential-free normalized remotes (ADR-0003). Local owner only; does not register tenant Projects.", "responses": {"200": {"description": "MachineProjectsSnapshot"}, "404": {"description": "hostNotFound"},"502":{"description":"backend source unavailable"}}}
        }),
    );
    insert(
        "/api/v1/sessions/{sessionId}/attachments",
        serde_json::json!({
            "get": {"operationId": "listSessionAttachments", "responses": {"200": {"description": "{attachments: AttachmentMetadata[]}"}, "404": {"description": "sessionNotFound"}}},
            "post": {"operationId": "uploadSessionAttachment", "responses": {"200": {"description": "AttachmentMetadata"}, "400": {"description": "invalidRequest"}, "404": {"description": "sessionNotFound"}}}
        }),
    );
    insert(
        "/api/v1/attachments/{attachmentId}",
        serde_json::json!({
            "get": {"operationId": "getAttachment", "responses": {"200": {"description": "AttachmentMetadata"}, "404": {"description": "attachmentNotFound"}}}
        }),
    );
    insert(
        "/api/v1/attachments/{attachmentId}/content",
        serde_json::json!({
            "get": {"operationId": "getAttachmentContent", "responses": {"200": {"description": "raw bytes"}, "404": {"description": "attachmentNotFound"}}}
        }),
    );
    insert(
        "/api/v1/members/{memberId}",
        serde_json::json!({
            "get": {"operationId": "getMemberSettings", "responses": {"200": {"description": "MemberSettingsView"}, "400": {"description": "invalidRequest"}}},
            "patch": {"operationId": "patchMemberSettings", "responses": {"200": {"description": "MemberSettingsView"}, "400": {"description": "invalidRequest"}}}
        }),
    );
    insert(
        "/api/v1/members/{memberId}/avatar",
        serde_json::json!({
            "get": {"operationId": "getMemberAvatar", "responses": {"200": {"description": "raw image bytes"}, "404": {"description": "attachmentNotFound"}}},
            "put": {"operationId": "putMemberAvatar", "responses": {"200": {"description": "MemberSettingsView"}, "400": {"description": "invalidRequest"}}},
            "delete": {"operationId": "deleteMemberAvatar", "responses": {"200": {"description": "{ok, memberId}"}, "404": {"description": "attachmentNotFound"}}}
        }),
    );
    paths
}

// Normalize only the assembled document, after every installer has run.
fn finalize(doc: &mut serde_json::Value) {
    for (path, item) in doc["paths"].as_object_mut().expect("paths") {
        let names: Vec<_> = path
            .split('/')
            .filter_map(|part| part.strip_prefix('{')?.strip_suffix('}'))
            .collect();
        let path_parameters = item
            .get("parameters")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        for (method, operation) in item.as_object_mut().expect("path item") {
            if ![
                "get", "put", "post", "delete", "options", "head", "patch", "trace",
            ]
            .contains(&method.as_str())
            {
                continue;
            }
            let object = operation.as_object_mut().expect("operation");
            if !object.contains_key("operationId") {
                object.insert(
                    "operationId".into(),
                    serde_json::json!(operation_id(method, path)),
                );
            }
            object
                .entry("x-pharos-schema-status")
                .or_insert(serde_json::json!("incomplete"));
            let parameters = object
                .entry("parameters")
                .or_insert_with(|| serde_json::json!([]))
                .as_array_mut()
                .expect("parameters");
            for name in &names {
                if !parameters
                    .iter()
                    .chain(path_parameters.iter())
                    .any(|p| p["in"] == "path" && p["name"] == *name)
                {
                    parameters.push(serde_json::json!({"name": name, "in": "path", "required": true, "schema": {"type": "string"}}));
                }
            }
        }
    }
    strip_json_schema_not(doc);
    doc["x-pharos-coverage"] = serde_json::json!("partial");
    doc["x-pharos-contract-source"] = serde_json::json!("rust/crates/pharos-api/src/openapi.rs");
}

/// apple/swift-openapi-generator 1.14.x drops parameters whose schema uses
/// JSON Schema `not`, then still emits Client.swift references → compile fail.
/// Prefer positive `pattern` / length constraints; strip residual `not` keys.
fn strip_json_schema_not(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Object(map) => {
            map.remove("not");
            for child in map.values_mut() {
                strip_json_schema_not(child);
            }
        }
        serde_json::Value::Array(items) => {
            for child in items {
                strip_json_schema_not(child);
            }
        }
        _ => {}
    }
}

// Method and path are the stable identity; path parameters are explicit.
fn operation_id(method: &str, path: &str) -> String {
    let mut result = method.to_owned();
    for segment in path.split('/').filter(|part| !part.is_empty()) {
        let parameter = segment.starts_with('{') && segment.ends_with('}');
        if parameter {
            result.push_str("By");
        }
        let name = segment.trim_matches(|c| c == '{' || c == '}');
        let mut capitalize = true;
        for c in name.chars() {
            if c.is_ascii_alphanumeric() {
                if capitalize {
                    result.push(c.to_ascii_uppercase());
                } else {
                    result.push(c);
                }
                capitalize = false;
            } else {
                capitalize = true;
            }
        }
    }
    result
}
