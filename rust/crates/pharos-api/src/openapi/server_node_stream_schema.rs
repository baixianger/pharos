//! Outbound WSS Execution Node stream & typed remote broker endpoints (ADR-0008 / ADR-0009).
use serde_json::{Value, json};

pub(super) fn install(doc: &mut Value) {
    let schemas = doc["components"]["schemas"].as_object_mut().unwrap();
    schemas.insert(
        "NodeCapability".into(),
        json!({
            "type": "string",
            "enum": ["fs.browse", "project.create", "session.create", "session.chat", "shell.exec", "desktop.control"]
        }),
    );
    schemas.insert(
        "NodeCapabilityPolicySummary".into(),
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["enabledCapabilities", "enabledAgents", "updatedAtMs"],
            "properties": {
                "authorizedRoots": {"type": "array", "items": {"type": "string"}, "description":"Visible only to the enrolling owner."},
                "enabledCapabilities": {"type": "array", "items": {"$ref": "#/components/schemas/NodeCapability"}},
                "enabledAgents": {"type": "array", "items": {"type": "string"}},
                "updatedAtMs": {"type": "integer", "format": "int64"}
            }
        }),
    );
    schemas.insert(
        "NodeCapabilitiesResponse".into(),
        json!({
            "type": "object",
            "required": ["nodeId", "online", "policySummary"],
            "properties": {
                "nodeId": {"type": "string"},
                "online": {"type": "boolean"},
                "policySummary": {
                    "oneOf": [
                        {"$ref": "#/components/schemas/NodeCapabilityPolicySummary"},
                        {"type": "null"}
                    ]
                }
            }
        }),
    );
    schemas.insert(
        "NodeStreamAgentStatusFrame".into(),
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["type", "pharosSessionId", "state", "observedAtMs"],
            "properties": {
                "type": {"type": "string", "const": "agentStatus"},
                "pharosSessionId": {"type": "string", "minLength": 1, "maxLength": 256},
                "state": {
                    "type": "string",
                    "enum": ["idle", "working", "waiting_human", "offline", "unknown"]
                },
                "observedAtMs": {"type": "integer", "format": "int64"},
                "contextUsedTokens": {"type": "integer", "format": "int64", "minimum": 0},
                "contextWindowTokens": {"type": "integer", "format": "int64", "minimum": 0},
                "contextPercent": {"type": "integer", "minimum": 0, "maximum": 100}
            },
            "description": "Node→Server display-only agent activity (ADR-0016). Optional context fill; no prompt/tool payloads."
        }),
    );
    schemas.insert(
        "NodeStreamReportAckFrame".into(),
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["type", "reportKind", "reportId", "accepted"],
            "properties": {
                "type": {"type": "string", "const": "reportAck"},
                "reportKind": {"type": "string"},
                "reportId": {"type": "string"},
                "accepted": {"type": "boolean"},
                "reason": {"type": "string"}
            },
            "description": "Acknowledges acceptance or rejection of one display report. For agentStatus reportId is sessionId:observedAtMs; for machineInventoryPage it is observedAtMs:pageIndex; for other machine reports it is the decimal observedAtMs."
        }),
    );
    schemas.insert(
        "HostedAgentStatusResponse".into(),
        json!({
            "type": "object",
            "required": ["tenant", "nodeId", "sessionId", "displayState"],
            "properties": {
                "tenant": {"type": "string"},
                "nodeId": {"type": "string"},
                "sessionId": {"type": "string"},
                "state": {
                    "oneOf": [
                        {"type": "string", "enum": ["idle", "working", "waiting_human", "offline", "unknown"]},
                        {"type": "null"}
                    ]
                },
                "displayState": {
                    "type": "string",
                    "enum": ["idle", "working", "waiting_human", "offline", "unknown"]
                },
                "observedAtMs": {
                    "oneOf": [
                        {"type": "integer", "format": "int64"},
                        {"type": "null"}
                    ]
                },
                "contextUsedTokens": {"type": "integer", "format": "int64", "minimum": 0},
                "contextWindowTokens": {"type": "integer", "format": "int64", "minimum": 0},
                "contextPercent": {"type": "integer", "minimum": 0, "maximum": 100}
            },
            "description": "Latest mirrored status; non-offline older than ~2 minutes overlays as unknown. Context fields omitted when unknown."
        }),
    );
    // Display-only Machine mirrors (usage / inventory / discovered projects). Keep nested
    // provider/session bodies open while the ops remain x-pharos-schema-status=incomplete.
    schemas.insert(
        "MachineObservation".into(),
        json!({
            "type": "object",
            "required": ["status", "source"],
            "properties": {
                "status": {"type": "string", "enum": ["available", "partial", "stale", "unavailable"]},
                "source": {"type": "string"},
                "sampledAt": {"type": "string"},
                "reason": {"type": "string"}
            },
            "description": "Quality marker for a Machine observation sample."
        }),
    );
    schemas.insert(
        "DiscoveredProject".into(),
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["path", "name", "kind", "sessionCount"],
            "properties": {
                "path": {"type": "string", "minLength": 1, "description": "Absolute Git worktree root or session directory"},
                "name": {"type": "string"},
                "remoteKey": {"type": "string", "description": "Credential-free host/owner/repo merge key"},
                "remoteUrl": {"type": "string", "description": "Display remote URL; never carries userinfo"},
                "branch": {"type": "string"},
                "kind": {"type": "string", "enum": ["git", "worktree", "folder"]},
                "sessionCount": {"type": "integer", "minimum": 0},
                "lastActiveAt": {"type": "string"},
                "agentTypes": {"type": "array", "items": {"type": "string"}}
            },
            "description": "One project location discovered from session workspaces (ADR-0003). Display metadata only."
        }),
    );
    schemas.insert(
        "MachineProjectsSnapshot".into(),
        json!({
            "type": "object",
            "required": ["machineId", "projects"],
            "properties": {
                "observation": {"$ref": "#/components/schemas/MachineObservation"},
                "machineId": {"type": "string"},
                "projects": {"type": "array", "items": {"$ref": "#/components/schemas/DiscoveredProject"}}
            },
            "description": "Discovered project locations on one Machine. Does not register tenant Projects."
        }),
    );
    schemas.insert(
        "MachineUsageSnapshot".into(),
        json!({
            "type": "object",
            "required": ["machineId", "displayName", "reachable", "updatedAt", "providers"],
            "properties": {
                "observation": {"$ref": "#/components/schemas/MachineObservation"},
                "machineId": {"type": "string"},
                "displayName": {"type": "string"},
                "reachable": {"type": "boolean"},
                "updatedAt": {"type": "string"},
                "providers": {"type": "array", "items": {"type": "object"}},
                "systemMetrics": {"type": "object"}
            },
            "description": "Mirrored Machine usage (hardware + provider quotas). Never secrets."
        }),
    );
    schemas.insert(
        "MachineUsageStreamFrame".into(),
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["type", "observedAtMs", "snapshot"],
            "properties": {
                "type": {"type": "string", "const": "machineUsage"},
                "observedAtMs": {"type": "integer", "format": "int64"},
                "snapshot": {"$ref": "#/components/schemas/MachineUsageSnapshot"}
            },
            "description": "Browser usage-stream text frame. Display-only; same snapshot body as GET .../usage."
        }),
    );
    schemas.insert(
        "HostedInventorySession".into(),
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["sessionId", "machineId", "agentType", "workspacePath", "title", "status", "updatedAt", "avatarSeed", "archived"],
            "properties": {
                "sessionId": {"type": "string"}, "machineId": {"type": "string"},
                "agentType": {"type": "string"}, "workspacePath": {"type": "string"},
                "title": {"type": "string"},
                "status": {"type": "string", "enum": ["idle", "working", "needs_human", "stopped", "unknown"]},
                "latestMessagePreview": {"type": "string"}, "updatedAt": {"type": "string"},
                "avatarSeed": {"type": "string"}, "inventoryStale": {"type": "boolean"},
                "connectionRoute": {"type": "string"}, "archived": {"type": "boolean"},
                "archivedAt": {"type": "string"}, "provenance": {"type": "string"},
                "nativeId": {"type": "string"}, "resumeCommand": {"type": "string"},
                "model": {"type": "string"}, "tokensUsed": {"type": "integer", "minimum": 0}
            }
        }),
    );
    schemas.insert(
        "MachineSessionsResponse".into(),
        json!({
            "type": "object",
            "required": ["machineId", "inventoryStale", "sessions"],
            "properties": {
                "observation": {"$ref": "#/components/schemas/MachineObservation"},
                "machineId": {"type": "string"},
                "inventoryStale": {"type": "boolean"},
                "staleProviders": {"type": "array", "items": {"type": "string"}},
                "sessions": {"type": "array", "items": {"type": "object"}},
                "snapshotId": {"type": "string"},
                "asOf": {"type": "string"},
                "nextCursor": {"type": ["string", "null"]},
                "sourceComplete": {"type": "boolean"},
                "totalSessions": {"type": "integer", "minimum": 1, "description": "Total observed rows across pages, including any known rows omitted by the transport budget."},
                "transportTruncated": {"type":"boolean","description":"The transport omitted observed source rows. Independent of source completeness and inventory freshness."},
                "transportStale": {"type":"boolean"},
                "snapshotRows": {"type":"integer", "minimum":0}
            },
            "description": "Mirrored local session inventory page. Never prompt/tool payloads."
        }),
    );
    schemas.insert(
        "HostedSessionMetadataResponse".into(),
        json!({"allOf": [
            {"$ref": "#/components/schemas/MachineSessionsResponse"},
            {"type": "object", "required": ["sessions", "nextCursor", "snapshotId", "snapshotRows", "transportStale", "transportTruncated"],
             "properties": {"sessions": {"type":"array", "minItems":1, "maxItems":1, "items":{"$ref":"#/components/schemas/HostedInventorySession"}}, "nextCursor":{"type":"null"}}}
        ]}),
    );
    schemas.insert(
        "NodeStreamMachineInventoryPageFrame".into(),
        json!({
            "type":"object","additionalProperties":false,
            "required":["type","observedAtMs","pageIndex","isLast","inventory"],
            "properties":{
                "type":{"const":"machineInventoryPage"},
                "observedAtMs":{"type":"integer","minimum":0},
                "pageIndex":{"type":"integer","minimum":0,"maximum":63},
                "isLast":{"type":"boolean"},
                "inventory":{"$ref":"#/components/schemas/MachineSessionsResponse"}
            },
            "description":"One ordered page of a Node inventory sample, up to 512 KiB. Consecutive pages share one observedAtMs; the Server publishes the sample only after receiving its last page."
        }),
    );
    schemas.insert(
        "NodeFsListRequest".into(),
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["path"],
            "properties": {"path": {"type": "string", "minLength": 1}}
        }),
    );
    schemas.insert(
        "NodeProjectCreateRequest".into(),
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["path"],
            "properties": {
                "path": {"type": "string", "minLength": 1}
            }
        }),
    );
    schemas.insert(
        "NodeSessionCreateRequest".into(),
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["agentType", "projectPath"],
            "properties": {
                "agentType": {"type": "string", "minLength": 1},
                "projectPath": {"type": "string", "minLength": 1},
                "title": {"type": "string"},
                "mode": {"type": "string"},
                "model": {"type": "string"}
            }
        }),
    );
    schemas.insert(
        "NodeSessionMessageRequest".into(),
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["text", "requestId"],
            "properties": {
                "text": {"type": "string", "minLength": 1},
                "requestId": {"type": "string", "minLength": 1, "maxLength": 128}
            }
        }),
    );
    schemas.insert(
        "NodeShellExecRequest".into(),
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["cwd", "command"],
            "properties": {
                "cwd": {"type": "string", "minLength": 1},
                "command": {"type": "string", "minLength": 1},
                "args": {"type": "array", "items": {"type": "string"}},
                "timeoutMs": {"type": "integer", "minimum": 1, "maximum": 120000},
                "maxOutputBytes": {"type": "integer", "minimum": 1, "maximum": 1048576}
            }
        }),
    );
    schemas.insert(
        "NodeDesktopControlRequest".into(),
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["command"],
            "properties": {
                "command": {"type": "string", "minLength": 1},
                "args": {"type": "array", "maxItems": 64, "items": {"type": "string", "description": "At most 4096 UTF-8 bytes."}},
                "timeoutMs": {"type": "integer", "minimum": 1, "maximum": 120000}
            }
        }),
    );
    schemas.insert(
        "NodeDesktopControlArtifact".into(),
        json!({
            "type": "object",
            "required": ["path", "byteSize"],
            "properties": {
                "path": {"type": "string"},
                "byteSize": {"type": "integer", "minimum": 0}
            }
        }),
    );
    schemas.insert(
        "NodeDesktopControlResult".into(),
        json!({
            "type": "object",
            "required": ["exitCode", "stdout", "stderr", "durationMs", "timedOut", "truncated"],
            "properties": {
                "exitCode": {"type": "integer"},
                "stdout": {"type": "string"},
                "stdoutJson": {},
                "stderr": {"type": "string"},
                "durationMs": {"type": "integer", "minimum": 0},
                "timedOut": {"type": "boolean"},
                "truncated": {"type": "boolean"},
                "artifact": {"$ref": "#/components/schemas/NodeDesktopControlArtifact"}
            }
        }),
    );
    schemas.insert(
        "NodeOperationResponse".into(),
        json!({
            "type": "object",
            "required": ["operationId", "status", "receipt"],
            "properties": {
                "operationId": {"type": "string", "description":"The saved Idempotency-Key."},
                "status": {"type":"string", "enum":["pending","outcomeUnknown","completed","failed"]},
                "receipt": {"type":["object","null"], "description":"Canonical Node receipt; completed and failed are terminal. For shell.exec inspect result.exitCode and result.timedOut to determine the command outcome."}
            }
        }),
    );
    schemas.insert(
        "NodeStreamError".into(),
        json!({
            "type": "object",
            "required": ["error", "contractsVersion"],
            "properties": {
                "contractsVersion": {"type": "string"},
                "operationId": {"type": "string"},
                "error": {
                    "type": "object",
                    "required": ["code", "message"],
                    "properties": {
                        "code": {
                            "type": "string",
                            "enum": [
                                "unauthorized",
                                "forbidden",
                                "notFound",
                                "conflict",
                                "inventorySnapshotExpired",
                                "unavailable",
                                "capabilityDisabled",
                                "outsideAuthorizedRoots",
                                "nodeOffline",
                                "invalidPath",
                                "invalidRequest",
                                "executionFailed"
                            ]
                        },
                        "message": {"type": "string"}
                    }
                }
            }
        }),
    );

    let user_sec = json!([
        {"ServerSessionCookie": []},
        {"ServerSecureSessionCookie": []},
        {"ServerUserBearer": []}
    ]);

    doc["paths"]["/api/v1/tenants/{tenant}/nodes/me/stream"] = json!({
        "get": {
            "operationId": "connectNodeStream",
            "x-pharos-role": "server",
            "x-pharos-schema-status": "incomplete",
            "security": [{"NodeCredential": []}],
            "description": "Outbound WebSocket upgrade for an enrolled Execution Node using Bearer phn1_... credential; Cookie header is rejected with 401. Client may send agentStatus, machineUsage, machineInventory, and machineProjects frames; Server mirrors latest display status / usage / inventory / discovered projects for the enrolling principal. Server sends WatchMachineUsage {intervalMs} while a browser usage stream is open (Node clamps to 2000–5000ms; quota refresh stays slow) and UnwatchMachineUsage when the last browser disconnects.",
            "parameters": [
                {"name": "tenant", "in": "path", "required": true, "schema": {"type": "string"}}
            ],
            "responses": {
                "101": {"description": "WebSocket switched to NodeStream frames (Welcome, Ping/Pong, Dispatch/Cancel, WatchMachineUsage, UnwatchMachineUsage; client Hello/PolicyUpdate/AgentStatus/machineUsage/…). Server confirms each display report with NodeStreamReportAckFrame."},
                "401": {"description": "Unauthenticated or Cookie present", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/NodeStreamError"}}}},
                "403": {"description": "Tenant mismatch or membership revoked", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/NodeStreamError"}}}},
                "503": {"description": "Unavailable", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/NodeStreamError"}}}}
            }
        }
    });

    doc["paths"]["/api/v1/tenants/{tenant}/nodes/{nodeId}/sessions/{sessionId}/status"] = json!({
        "get": {
            "operationId": "getHostedAgentStatus",
            "x-pharos-role": "server",
            "x-pharos-schema-status": "complete",
            "security": user_sec.clone(),
            "description": "Read mirrored ADR-0016 display status for a session on an enrolled Node. Missing observations return displayState=unknown. Display-only; not authorization.",
            "parameters": [
                {"name": "tenant", "in": "path", "required": true, "schema": {"type": "string"}},
                {"name": "nodeId", "in": "path", "required": true, "schema": {"type": "string"}},
                {"name": "sessionId", "in": "path", "required": true, "schema": {"type": "string"}}
            ],
            "responses": {
                "200": {
                    "description": "Mirrored status",
                    "headers": {"Cache-Control": {"required": true, "schema": {"type": "string", "const": "no-store"}}},
                    "content": {"application/json": {"schema": {"$ref": "#/components/schemas/HostedAgentStatusResponse"}}}
                },
                "401": {"description": "Unauthenticated", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/NodeStreamError"}}}},
                "403": {"description": "Forbidden", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/NodeStreamError"}}}},
                "503": {"description": "Unavailable", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/NodeStreamError"}}}}
            }
        }
    });

    doc["paths"]["/api/v1/tenants/{tenant}/nodes/{nodeId}/capabilities"] = json!({
        "get": {
            "operationId": "getNodeCapabilities",
            "x-pharos-role": "server",
            "x-pharos-schema-status": "incomplete",
            "security": user_sec.clone(),
            "description": "Read-only advisory capability summary and online status for a tenant's enrolled Execution Node.",
            "parameters": [
                {"name": "tenant", "in": "path", "required": true, "schema": {"type": "string"}},
                {"name": "nodeId", "in": "path", "required": true, "schema": {"type": "string"}}
            ],
            "responses": {
                "200": {"description": "Node capabilities and online status", "headers": {"Cache-Control": {"required": true, "schema": {"type": "string", "const": "no-store"}}}, "content": {"application/json": {"schema": {"$ref": "#/components/schemas/NodeCapabilitiesResponse"}}}},
                "401": {"description": "Unauthenticated", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/NodeStreamError"}}}},
                "403": {"description": "Forbidden", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/NodeStreamError"}}}},
                "404": {"description": "Node not enrolled in tenant", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/NodeStreamError"}}}},
                "503": {"description": "Unavailable", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/NodeStreamError"}}}}
            }
        }
    });

    doc["paths"]["/api/v1/tenants/{tenant}/nodes/{nodeId}/usage"] = json!({
        "get": {
            "operationId": "getHostedMachineUsage",
            "x-pharos-role": "server",
            "x-pharos-schema-status": "incomplete",
            "security": user_sec.clone(),
            "description": "Read the latest MachineUsageSnapshot mirrored from the enrolled Node over WSS. Only the enrolling principal may read. Missing reports return observation.status=unavailable.",
            "parameters": [
                {"name": "tenant", "in": "path", "required": true, "schema": {"type": "string"}},
                {"name": "nodeId", "in": "path", "required": true, "schema": {"type": "string"}}
            ],
            "responses": {
                "200": {"description": "Mirrored MachineUsageSnapshot", "headers": {"Cache-Control": {"required": true, "schema": {"type": "string", "const": "no-store"}}}, "content": {"application/json": {"schema": {"$ref": "#/components/schemas/MachineUsageSnapshot"}}}},
                "401": {"description": "Unauthenticated", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/NodeStreamError"}}}},
                "403": {"description": "Forbidden (not the enrolling principal)", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/NodeStreamError"}}}},
                "404": {"description": "Node not enrolled", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/NodeStreamError"}}}},
                "503": {"description": "Unavailable", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/NodeStreamError"}}}}
            }
        }
    });

    doc["paths"]["/api/v1/tenants/{tenant}/nodes/{nodeId}/usage/stream"] = json!({
        "get": {
            "operationId": "streamHostedMachineUsage",
            "x-pharos-role": "server",
            "x-pharos-schema-status": "incomplete",
            "security": user_sec.clone(),
            "description": "WebSocket upgrade for live Machine usage. Cookie session, Origin, and the enrolling principal. Text frames are machineUsage {type, observedAtMs, snapshot}. The first frame is the latest snapshot when one exists. The first browser sends WatchMachineUsage {intervalMs:3000} to the Node; the last browser sends UnwatchMachineUsage.",
            "parameters": [
                {"name": "tenant", "in": "path", "required": true, "schema": {"type": "string"}},
                {"name": "nodeId", "in": "path", "required": true, "schema": {"type": "string"}}
            ],
            "responses": {
                "101": {"description": "Switching Protocols. Text frames: {\"type\":\"machineUsage\",\"observedAtMs\":int64,\"snapshot\":MachineUsageSnapshot}.", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/MachineUsageStreamFrame"}}}},
                "401": {"description": "Unauthenticated", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/NodeStreamError"}}}},
                "403": {"description": "Forbidden (Origin or not the enrolling principal)", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/NodeStreamError"}}}},
                "404": {"description": "Node not enrolled", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/NodeStreamError"}}}},
                "503": {"description": "Unavailable", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/NodeStreamError"}}}}
            }
        }
    });

    doc["paths"]["/api/v1/tenants/{tenant}/nodes/{nodeId}/inventory"] = json!({
        "get": {
            "operationId": "getHostedMachineInventory",
            "x-pharos-role": "server",
            "x-pharos-schema-status": "incomplete",
            "security": user_sec.clone(),
            "description": "Read the latest owner-only Node inventory mirror. Set archived and limit for business pagination: filter before selecting recent rows, ordered by updatedAt descending and sessionId ascending. Repeat the same filters and limit with nextCursor; cursor scope detects accidental changes to tenant, Node, snapshot and query but does not authenticate cursor integrity. workspacePath compares literal metadata strings for an exact match or descendant at a path separator boundary; it does not normalize case or separators. Missing reports return an empty list with observation.status=unavailable. The mirror may be truncated or incomplete; exhausting nextCursor does not prove complete provider history. Requests without these parameters retain legacy transport pagination.",
            "parameters": [
                {"name": "tenant", "in": "path", "required": true, "schema": {"type": "string"}},
                {"name": "nodeId", "in": "path", "required": true, "schema": {"type": "string"}},
                {"name":"cursor","in":"query","description":"Business-pagination cursors are bounded to 256 bytes; legacy transport cursor parsing remains unchanged.","schema":{"type":"string"}},
                {"name":"archived","in":"query","schema":{"type":"string","enum":["hide","include","only"],"default":"include"}},
                {"name":"limit","in":"query","schema":{"type":"integer","minimum":1,"maximum":200,"default":100}},
                {"name":"workspacePath","in":"query","schema":{"type":"string","minLength":1,"maxLength":4096}}
            ],
            "responses": {
                "200": {"description": "Mirrored MachineSessionsResponse", "headers": {"Cache-Control": {"required": true, "schema": {"type": "string", "const": "no-store"}}}, "content": {"application/json": {"schema": {"$ref": "#/components/schemas/MachineSessionsResponse"}}}},
                "400": {"description": "Invalid query parameters or cursor"},
                "401": {"description": "Unauthenticated", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/NodeStreamError"}}}},
                "403": {"description": "Forbidden (not the enrolling principal)", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/NodeStreamError"}}}},
                "404": {"description": "Node not enrolled", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/NodeStreamError"}}}},
                "409": {"description":"Inventory snapshot expired","content":{"application/json":{"schema":{"$ref":"#/components/schemas/NodeStreamError"}}}},
                "503": {"description": "Unavailable", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/NodeStreamError"}}}}
            }
        }
    });

    doc["paths"]["/api/v1/tenants/{tenant}/nodes/{nodeId}/sessions/{sessionId}"] = json!({
        "get": {
            "operationId": "getHostedSessionMetadata",
            "x-pharos-role": "server",
            "x-pharos-schema-status": "complete",
            "security": user_sec.clone(),
            "description": "Read exactly one Session metadata row from the latest Node inventory mirror without reading all pages or loading history. Same owner authorization as inventory, even for archived rows. Returns MachineSessionsResponse with one sessions item and null nextCursor. A 404 only means the current authorized mirror has no matching row; it does not prove the native Session was deleted or does not exist. Source completeness, truncation and staleness markers remain independent.",
            "parameters": [
                {"name":"tenant","in":"path","required":true,"schema":{"type":"string"}},
                {"name":"nodeId","in":"path","required":true,"schema":{"type":"string"}},
                {"name":"sessionId","in":"path","required":true,"schema":{"type":"string"}}
            ],
            "responses": {
                "200":{"description":"One mirrored Session metadata row","headers":{"Cache-Control":{"required":true,"schema":{"type":"string","const":"no-store"}}},"content":{"application/json":{"schema":{"$ref":"#/components/schemas/HostedSessionMetadataResponse"}}}},
                "401":{"description":"Unauthenticated","content":{"application/json":{"schema":{"$ref":"#/components/schemas/NodeStreamError"}}}},
                "403":{"description":"Forbidden","content":{"application/json":{"schema":{"$ref":"#/components/schemas/NodeStreamError"}}}},
                "404":{"description":"Node or Session metadata not present in the authorized mirror","content":{"application/json":{"schema":{"$ref":"#/components/schemas/NodeStreamError"}}}},
                "503":{"description":"Unavailable","content":{"application/json":{"schema":{"$ref":"#/components/schemas/NodeStreamError"}}}}
            }
        }
    });

    doc["paths"]["/api/v1/tenants/{tenant}/nodes/{nodeId}/discovered-projects"] = json!({
        "get": {
            "operationId": "getHostedMachineDiscoveredProjects",
            "x-pharos-role": "server",
            "x-pharos-schema-status": "incomplete",
            "security": user_sec,
            "description": "Read the latest project locations discovered on the enrolled Node (session workspaces grouped by Git worktree root, credential-free normalized remotes; ADR-0003), mirrored over WSS. Only the enrolling principal may read. Display metadata only: does not register tenant Projects. Missing reports return an empty projects list with observation.status=unavailable.",
            "parameters": [
                {"name": "tenant", "in": "path", "required": true, "schema": {"type": "string"}},
                {"name": "nodeId", "in": "path", "required": true, "schema": {"type": "string"}}
            ],
            "responses": {
                "200": {"description": "Mirrored MachineProjectsSnapshot", "headers": {"Cache-Control": {"required": true, "schema": {"type": "string", "const": "no-store"}}}, "content": {"application/json": {"schema": {"$ref": "#/components/schemas/MachineProjectsSnapshot"}}}},
                "401": {"description": "Unauthenticated", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/NodeStreamError"}}}},
                "403": {"description": "Forbidden (not the enrolling principal)", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/NodeStreamError"}}}},
                "404": {"description": "Node not enrolled", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/NodeStreamError"}}}},
                "503": {"description": "Unavailable", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/NodeStreamError"}}}}
            }
        }
    });

    // Node stream v2 is required for durable owner operations. Upgrade Node
    // before Server; v1 Hello is rejected before that connection can dispatch.
    for (suffix, op_id, req_schema, desc) in [
        (
            "/fs/list",
            "listNodeDirectory",
            "NodeFsListRequest",
            "Dispatch typed fs.browse to connected Node; requires Origin and user session.",
        ),
        (
            "/projects",
            "createNodeProjectDir",
            "NodeProjectCreateRequest",
            "Dispatch typed project.create to connected Node; requires Origin and user session.",
        ),
        (
            "/sessions",
            "createNodeSession",
            "NodeSessionCreateRequest",
            "Dispatch typed session.create to connected Node; requires Origin and user session.",
        ),
        (
            "/shell",
            "execNodeShell",
            "NodeShellExecRequest",
            "Advisory-gated shell.exec dispatch (403 capabilityDisabled if disabled in summary; Node always re-evaluates local policy); requires Origin and user session.",
        ),
    ] {
        let path = format!("/api/v1/tenants/{{tenant}}/nodes/{{nodeId}}{suffix}");
        doc["paths"][&path]["post"] = json!({
            "operationId": op_id,
            "x-pharos-role": "server",
            "x-pharos-schema-status": "incomplete",
            "security": user_sec,
            "description": format!("{desc} Node stream protocol v2 is required; upgrade Node before Server."),
            "parameters": [
                {"name": "tenant", "in": "path", "required": true, "schema": {"type": "string"}},
                {"name": "nodeId", "in": "path", "required": true, "schema": {"type": "string"}},
                {"name": "Idempotency-Key", "in": "header", "required": true, "schema": {"type":"string", "minLength":1, "maxLength":128, "pattern":"^[A-Za-z0-9._~\\-]+$"}, "description":"Stable operation ID; save before submitting. A new attempt after a known failure requires a new key."}
            ],
            "requestBody": {
                "required": true,
                "content": {"application/json": {"schema": {"$ref": format!("#/components/schemas/{req_schema}")}}}
            },
            "responses": {
                "202": {"description": "Operation recorded and dispatched at most once; operationId equals the Idempotency-Key.", "content":{"application/json":{"schema":{"$ref":"#/components/schemas/NodeOperationResponse"}}}},
                "200": {"description": "Existing operation for the same key and payload; no redispatch.", "content":{"application/json":{"schema":{"$ref":"#/components/schemas/NodeOperationResponse"}}}},
                "504": {"description": "Outcome unknown; operationId identifies the original attempt. Do not retry automatically."},
                "400": {"description": "Invalid request or path", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/NodeStreamError"}}}},
                "401": {"description": "Unauthenticated", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/NodeStreamError"}}}},
                "403": {"description": "Forbidden or capability disabled; known unqueued operations include operationId and failed status."},
                "404": {"description": "Node not found in tenant", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/NodeStreamError"}}}},
                "409": {"description": "Idempotency or state conflict", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/NodeStreamError"}}}},
                "502": {"description": "Remote node execution failed", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/NodeStreamError"}}}},
                "503": {"description": "Node offline or store unavailable. A known unqueued operation includes operationId and failed status; a storage error requires lookup with the same key."}
            }
        });
    }

    let session_base = "/api/v1/tenants/{tenant}/nodes/{nodeId}/sessions/{sessionId}";
    for (suffix, method, operation, description) in [
        ("/messages", "post", "sendNodeSessionMessage", "Submit once using a stable requestId; on outcomeUnknown inspect the request receipt."),
        ("/history", "get", "getNodeSessionHistory", "Read canonical owner session history."),
        ("/requests/{requestId}", "get", "getNodeSessionRequestReceipt", "Look up the original send request receipt."),
        ("/interrupt-request", "post", "interruptNodeSessionRequest", "Interrupt the exact request with a stable interruptOperationId."),
        ("/interrupt-operations/{operationId}", "get", "getNodeSessionInterruptReceipt", "Look up the original interrupt receipt."),
    ] {
        let mut operation_doc = json!({
            "operationId": operation, "x-pharos-role": "server", "security": user_sec,
            "description": description,
            "parameters": [
                {"name":"tenant", "in":"path", "required":true, "schema":{"type":"string"}},
                {"name":"nodeId", "in":"path", "required":true, "schema":{"type":"string"}},
                {"name":"sessionId", "in":"path", "required":true, "schema":{"type":"string"}}
            ],
            "responses": {"200": {"description": "Owner response"}, "400": {"description": "Invalid request"}, "401": {"description": "Unauthenticated"}, "403": {"description": "Forbidden"}, "404": {"description": "Node not found"}, "503": {"description": "Node unavailable"}, "504": {"description": "Outcome unknown; look up the original receipt"}}
        });
        if suffix.contains("{requestId}") {
            operation_doc["parameters"].as_array_mut().unwrap().push(json!({"name":"requestId", "in":"path", "required":true, "schema":{"type":"string"}}));
        }
        if suffix == "/history" {
            operation_doc["responses"]["501"] = json!({"description":"The owner does not support reading this Session history; no history is fabricated.","content":{"application/json":{"schema":{"type":"object","required":["error"],"properties":{"error":{"type":"object","required":["code"],"properties":{"code":{"type":"string","const":"historyUnsupported"}}}}}}}});
            operation_doc["responses"]["502"] = json!({"description":"Owner history read failed; older Nodes can also report unsupported history as executionFailed."});
        }
        if suffix.contains("{operationId}") {
            operation_doc["parameters"].as_array_mut().unwrap().push(json!({"name":"operationId", "in":"path", "required":true, "schema":{"type":"string"}}));
        }
        if suffix == "/messages" {
            operation_doc["requestBody"] = json!({"required": true, "content": {"application/json": {"schema": {"$ref": "#/components/schemas/NodeSessionMessageRequest"}}}});
        } else if suffix == "/interrupt-request" {
            operation_doc["requestBody"] = json!({"required": true, "content": {"application/json": {"schema": {"type":"object", "additionalProperties":false, "required":["requestId", "interruptOperationId"], "properties":{"requestId":{"type":"string"}, "interruptOperationId":{"type":"string"}}}}}});
        }
        doc["paths"][format!("{session_base}{suffix}")][method] = operation_doc;
    }

    doc["paths"][format!("{session_base}/events")]["get"] = json!({
        "operationId": "streamNodeSessionEvents", "x-pharos-role": "server", "security": user_sec,
        "description": "Owner-authorized WebSocket of transient session hints. Each subscription starts with sessionResyncRequired at seq 0; following frames have strictly increasing seq. On a gap, resync hint, or disconnect, read canonical history and reconnect. There is no replay. Node capability session.chat is required.",
        "responses": {"101": {"description": "WebSocket upgrade; JSON messages are SessionUpdated, TurnCompleted or sessionResyncRequired with seq", "x-pharos-message-schema": {"type":"object", "required":["eventType","seq"], "properties":{"eventType":{"type":"string"},"seq":{"type":"integer","minimum":0},"sessionId":{"type":"string"}}}} , "401":{"description":"Unauthenticated"}, "403":{"description":"Forbidden"}, "404":{"description":"Session not visible"}}
    });

    let operation_parameters = json!([{"name":"tenant","in":"path","required":true,"schema":{"type":"string"}},{"name":"nodeId","in":"path","required":true,"schema":{"type":"string"}},{"name":"opId","in":"path","required":true,"schema":{"type":"string"}}]);
    doc["paths"]["/api/v1/tenants/{tenant}/nodes/{nodeId}/operations/{opId}"] = json!({
        "get": {"operationId":"getNodeOperation", "x-pharos-role":"server", "security":user_sec,
            "description":"Read the original owner operation by its saved Idempotency-Key. outcomeUnknown must not be automatically retried; a late receipt can settle it.",
            "parameters":operation_parameters, "responses":{"200":{"description":"Operation status and receipt", "content":{"application/json":{"schema":{"$ref":"#/components/schemas/NodeOperationResponse"}}}},"401":{"description":"Unauthenticated"},"403":{"description":"Forbidden"},"404":{"description":"Operation not found"},"503":{"description":"Store unavailable"}}}
    });
    doc["paths"]["/api/v1/tenants/{tenant}/nodes/{nodeId}/operations/{opId}/stream"] = json!({
        "get": {"operationId":"streamNodeOperation", "x-pharos-role":"server", "security":user_sec,
            "description":"Owner-authorized WebSocket. Replay events received by the Server after the given sequence, then follow new events. Chunks lost during Node disconnection are not replayed; compare their Node seq for gaps and read final shell output in the receipt. An eventsTruncated marker indicates the Server event limit; subsequent chunks are ignored and their sequence conflicts are not checked. Unknown outcomes are never retried automatically.",
            "parameters":[{"name":"tenant","in":"path","required":true,"schema":{"type":"string"}},{"name":"nodeId","in":"path","required":true,"schema":{"type":"string"}},{"name":"opId","in":"path","required":true,"schema":{"type":"string"}},{"name":"after","in":"query","required":false,"schema":{"type":"integer","minimum":0}}],
            "responses":{"101":{"description":"WebSocket upgrade; JSON messages contain seq and event"},"401":{"description":"Unauthenticated"},"403":{"description":"Forbidden"},"404":{"description":"Operation not found"},"503":{"description":"Store unavailable"}}}
    });
}
