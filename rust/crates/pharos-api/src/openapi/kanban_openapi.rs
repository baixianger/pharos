//! Channel Kanban wire contract; see the HTTP DTO and lifecycle service for behavior.
use serde_json::{Value, json};

pub(crate) fn install(doc: &mut Value, profile: super::OpenApiAuthProfile) {
    let schemas = doc["components"]["schemas"]
        .as_object_mut()
        .expect("schemas");
    let optional = json!({"type":["string","null"]});
    // Rust str::trim uses Unicode White_Space, not JavaScript or Python's \s.
    // The explicit codepoint set also avoids the ECMAScript `$` final-newline exception.
    let ws = r"\u0009-\u000d\u0020\u0085\u00a0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000";
    let title_pattern = format!(r"[^{ws}]");
    let status_pattern =
        format!(r"^[{ws}]*(backlog|in_progress|blocked|review|done)[{ws}]*(?![\s\S])");
    let status = json!({"type":["string","null"],"pattern":status_pattern,"description":"After Rust Unicode White_Space trimming: backlog, in_progress, blocked, review, or done. Omitted or null defaults to backlog on create and preserves on patch."});
    let title = json!({"type":"string","pattern":title_pattern,"description":"Rust Unicode White_Space trimmed; at least one non-whitespace codepoint is required."});
    schemas.insert("ChannelKanbanCard".into(), json!({"type":"object","required":["cardId","channelId","title","status","position","createdAtMs","updatedAtMs"],"properties":{
        "cardId":{"type":"string"},"channelId":{"type":"string"},"title":{"type":"string"},"status":{"type":"string"},
        "assigneeMemberId":{"type":"string"},"sessionId":{"type":"string"},"blockerReason":{"type":"string"},
        "position":{"type":"integer","format":"int64"},"createdAtMs":{"type":"integer","format":"int64"},"updatedAtMs":{"type":"integer","format":"int64"}}}));
    schemas.insert("ChannelKanbanBoard".into(), json!({"type":"object","required":["channelId","cards"],"properties":{"channelId":{"type":"string"},"cards":{"type":"array","items":{"$ref":"#/components/schemas/ChannelKanbanCard"}}}}));
    schemas.insert("CreateChannelKanbanCardRequest".into(), json!({"type":"object","required":["title"],"properties":{"title":title,"status":status,"assigneeMemberId":optional,"sessionId":optional,"blockerReason":optional},"description":"Optional strings are trimmed; blank strings are stored as absent. Unknown properties are ignored."}));
    schemas.insert("UpdateChannelKanbanCardRequest".into(), json!({"type":"object","properties":{
        "title":{"type":["string","null"],"pattern":title_pattern,"description":"Null or omitted preserves; a string is trimmed and must be nonempty."},"status":status,
        "assigneeMemberId":{"type":["string","null"],"description":"Null or omitted preserves; a blank or whitespace-only string clears; other strings are trimmed."},
        "sessionId":{"type":["string","null"],"description":"Null or omitted preserves; a blank or whitespace-only string clears; other strings are trimmed."},
        "blockerReason":{"type":["string","null"],"description":"Null or omitted preserves; a blank or whitespace-only string clears; other strings are trimmed."},
        "position":{"type":["integer","null"],"format":"int64","minimum":-9223372036854775808_i64,"maximum":9223372036854775807_i64,"description":"Null or omitted preserves; negative values are clamped to zero. Send an integer JSON token (for example 1, not 1.0); serde rejects fractional or exponent tokens even when their mathematical value is integral. Standard JSON Schema integer cannot express this lexical restriction."}},"description":"Unknown properties are ignored. Even an empty patch updates updatedAtMs."}));
    schemas.insert("ChannelKanbanError".into(), json!({"type":"object","required":["error","contractsVersion"],"properties":{"contractsVersion":{"type":"string"},"error":{"oneOf":[
        {"type":"object","required":["code","message"],"properties":{"code":{"enum":["invalidRequest","forbiddenAdminAction","conversationNotFound","backendError","operationFailed","connectionFailed","conflict","idempotencyConflict"]},"message":{"type":"string"}}},
        {"type":"object","required":["code","id"],"properties":{"code":{"enum":["sessionNotFound","threadNotFound","approvalNotFound"]},"id":{"type":"string"}}},
        {"type":"object","required":["code","message","field"],"properties":{"code":{"enum":["unsupportedOperation","unsupportedField"]},"message":{"type":"string"},"field":{"type":"string"}}},
        {"type":"object","required":["code","backend","reason"],"properties":{"code":{"const":"backendUnreachable"},"backend":{"type":"string"},"reason":{"type":"string"}}},
        {"type":"object","required":["code","message","path"],"properties":{"code":{"const":"directoryUnreadable"},"message":{"type":"string"},"path":{"type":"string"}}},
        {"type":"object","required":["code","message","sessionId","activity"],"properties":{"code":{"const":"sessionActive"},"message":{"type":"string"},"sessionId":{"type":"string"},"activity":{"type":"array","items":{"type":"object","required":["kind","label"],"properties":{"kind":{"type":"string"},"label":{"type":"string"},"id":{"type":"string"}}}}}}
    ]}}}));
    schemas.insert("ChannelKanbanUnauthorized".into(), json!({"type":"object","required":["error"],"properties":{"error":{"type":"object","required":["code","message"],"properties":{"code":{"const":"unauthorized"},"message":{"type":"string"}}}}}));
    for (name, codes) in [
        (
            "ChannelKanbanInvalidRequest",
            json!(["invalidRequest", "directoryUnreadable"]),
        ),
        ("ChannelKanbanForbidden", json!(["forbiddenAdminAction"])),
        (
            "ChannelKanbanNotFound",
            json!([
                "conversationNotFound",
                "sessionNotFound",
                "threadNotFound",
                "approvalNotFound"
            ]),
        ),
        (
            "ChannelKanbanConflict",
            json!(["conflict", "idempotencyConflict", "sessionActive"]),
        ),
        ("ChannelKanbanBackendError", json!(["backendError"])),
        (
            "ChannelKanbanUnavailable",
            json!([
                "unsupportedOperation",
                "unsupportedField",
                "operationFailed",
                "backendUnreachable",
                "connectionFailed"
            ]),
        ),
    ] {
        schemas.insert(name.into(), json!({"allOf":[{"$ref":"#/components/schemas/ChannelKanbanError"},{"type":"object","properties":{"error":{"type":"object","properties":{"code":{"enum":codes}}}}}]}));
    }
    let schemes = doc["components"]
        .as_object_mut()
        .unwrap()
        .entry("securitySchemes")
        .or_insert_with(|| json!({}));
    schemes["PharosOwnerBearer"] = json!({"type":"http","scheme":"bearer","description":"Configured pharos-daemon owner token only; api_router has no bearer middleware."});
    schemes["PharosOwnerQueryToken"] = json!({"type":"apiKey","in":"query","name":"token","description":"Alternative to Authorization only when pharos-daemon owner token is configured."});
    for (path, method, response, request) in [
        (
            "/api/v1/channels/{channelId}/kanban",
            "get",
            "ChannelKanbanBoard",
            None,
        ),
        (
            "/api/v1/channels/{channelId}/kanban",
            "post",
            "ChannelKanbanCard",
            Some("CreateChannelKanbanCardRequest"),
        ),
        (
            "/api/v1/channels/{channelId}/kanban/{cardId}",
            "patch",
            "ChannelKanbanCard",
            Some("UpdateChannelKanbanCardRequest"),
        ),
        (
            "/api/v1/channels/{channelId}/kanban/{cardId}",
            "delete",
            "ChannelKanbanBoard",
            None,
        ),
    ] {
        let op = &mut doc["paths"][path][method];
        op["x-pharos-schema-status"] = json!("complete");
        op["description"] = json!(
            "Owner-only Channel Kanban operation. The handler rejects any X-Pharos-Member-Token with 403 and verifies the Channel exists; POST and PATCH body decoding occurs before handler authorization. Standard security matches the selected hosting profile. A syntactically valid bearer header takes precedence over the token query parameter when authentication is enabled. Unknown query parameters and headers are ignored. JSON bodies are limited to 16 MiB by the router. No idempotency key or revision precondition is implemented; a failed or lost response may leave the write outcome unknown."
        );
        op["security"] = match profile {
            super::OpenApiAuthProfile::Bare => json!([]),
            super::OpenApiAuthProfile::Protected => {
                json!([{"PharosOwnerBearer":[]}, {"PharosOwnerQueryToken":[]}])
            }
        };
        op["x-pharos-auth-profiles"] = json!({"api_router":{"security":[],"ownerCheck":"reject any x-pharos-member-token header"},"pharos_daemon_with_token":{"security":[{"PharosOwnerBearer":[]},{"PharosOwnerQueryToken":[]}],"ownerCheck":"reject any x-pharos-member-token header"},"pharos_daemon_without_token":{"security":[],"ownerCheck":"reject any x-pharos-member-token header"}});
        op["x-pharos-wire-validation-equivalence"] = json!(false);
        op["parameters"].as_array_mut().unwrap().push(json!({"name":"X-Pharos-Member-Token","in":"header","required":false,"schema":{"type":"string"},"description":"Presence is rejected with 403 after body extraction and any outer authentication; member credentials cannot administer Kanban."}));
        let error = |description: &str, schema: &str| json!({"description":description,"content":{"application/json":{"schema":{"$ref":format!("#/components/schemas/{schema}")}}}});
        op["responses"] = json!({"200":{"description":"Current card or board","content":{"application/json":{"schema":{"$ref":format!("#/components/schemas/{response}")}}}},
            "400":error("invalidRequest: malformed JSON, too large, wrong content type, or invalid title/status", "ChannelKanbanInvalidRequest"),
            "401":{"description":"unauthorized: configured pharos-daemon authentication rejected the request","content":{"application/json":{"schema":{"$ref":"#/components/schemas/ChannelKanbanUnauthorized"}}}},
            "403":error("forbiddenAdminAction: member-token header is present", "ChannelKanbanForbidden"),
            "404":error("conversationNotFound or a configured service's not-found error", "ChannelKanbanNotFound"),
            "409":error("Conflict returned by the configured service", "ChannelKanbanConflict"),
            "500":error("backendError: chat store unavailable or failed", "ChannelKanbanBackendError"),
            "502":error("unsupportedOperation: Kanban service is not configured; operationFailed: lifecycle store failure", "ChannelKanbanUnavailable")});
        op["responses"]["400"]["content"]["text/plain"] = json!({"schema":{"type":"string","description":"Axum path extraction failure, including invalid UTF-8."}});
        if let Some(request) = request {
            op["requestBody"] = json!({"required":true,"description":"The server also accepts application media types with a +json structured syntax suffix; the standard content entry describes application/json.","content":{"application/json":{"schema":{"$ref":format!("#/components/schemas/{request}")}}}});
            op["x-pharos-wire-constraints"] = json!({"maximumRequestBodyBytes":16777216,"acceptedRequestMediaTypes":{"exact":["application/json"],"type":"application","structuredSyntaxSuffix":"json"},"jsonSchemaValidationEquivalent":false});
            if method == "patch" {
                op["x-pharos-wire-constraints"]["position"] = json!({"numericFormat":"signed-int64","jsonToken":"integer without decimal point or exponent","examplesRejected":["1.0","1e0"],"schemaIntegerIsMathematical":true});
            }
        }
    }
}
