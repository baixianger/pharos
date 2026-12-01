//! Configured Host raw webhook ingress; provider signatures cover raw bytes.
use serde_json::{json, Value};

pub(super) fn install(doc: &mut Value) {
    for (provider, id, signature, delivery, event, pattern) in [
        ("github", "receiveHostedGithubWebhook", "x-hub-signature-256", "x-github-delivery", "x-github-event", "^sha256=[0-9A-Fa-f]{64}$"),
        ("linear", "receiveHostedLinearWebhook", "linear-signature", "linear-delivery", "linear-event", "^[0-9A-Fa-f]{64}$"),
    ] {
        let op = json!({
            "operationId":id,
            "x-pharos-role":"server",
            "x-pharos-schema-status":"incomplete",
            "security":[],
            "description":"Enabled configured Host only. HMAC-SHA256 is verified over the exact raw body with the subscription secret, then configured provider identity and live actor authority are checked. The same valid delivery can be accepted, duplicated or ignored; 200 alone does not prove a worker or model completed. Linear requires a current webhookTimestamp within 60 seconds. Disabled worker, unknown subscription or provider mismatch returns 404. Handler does not require a Content-Type header. This schema cannot enforce raw-header multiplicity, byte limits, cryptographic validity, timestamp freshness or live authority.",
            "parameters":[
                {"name":"subscriptionId","in":"path","required":true,"schema":{"type":"string"}},
                {"name":signature,"in":"header","required":true,"schema":{"type":"string","pattern":pattern},"description":"Exactly one value; signature over raw bytes; malformed signature shape can yield 403 after header admission."},
                {"name":delivery,"in":"header","required":true,"schema":{"type":"string","minLength":1},"description":"Exactly one value; at most 256 UTF-8 bytes and no control characters. Header admission additionally limits each value to 1024 UTF-8 bytes."},
                {"name":event,"in":"header","required":false,"schema":{"type":"string"},"description":"Optional; invalid or duplicate value is treated as absent by this Host. Provider event selection may result in ignored 200."}
            ],
            "requestBody":{"required":true,"description":"Raw signed bytes, nonempty and at most 262144 bytes. Content-Type is not checked by the handler. Subsequent provider validation parses the bytes as JSON.","content":{"*/*":{"schema":{"type":"string","format":"binary"}}}},
            "responses":{
                "200":{"description":"Accepted, duplicate, or ignored; empty handler response."},
                "400":{"description":"Missing required single header, invalid body, or invalid delivery."},
                "403":{"description":"Signature, source scope, timestamp or current authority rejected."},
                "404":{"description":"Unknown or disabled configured route, subscription, or provider mismatch."},
                "409":{"description":"Conflicting delivery."},
                "413":{"description":"Body exceeds 262144 bytes."},
                "503":{"description":"Store, worker, binding, or authority unavailable."}
            }
        });
        doc["paths"][format!("/webhooks/{provider}/{{subscriptionId}}")]["post"] = op;
    }

    let schemas = doc["components"]["schemas"].as_object_mut().unwrap();
    schemas.insert(
        "ServerGenericWebhookAccepted".into(),
        json!({
            "type": "object",
            "required": ["eventId", "status"],
            "properties": {
                "eventId": {"type": "string"},
                "status": {"type": "string", "enum": ["accepted", "duplicate"]}
            }
        }),
    );
    schemas.insert(
        "ServerChannelWebhookSummary".into(),
        json!({
            "type": "object",
            "required": [
                "hookId", "tenantId", "channelId", "name", "authMode",
                "maxBodyBytes", "ratePerMinute", "dailyLimit", "enabled",
                "createdBy", "revokedAt", "createdAt"
            ],
            "properties": {
                "hookId": {"type": "string"},
                "tenantId": {"type": "string"},
                "channelId": {"type": "string"},
                "name": {"type": "string"},
                "authMode": {"type": "string", "enum": ["hmac_sha256", "header_secret"]},
                "maxBodyBytes": {"type": "integer"},
                "ratePerMinute": {"type": "integer"},
                "dailyLimit": {"type": "integer"},
                "enabled": {"type": "boolean"},
                "readiness": {"type": "string", "enum": ["unknown"]},
                "url": {"type": "string"},
                "providerBinding": {"oneOf": [{"type": "null"}, {"type": "object", "required": ["provider", "connectionId"], "properties": {"provider": {"type": "string", "enum": ["github", "linear"]}, "connectionId": {"type": "string"}}}]},
                "createdBy": {"type": "string"},
                "revokedAt": {"type": ["integer", "null"]},
                "createdAt": {"type": "integer"}
            }
        }),
    );
    schemas.insert(
        "ServerChannelWebhookCreateRequest".into(),
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["name"],
            "properties": {
                "name": {"type": "string", "minLength": 1, "maxLength": 128},
                "authMode": {"type": "string", "enum": ["hmac_sha256", "header_secret"]},
                "maxBodyBytes": {"type": "integer", "minimum": 1, "maximum": 262144},
                "ratePerMinute": {"type": "integer", "minimum": 1, "maximum": 10000},
                "dailyLimit": {"type": "integer", "minimum": 1, "maximum": 1000000}
            }
        }),
    );
    schemas.insert(
        "ServerChannelWebhookCreateResponse".into(),
        json!({
            "type": "object",
            "required": ["hook", "url", "secret"],
            "properties": {
                "hook": {"$ref": "#/components/schemas/ServerChannelWebhookSummary"},
                "url": {"type": "string"},
                "secret": {"type": "string"}
            }
        }),
    );
    schemas.insert(
        "ServerChannelWebhookList".into(),
        json!({
            "type": "object",
            "required": ["webhooks"],
            "properties": {
                "webhooks": {"type": "array", "items": {"$ref": "#/components/schemas/ServerChannelWebhookSummary"}}
            }
        }),
    );
    schemas.insert(
        "ServerChannelWebhookRotateResponse".into(),
        json!({
            "type": "object",
            "required": ["hookId", "secret"],
            "properties": {
                "hookId": {"type": "string"},
                "secret": {"type": "string"}
            }
        }),
    );
    schemas.insert(
        "ServerChannelWebhookRevokeResponse".into(),
        json!({
            "type": "object",
            "required": ["hookId", "revoked"],
            "properties": {
                "hookId": {"type": "string"},
                "revoked": {"type": "boolean"}
            }
        }),
    );
    schemas.insert(
        "ServerWebhookEventStatus".into(),
        json!({
            "type": "object",
            "required": ["eventId", "hookId", "deliveryId", "status", "createdAt"],
            "properties": {
                "eventId": {"type": "string"},
                "hookId": {"type": "string"},
                "deliveryId": {"type": "string"},
                "status": {"type": "string", "enum": ["woken", "duplicate"]},
                "createdAt": {"type": "integer"}
            }
        }),
    );
    schemas.insert(
        "ServerChannelWebhookAuditEntry".into(),
        json!({
            "type": "object",
            "required": ["seq", "hookId", "channelId", "actorPrincipal", "eventType", "eventId", "createdAt"],
            "properties": {
                "seq": {"type": "integer"},
                "hookId": {"type": "string"},
                "channelId": {"type": "string"},
                "actorPrincipal": {"type": ["string", "null"]},
                "eventType": {"type": "string", "enum": ["created", "rotated", "revoked", "sig_failed", "rate_limited", "daily_limited", "woken", "duplicate"]},
                "eventId": {"type": ["string", "null"]},
                "createdAt": {"type": "integer"}
            }
        }),
    );
    schemas.insert(
        "ServerChannelWebhookAuditList".into(),
        json!({
            "type": "object",
            "required": ["audit"],
            "properties": {
                "audit": {"type": "array", "items": {"$ref": "#/components/schemas/ServerChannelWebhookAuditEntry"}}
            }
        }),
    );
    schemas.insert(
        "ServerChannelRoutine".into(),
        json!({
            "type": "object",
            "required": [
                "routineId", "tenantId", "channelId", "name", "triggerKind",
                "triggerRef", "cronExpr", "timezone", "instruction", "enabled",
                "nextRunAtMs", "lastRunAtMs", "createdBy", "createdAt"
            ],
            "properties": {
                "routineId": {"type": "string"},
                "tenantId": {"type": "string"},
                "channelId": {"type": "string"},
                "name": {"type": "string"},
                "triggerKind": {"type": "string", "enum": ["cron", "webhook", "github", "linear"]},
                "triggerRef": {"type": ["string", "null"]},
                "cronExpr": {"type": ["string", "null"]},
                "timezone": {"type": "string"},
                "instruction": {"type": "string"},
                "enabled": {"type": "boolean"},
                "nextRunAtMs": {"type": ["integer", "null"]},
                "lastRunAtMs": {"type": ["integer", "null"]},
                "createdBy": {"type": "string"},
                "createdAt": {"type": "integer"}
            }
        }),
    );
    schemas.insert(
        "ServerChannelRoutineEnvelope".into(),
        json!({
            "type": "object",
            "required": ["routine"],
            "properties": {
                "routine": {"$ref": "#/components/schemas/ServerChannelRoutine"}
            }
        }),
    );
    schemas.insert(
        "ServerChannelRoutineList".into(),
        json!({
            "type": "object",
            "required": ["routines"],
            "properties": {
                "routines": {"type": "array", "items": {"$ref": "#/components/schemas/ServerChannelRoutine"}}
            }
        }),
    );
    schemas.insert(
        "ServerChannelRoutineCreateRequest".into(),
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["name", "triggerKind", "instruction"],
            "properties": {
                "name": {"type": "string", "minLength": 1, "maxLength": 128},
                "triggerKind": {"type": "string", "enum": ["cron", "webhook", "github", "linear"]},
                "triggerRef": {"type": ["string", "null"]},
                "cronExpr": {"type": ["string", "null"]},
                "timezone": {"type": ["string", "null"]},
                "instruction": {"type": "string", "minLength": 1, "maxLength": 4096},
                "enabled": {"type": "boolean"}
            }
        }),
    );
    schemas.insert(
        "ServerChannelRoutineUpdateRequest".into(),
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "name": {"type": "string", "minLength": 1, "maxLength": 128},
                "triggerRef": {"type": ["string", "null"]},
                "cronExpr": {"type": "string"},
                "timezone": {"type": "string"},
                "instruction": {"type": "string", "minLength": 1, "maxLength": 4096},
                "enabled": {"type": "boolean"}
            }
        }),
    );
    schemas.insert(
        "ServerChannelRoutineDeleteResponse".into(),
        json!({
            "type": "object",
            "required": ["routineId", "deleted"],
            "properties": {
                "routineId": {"type": "string"},
                "deleted": {"type": "boolean"}
            }
        }),
    );

    // Generic inbound webhook (ADR-0013): returns 202 { eventId, status } and 429 on rate/daily caps.
    doc["paths"]["/webhooks/generic/{subscriptionId}"]["post"] = json!({
        "operationId": "receiveHostedGenericWebhook",
        "x-pharos-role": "server",
        "x-pharos-schema-status": "incomplete",
        "security": [],
        "description": "Enabled configured Host only. Verifies generic Channel webhook (static subscription or DB-managed hook) via X-Pharos-Signature (HMAC-SHA256 with 5-minute replay window) or X-Pharos-Secret (constant-time header secret), enforces per-hook maxBodyBytes, per-minute rate limit, and daily wake limit, persists to the durable SuperAgent inbox, and returns 202 with { eventId, status }.",
        "parameters": [
            {"name": "subscriptionId", "in": "path", "required": true, "schema": {"type": "string"}},
            {"name": "x-pharos-signature", "in": "header", "required": false, "schema": {"type": "string"}},
            {"name": "x-pharos-secret", "in": "header", "required": false, "schema": {"type": "string"}},
            {"name": "idempotency-key", "in": "header", "required": true, "schema": {"type": "string", "minLength": 1}},
            {"name": "x-pharos-event", "in": "header", "required": false, "schema": {"type": "string"}}
        ],
        "requestBody": {"required": true, "content": {"*/*": {"schema": {"type": "string", "format": "binary"}}}},
        "responses": {
            "202": {"description": "Accepted or duplicate", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/ServerGenericWebhookAccepted"}}}},
            "400": {"description": "Missing required header or invalid JSON body."},
            "403": {"description": "Signature, header secret, timestamp, or authority rejected."},
            "404": {"description": "Unknown, revoked, or disabled webhook."},
            "409": {"description": "Conflicting delivery for Idempotency-Key."},
            "413": {"description": "Body exceeds configured hook maxBodyBytes."},
            "429": {"description": "Per-minute rate limit or daily wake limit exceeded."},
            "503": {"description": "Store, worker, binding, or authority unavailable."}
        }
    });

    let human_security = json!([
        {"ServerSessionCookie": []},
        {"ServerSecureSessionCookie": []},
        {"ServerUserBearer": []}
    ]);
    let err_responses = || {
        json!({
            "400": {"description":"Invalid request","content":{"application/json":{"schema":{"$ref":"#/components/schemas/HostedError"}}}},
            "401": {"description":"Unauthorized","content":{"application/json":{"schema":{"$ref":"#/components/schemas/HostedError"}}}},
            "403": {"description":"Forbidden (including Agent/SuperAgent bearer tokens)","content":{"application/json":{"schema":{"$ref":"#/components/schemas/HostedError"}}}},
            "404": {"description":"Not found","content":{"application/json":{"schema":{"$ref":"#/components/schemas/HostedError"}}}},
            "409": {"description":"Conflict","content":{"application/json":{"schema":{"$ref":"#/components/schemas/HostedError"}}}},
            "503": {"description":"Unavailable","content":{"application/json":{"schema":{"$ref":"#/components/schemas/HostedError"}}}}
        })
    };
    let path_param = |name: &str| json!({"name": name, "in": "path", "required": true, "schema": {"type": "string"}});
    let origin_param = || json!({"name": "Origin", "in": "header", "required": true, "schema": {"type": "string"}});

    let channel_base = "/api/v1/tenants/{tenantId}/channels/{channelId}";
    let mut create_hook = json!({
        "operationId": "createServerChannelWebhook",
        "x-pharos-role": "server",
        "x-pharos-schema-status": "incomplete",
        "security": human_security,
        "description": "Human Channel owner only (Agents rejected with 403). Creates a generic Channel webhook and returns the secret once.",
        "parameters": [path_param("tenantId"), path_param("channelId"), origin_param()],
        "requestBody": {"required": true, "content": {"application/json": {"schema": {"$ref": "#/components/schemas/ServerChannelWebhookCreateRequest"}}}},
        "responses": err_responses()
    });
    create_hook["responses"]["201"] = json!({"description": "Created", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/ServerChannelWebhookCreateResponse"}}}});
    doc["paths"][format!("{channel_base}/webhooks")]["post"] = create_hook;

    let mut create_provider_hook = json!({
        "operationId":"createServerProviderWebhook", "x-pharos-role":"server", "security":human_security,
        "description":"Tenant admin and Channel owner. Creates a provider webhook bound to a verified connection; returns its signing secret once. Readiness is unknown until checked.",
        "parameters":[path_param("tenantId"), path_param("channelId"), origin_param()],
        "requestBody":{"required":true,"content":{"application/json":{"schema":{"type":"object","additionalProperties":false,"required":["name","connectionId"],"properties":{"name":{"type":"string"},"connectionId":{"type":"string"}}}}}},
        "responses":err_responses()
    });
    create_provider_hook["responses"]["201"] = json!({"description":"Created; signing secret shown once","content":{"application/json":{"schema":{"type":"object","required":["hook","provider","connectionId","url","secret","readiness"],"properties":{"hook":{"type":"object"},"provider":{"type":"string","enum":["github","linear"]},"connectionId":{"type":"string"},"url":{"type":"string"},"secret":{"type":"string"},"readiness":{"type":"string","enum":["unknown"]}}}}}});
    doc["paths"][format!("{channel_base}/provider-webhooks")]["post"] = create_provider_hook;
    let recovery_base = "/api/v1/tenants/{tenantId}/connections/{connectionId}/github/hooks/{hookId}/deliveries";
    doc["paths"][recovery_base]["get"] = json!({"operationId":"listGithubWebhookDeliveries","x-pharos-role":"server","security":human_security,"description":"Tenant admin; latest 100 deliveries for a repository hook on the verified connection.","parameters":[path_param("tenantId"),path_param("connectionId"),path_param("hookId")],"responses":{"200":{"description":"Delivery history; may be incomplete"},"403":{"description":"Forbidden"},"502":{"description":"GitHub unavailable or denied"},"503":{"description":"Connection unavailable"}}});
    doc["paths"][format!("{recovery_base}/{{deliveryId}}/redeliver")]["post"] = json!({"operationId":"redeliverGithubWebhook","x-pharos-role":"server","security":human_security,"description":"Tenant admin; an idempotency key prevents automatic replay after an uncertain GitHub response.","parameters":[path_param("tenantId"),path_param("connectionId"),path_param("hookId"),path_param("deliveryId"),origin_param(),{"name":"Idempotency-Key","in":"header","required":true,"schema":{"type":"string"}}],"responses":{"202":{"description":"Requested, not proof of delivery"},"200":{"description":"Prior request status"},"409":{"description":"Idempotency key conflict"},"502":{"description":"Provider rejected or outcome unknown"},"503":{"description":"Connection unavailable"}}});

    let mut list_hooks = json!({
        "operationId": "listServerChannelWebhooks",
        "x-pharos-role": "server",
        "x-pharos-schema-status": "incomplete",
        "security": human_security,
        "description": "Human Channel owner only (Agents rejected with 403). Lists webhook summaries without secrets.",
        "parameters": [path_param("tenantId"), path_param("channelId")],
        "responses": err_responses()
    });
    list_hooks["responses"]["200"] = json!({"description": "Success", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/ServerChannelWebhookList"}}}});
    doc["paths"][format!("{channel_base}/webhooks")]["get"] = list_hooks;

    let mut rotate_hook = json!({
        "operationId": "rotateServerChannelWebhook",
        "x-pharos-role": "server",
        "x-pharos-schema-status": "incomplete",
        "security": human_security,
        "description": "Human Channel owner only (Agents rejected with 403). Rotates webhook secret and returns new secret once.",
        "parameters": [path_param("tenantId"), path_param("channelId"), path_param("hookId"), origin_param()],
        "responses": err_responses()
    });
    rotate_hook["responses"]["200"] = json!({"description": "Rotated", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/ServerChannelWebhookRotateResponse"}}}});
    doc["paths"][format!("{channel_base}/webhooks/{{hookId}}/rotate")]["post"] = rotate_hook;

    let mut revoke_hook = json!({
        "operationId": "revokeServerChannelWebhook",
        "x-pharos-role": "server",
        "x-pharos-schema-status": "incomplete",
        "security": human_security,
        "description": "Human Channel owner only (Agents rejected with 403). Revokes webhook immediately.",
        "parameters": [path_param("tenantId"), path_param("channelId"), path_param("hookId"), origin_param()],
        "responses": err_responses()
    });
    revoke_hook["responses"]["200"] = json!({"description": "Revoked", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/ServerChannelWebhookRevokeResponse"}}}});
    doc["paths"][format!("{channel_base}/webhooks/{{hookId}}")]["delete"] = revoke_hook;

    let mut get_event = json!({
        "operationId": "getServerWebhookEvent",
        "x-pharos-role": "server",
        "x-pharos-schema-status": "incomplete",
        "security": human_security,
        "description": "Human Channel member only (Agents rejected with 403). Returns tenant-scoped webhook event status.",
        "parameters": [path_param("tenantId"), path_param("hookId"), path_param("eventId")],
        "responses": err_responses()
    });
    get_event["responses"]["200"] = json!({"description": "Success", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/ServerWebhookEventStatus"}}}});
    doc["paths"]["/api/v1/tenants/{tenantId}/webhooks/{hookId}/events/{eventId}"]["get"] = get_event;

    let mut list_audit = json!({
        "operationId": "listServerChannelWebhookAudit",
        "x-pharos-role": "server",
        "x-pharos-schema-status": "incomplete",
        "security": human_security,
        "description": "Human Channel owner only (Agents rejected with 403). Returns non-secret webhook audit entries.",
        "parameters": [path_param("tenantId"), path_param("channelId"), path_param("hookId")],
        "responses": err_responses()
    });
    list_audit["responses"]["200"] = json!({"description": "Success", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/ServerChannelWebhookAuditList"}}}});
    doc["paths"][format!("{channel_base}/webhooks/{{hookId}}/audit")]["get"] = list_audit;

    let mut list_routines = json!({
        "operationId": "listServerChannelRoutines",
        "x-pharos-role": "server",
        "x-pharos-schema-status": "incomplete",
        "security": human_security,
        "description": "Human Channel member only (Agents rejected with 403). Lists Channel routines.",
        "parameters": [path_param("tenantId"), path_param("channelId")],
        "responses": err_responses()
    });
    list_routines["responses"]["200"] = json!({"description": "Success", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/ServerChannelRoutineList"}}}});
    doc["paths"][format!("{channel_base}/routines")]["get"] = list_routines;

    let mut create_routine = json!({
        "operationId": "createServerChannelRoutine",
        "x-pharos-role": "server",
        "x-pharos-schema-status": "incomplete",
        "security": human_security,
        "description": "Human Channel member only (Agents rejected with 403). Creates a Channel routine (cron/webhook/github/linear).",
        "parameters": [path_param("tenantId"), path_param("channelId"), origin_param()],
        "requestBody": {"required": true, "content": {"application/json": {"schema": {"$ref": "#/components/schemas/ServerChannelRoutineCreateRequest"}}}},
        "responses": err_responses()
    });
    create_routine["responses"]["201"] = json!({"description": "Created", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/ServerChannelRoutineEnvelope"}}}});
    doc["paths"][format!("{channel_base}/routines")]["post"] = create_routine;

    let mut update_routine = json!({
        "operationId": "updateServerChannelRoutine",
        "x-pharos-role": "server",
        "x-pharos-schema-status": "incomplete",
        "security": human_security,
        "description": "Human Channel member only (Agents rejected with 403). Updates a Channel routine.",
        "parameters": [path_param("tenantId"), path_param("channelId"), path_param("routineId"), origin_param()],
        "requestBody": {"required": true, "content": {"application/json": {"schema": {"$ref": "#/components/schemas/ServerChannelRoutineUpdateRequest"}}}},
        "responses": err_responses()
    });
    update_routine["responses"]["200"] = json!({"description": "Updated", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/ServerChannelRoutineEnvelope"}}}});
    doc["paths"][format!("{channel_base}/routines/{{routineId}}")]["patch"] = update_routine;

    let mut delete_routine = json!({
        "operationId": "deleteServerChannelRoutine",
        "x-pharos-role": "server",
        "x-pharos-schema-status": "incomplete",
        "security": human_security,
        "description": "Human Channel member only (Agents rejected with 403). Deletes a Channel routine.",
        "parameters": [path_param("tenantId"), path_param("channelId"), path_param("routineId"), origin_param()],
        "responses": err_responses()
    });
    delete_routine["responses"]["200"] = json!({"description": "Deleted", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/ServerChannelRoutineDeleteResponse"}}}});
    doc["paths"][format!("{channel_base}/routines/{{routineId}}")]["delete"] = delete_routine;
}
