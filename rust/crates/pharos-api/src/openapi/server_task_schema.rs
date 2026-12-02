//! Hosted channels, tasks and Node command contracts; install after collaboration schemas.
use serde_json::{Value, json};

pub(super) fn install(doc: &mut Value) {
    doc["components"]["securitySchemes"]["NodeCredential"]["description"] = json!(
        "One-time-issued phn1_ Node bearer credential, bound to a tenant and principal membership. Authorizes that Node status and its own grants and command claim, control and receipt routes; does not grant user identity. Cookie headers are rejected."
    );
    let schemas = doc["components"]["schemas"].as_object_mut().unwrap();
    schemas.insert("HostedTaskError".into(), json!({"type":"object","required":["error"],"properties":{"error":{"type":"object","required":["code"],"properties":{"code":{"enum":["unauthorized","invalidRequest","unsupported","forbidden","notFound","conflict","unavailable"]}}}}}));
    for (name, schema) in [
        (
            "HostedChannel",
            json!({"type":"object","required":["id","name"],"properties":{"id":{"type":"string"},"name":{"type":"string"}}}),
        ),
        (
            "HostedThread",
            json!({"type":"object","required":["id","channelId","title"],"properties":{"id":{"type":"string"},"channelId":{"type":"string"},"title":{"type":"string"}}}),
        ),
        (
            "HostedTask",
            json!({"type":"object","required":["threadId","objective","state","revision","result","resultDigest","reviewPolicy","cancelStatus","author","createdAt","updatedAt","attempts","reviews"],"properties":{"threadId":{"type":"string"},"objective":{"type":"string"},"state":{"enum":["ready","queued","running","awaiting_review","uncertain","cancel_requested","completed","failed","cancelled"]},"revision":{"type":"integer","format":"int64","minimum":-9223372036854775808i64,"maximum":9223372036854775807i64},"result":{"type":["string","null"]},"resultDigest":{"anyOf":[{"type":"null"},{"type":"string","minLength":64,"maxLength":64,"pattern":"^[0-9a-f]{64}$"}]},"reviewPolicy":{"type":"string"},"cancelStatus":{"enum":[null,"unsupported","uncertain","not_authorized"],"description":"Cancellation outcome reported by Node; meaningful while cancel_requested."},"author":{"type":["string","null"],"description":"Persisted creator member key."},"createdAt":{"type":["integer","null"],"description":"Unix seconds from durable creation event."},"updatedAt":{"type":["integer","null"],"description":"Unix seconds from latest retained task event."},"attempts":{"type":"array","items":{"type":"object","required":["operationId","nodeId","grantId","grantRevision","sessionRef","projectRef","state","leaseEpoch","dispatcher"],"properties":{"operationId":{"type":"string"},"nodeId":{"type":"string"},"grantId":{"type":"string"},"grantRevision":{"type":"integer"},"sessionRef":{"type":"string"},"projectRef":{"type":["string","null"]},"state":{"enum":["queued","leased","started","uncertain","completed","failed","cancelled"]},"leaseEpoch":{"type":"integer"},"dispatcher":{"type":["string","null"]}}}},"reviews":{"type":"array","items":{"type":"object","required":["id","revision","resultDigest","reviewer","approved"],"properties":{"id":{"type":"string"},"revision":{"type":"integer"},"resultDigest":{"type":"string"},"reviewer":{"type":"string"},"approved":{"type":"boolean"}}}}},"oneOf":[{"properties":{"result":{"type":"null"},"resultDigest":{"type":"null"}}},{"properties":{"result":{"type":"string"},"resultDigest":{"type":"string"}}}]}),
        ),
        (
            "HostedCreateTask",
            json!({"type":"object","additionalProperties":false,"required":["objective","reviewPolicy"],"properties":{"objective":{"type":"string","description":"Nonblank; at most 16384 UTF-8 bytes."},"reviewPolicy":{"enum":["required","none"],"description":"Agent-created tasks must use required."}}}),
        ),
        (
            "HostedDispatchTask",
            json!({"type":"object","additionalProperties":false,"required":["nodeId","grantId","expectedRevision"],"properties":{"nodeId":{"type":"string"},"grantId":{"type":"string"},"expectedRevision":{"type":"integer","format":"int64","minimum":-9223372036854775808i64,"maximum":9223372036854775807i64}}}),
        ),
        (
            "HostedCancelTask",
            json!({"type":"object","additionalProperties":false,"required":["expectedRevision"],"properties":{"expectedRevision":{"type":"integer","format":"int64","minimum":-9223372036854775808i64,"maximum":9223372036854775807i64}}}),
        ),
        (
            "HostedReviewTask",
            json!({"type":"object","additionalProperties":false,"required":["revision","resultDigest","approve"],"properties":{"revision":{"type":"integer","format":"int64","minimum":-9223372036854775808i64,"maximum":9223372036854775807i64},"resultDigest":{"type":"string"},"approve":{"type":"boolean"}}}),
        ),
        (
            "HostedGrant",
            json!({"type":"object","additionalProperties":false,"required":["channelId","sessionRef","allowedOperations","expiresAt","revision","enabled"],"properties":{"channelId":{"type":"string"},"sessionRef":{"type":"string"},"projectRef":{"type":["string","null"]},"allowedOperations":{"enum":[["session.send"],["session.send","desktop.control"]]},"expiresAt":{"type":"integer","format":"int64","minimum":-9223372036854775808i64,"maximum":9223372036854775807i64},"revision":{"type":"integer","format":"int64","minimum":-9223372036854775808i64,"maximum":9223372036854775807i64},"enabled":{"type":"boolean"}}}),
        ),
        (
            "HostedReceipt",
            json!({"type":"object","additionalProperties":false,"required":["attemptId","leaseEpoch","kind"],"properties":{"attemptId":{"type":"string","description":"Must equal operationId in path."},"leaseEpoch":{"type":"integer","format":"int64","minimum":-9223372036854775808i64,"maximum":9223372036854775807i64},"kind":{"enum":["started","completed","failed","uncertain","cancelled"]},"result":{"type":["string","null"],"description":"At most 16384 UTF-8 bytes."},"cancelRevision":{"type":["integer","null"],"format":"int64","minimum":-9223372036854775808i64,"maximum":9223372036854775807i64}},"allOf":[{"if":{"properties":{"kind":{"const":"started"}},"required":["kind"]},"then":{"properties":{"result":{"type":"null"}}}},{"if":{"properties":{"kind":{"enum":["completed","failed"]}},"required":["kind"]},"then":{"required":["result"],"properties":{"result":{"type":"string"}}}},{"if":{"properties":{"kind":{"const":"cancelled"}},"required":["kind"]},"then":{"required":["cancelRevision"],"properties":{"cancelRevision":{"type":"integer"},"result":{"type":"null"}}},"else":{"properties":{"cancelRevision":{"type":"null"}}}}]}),
        ),
        (
            "HostedCancelControl",
            json!({"type":"object","additionalProperties":false,"required":["attemptId","leaseEpoch"],"properties":{"attemptId":{"type":"string","description":"Must equal operationId in path."},"leaseEpoch":{"type":"integer","format":"int64","minimum":-9223372036854775808i64,"maximum":9223372036854775807i64}}}),
        ),
        (
            "HostedCancelReport",
            json!({"type":"object","additionalProperties":false,"required":["attemptId","leaseEpoch","cancelRevision","status"],"properties":{"attemptId":{"type":"string","description":"Must equal operationId in path."},"leaseEpoch":{"type":"integer","format":"int64","minimum":-9223372036854775808i64,"maximum":9223372036854775807i64},"cancelRevision":{"type":"integer","format":"int64","minimum":-9223372036854775808i64,"maximum":9223372036854775807i64},"status":{"enum":["unsupported","uncertain","not_authorized"],"description":"not_authorized leaves cancellation pending; it does not grant permission or call the provider."}}}),
        ),
        (
            "HostedCommand",
            json!({"type":"object","required":["channelId","operationId","attemptId","threadId","nodeId","grantId","grantRevision","sessionRef","projectRef","leaseEpoch","leaseExpiresAt","operation","objective"],"properties":{"channelId":{"type":"string"},"operationId":{"type":"string"},"attemptId":{"type":"string"},"threadId":{"type":"string"},"nodeId":{"type":"string"},"grantId":{"type":"string"},"grantRevision":{"type":"integer","format":"int64","minimum":-9223372036854775808i64,"maximum":9223372036854775807i64},"sessionRef":{"type":"string"},"projectRef":{"type":["string","null"]},"leaseEpoch":{"type":"integer","format":"int64","minimum":-9223372036854775808i64,"maximum":9223372036854775807i64},"leaseExpiresAt":{"type":"integer","format":"int64","minimum":-9223372036854775808i64,"maximum":9223372036854775807i64},"operation":{"enum":["session.send","ephemeral.run"]},"objective":{"type":"string","description":"For ephemeral.run, JSON envelope with pharos=ephemeral.run (ADR-0019)."}}}),
        ),
        (
            "HostedTarget",
            json!({"type":"object","required":["nodeId","grantId","sessionRef","projectRef","revision","expiresAt"],"properties":{"nodeId":{"type":"string"},"grantId":{"type":"string"},"sessionRef":{"type":"string"},"projectRef":{"type":["string","null"]},"revision":{"type":"integer","format":"int64","minimum":-9223372036854775808i64,"maximum":9223372036854775807i64},"expiresAt":{"type":"integer","format":"int64","minimum":-9223372036854775808i64,"maximum":9223372036854775807i64}}}),
        ),
        (
            "HostedDispatchEphemeralRun",
            json!({"type":"object","additionalProperties":false,"required":["channelId","threadId","nodeId","objective"],"properties":{"channelId":{"type":"string"},"threadId":{"type":"string"},"nodeId":{"type":"string"},"objective":{"type":"string","description":"JSON ephemeral.run envelope (vendor, workspace, brief)."}}}),
        ),
        (
            "HostedEphemeralProgress",
            json!({"type":"object","additionalProperties":false,"required":["runId","status","attempt"],"properties":{"runId":{"type":"string"},"status":{"type":"string"},"contextPercent":{"type":["integer","null"],"minimum":0,"maximum":100},"recentTools":{"type":"array","items":{"type":"string"}},"attempt":{"type":"integer","minimum":1,"maximum":2}}}),
        ),
        (
            "HostedEphemeralResult",
            json!({"type":"object","additionalProperties":false,"required":["runId","delivered","attempts"],"properties":{"runId":{"type":"string"},"delivered":{"type":"boolean"},"attempts":{"type":"integer","minimum":1,"maximum":2},"reportJson":{"type":["string","null"]},"detail":{"type":["string","null"]}}}),
        ),
    ] {
        schemas.insert(name.into(), schema);
    }
    let reference = |n: &str| json!({"$ref":format!("#/components/schemas/{n}")});
    let list = |field: &str, n: &str| json!({"type":"object","required":[field],"properties":{(field):{"type":"array","items":{"$ref":format!("#/components/schemas/{n}")}}}});
    let input = |field: &str| json!({"type":"object","required":[field],"properties":{(field):{"type":"string"}}});
    let ok = reference("HostedOk");
    let base = "/api/v1/tenants/{tenantId}";
    let entries = vec![
        (
            "/channels",
            "get",
            "listHostedChannels",
            None,
            list("channels", "HostedChannel"),
            "read",
            false,
        ),
        (
            "/channels",
            "post",
            "createHostedChannel",
            Some(input("name")),
            reference("HostedChannel"),
            "user",
            true,
        ),
        (
            "/channels/{channelId}/threads",
            "get",
            "listHostedThreads",
            None,
            list("threads", "HostedThread"),
            "read",
            false,
        ),
        (
            "/channels/{channelId}/threads",
            "post",
            "createHostedThread",
            Some(input("title")),
            reference("HostedThread"),
            "post",
            true,
        ),
        (
            "/channels/{channelId}/tasks",
            "get",
            "listHostedTasks",
            None,
            json!({"type":"object","required":["tasks","nextCursor"],"properties":{"tasks":{"type":"array","items":reference("HostedTask")},"nextCursor":{"type":["string","null"],"description":"Pass as before for the next page; a full final page may be followed by an empty page."}}}),
            "read",
            false,
        ),
        (
            "/channels/{channelId}/execution-targets",
            "get",
            "listHostedTargets",
            None,
            list("targets", "HostedTarget"),
            "read",
            false,
        ),
        (
            "/tasks/{threadId}",
            "get",
            "getHostedTask",
            None,
            reference("HostedTask"),
            "read",
            false,
        ),
        (
            "/tasks/{threadId}",
            "post",
            "createHostedTask",
            Some(reference("HostedCreateTask")),
            reference("HostedTask"),
            "task.create",
            true,
        ),
        (
            "/tasks/{threadId}/dispatch",
            "post",
            "dispatchHostedTask",
            Some(reference("HostedDispatchTask")),
            json!({"type":"object","required":["operationId","dispatchAcceptance"],"properties":{"operationId":{"type":"string"},"dispatchAcceptance":{"const":"accepted","description":"Confirms that dispatch was durably accepted."}}}),
            "task.dispatch",
            true,
        ),
        (
            "/tasks/{threadId}/dispatch/receipt",
            "post",
            "getHostedDispatchReceipt",
            Some(reference("HostedDispatchTask")),
            json!({"type":"object","required":["operationId","dispatchAcceptance"],"properties":{"operationId":{"type":"string"},"dispatchAcceptance":{"const":"accepted","description":"Confirms that dispatch was durably accepted."}}}),
            "user",
            true,
        ),
        (
            "/tasks/{threadId}/cancel",
            "post",
            "cancelHostedTask",
            Some(reference("HostedCancelTask")),
            reference("HostedTask"),
            "task.dispatch",
            false,
        ),
        (
            "/tasks/{threadId}/review",
            "post",
            "reviewHostedTask",
            Some(reference("HostedReviewTask")),
            ok.clone(),
            "user",
            false,
        ),
        (
            "/nodes/me/grants/{grantId}",
            "put",
            "publishHostedGrant",
            Some(reference("HostedGrant")),
            ok.clone(),
            "node",
            false,
        ),
        (
            "/channels/{channelId}/ephemeral-runs",
            "post",
            "dispatchEphemeralRun",
            Some(reference("HostedDispatchEphemeralRun")),
            json!({"type":"object","required":["runId","state"],"properties":{"runId":{"type":"string"},"state":{"type":"string"}}}),
            "user",
            true,
        ),
        (
            "/channels/{channelId}/ephemeral-runs/{runId}/cancel",
            "post",
            "cancelEphemeralRun",
            Some(json!({"type":"object","maxProperties":0})),
            json!({"type":"object","required":["runId","state"],"properties":{"runId":{"type":"string"},"state":{"const":"cancelled"}}}),
            "user",
            true,
        ),
        (
            "/nodes/me/ephemeral-runs/claim",
            "post",
            "claimEphemeralRun",
            Some(json!({"type":"object","maxProperties":0})),
            json!({"type":"object","required":["run"],"properties":{"run":{"oneOf":[{"type":"null"},{"type":"object","required":["runId","operation","objective","channelId","threadId","nodeId"],"properties":{"runId":{"type":"string"},"operation":{"const":"ephemeral.run"},"objective":{"type":"object"},"channelId":{"type":"string"},"threadId":{"type":"string"},"nodeId":{"type":"string"},"memberAgentId":{"type":"string"}}}]}}}),
            "node",
            false,
        ),
        (
            "/nodes/me/ephemeral-runs/{runId}/progress",
            "post",
            "postEphemeralProgress",
            Some(reference("HostedEphemeralProgress")),
            json!({"type":"object","required":["messageId"],"properties":{"messageId":{"type":"string"}}}),
            "node",
            false,
        ),
        (
            "/nodes/me/ephemeral-runs/{runId}/result",
            "post",
            "postEphemeralResult",
            Some(reference("HostedEphemeralResult")),
            json!({"type":"object","required":["messageId"],"properties":{"messageId":{"type":"string"}}}),
            "node",
            false,
        ),
        (
            "/nodes/me/commands/claim",
            "post",
            "claimHostedCommand",
            Some(json!({"type":"object","maxProperties":0})),
            json!({"type":"object","required":["command"],"properties":{"command":{"oneOf":[{"type":"null"},{"$ref":"#/components/schemas/HostedCommand"}]}}}),
            "node",
            false,
        ),
        (
            "/nodes/me/commands/{operationId}/receipt",
            "post",
            "receiptHostedCommand",
            Some(reference("HostedReceipt")),
            json!({"type":"object","required":["ok","leaseExpiresAt"],"properties":{"ok":{"const":true},"leaseExpiresAt":{"type":"integer","format":"int64","minimum":-9223372036854775808i64,"maximum":9223372036854775807i64}}}),
            "node",
            false,
        ),
        (
            "/nodes/me/commands/{operationId}/cancel-control",
            "post",
            "getHostedCancelControl",
            Some(reference("HostedCancelControl")),
            json!({"type":"object","required":["cancelRevision"],"properties":{"cancelRevision":{"type":["integer","null"],"format":"int64","minimum":-9223372036854775808i64,"maximum":9223372036854775807i64}}}),
            "node",
            false,
        ),
        (
            "/nodes/me/commands/{operationId}/cancel-report",
            "post",
            "reportHostedCancellation",
            Some(reference("HostedCancelReport")),
            ok.clone(),
            "node",
            false,
        ),
        (
            "/channels/{channelId}/members/{principalId}",
            "delete",
            "removeHostedUserMember",
            None,
            ok.clone(),
            "user",
            false,
        ),
        (
            "/channels/{channelId}/agents/{agentId}",
            "delete",
            "removeHostedAgentMember",
            None,
            ok,
            "user",
            false,
        ),
    ];
    for (suffix, method, id, request, response, auth, key) in entries {
        let security = if auth == "node" {
            json!([{"NodeCredential":[]}])
        } else if auth == "user" {
            json!([{"ServerSessionCookie":[]},{"ServerSecureSessionCookie":[]},{"ServerUserBearer":[]}])
        } else {
            json!([{"ServerSessionCookie":[]},{"ServerSecureSessionCookie":[]},{"ServerUserBearer":[]},{"ServerAgentBearer":[]}])
        };
        let description = if auth == "node" {
            "Node bearer only, no Cookie; current bound owner membership required.".to_string()
        } else if auth == "user" {
            "User only; Agent credentials are rejected. Mutations require exactly one trusted Origin; review is human-only.".to_string()
        } else {
            format!(
                "Current tenant and Channel membership required; Agent additionally needs {} capability. Mutations require exactly one trusted Origin; mixed Cookie and Agent credentials are rejected.",
                match auth {
                    "read" => "channel.read",
                    "post" => "channel.post",
                    v => v,
                }
            )
        };
        let mut op = json!({"operationId":id,"x-pharos-role":"server","x-pharos-schema-status":"incomplete","security":security,"description":description,"responses":{"200":{"description":"Success","content":{"application/json":{"schema":response}}}}});
        let statuses: &[&str] = match id {
            "listHostedChannels" | "claimHostedCommand" => &["400", "401", "403", "503"],
            "createHostedChannel" => &["400", "401", "403", "409", "503"],
            "listHostedThreads" | "listHostedTasks" | "listHostedTargets" | "getHostedTask" => {
                &["400", "401", "403", "404", "503"]
            }
            _ => &["400", "401", "403", "404", "409", "503"],
        };
        for &status in statuses {
            let codes = match status {
                "400" if id == "publishHostedGrant" => json!(["invalidRequest", "unsupported"]),
                "400" => json!(["invalidRequest"]),
                "401" if auth != "user" && auth != "node" => json!(["unauthorized", "forbidden"]),
                "401" => json!(["unauthorized"]),
                "403" => json!(["forbidden"]),
                "404" => json!(["notFound"]),
                "409" => json!(["conflict"]),
                _ if auth != "user" && auth != "node" => json!(["unavailable", "forbidden"]),
                _ => json!(["unavailable"]),
            };
            op["responses"][status] = json!({"description":"Request rejected; status depends on authentication, path, validation and store state","content":{"application/json":{"schema":{"allOf":[{"$ref":"#/components/schemas/HostedTaskError"},{"properties":{"error":{"properties":{"code":{"enum":codes}}}}}]}}}});
        }
        op["responses"]["400"]["content"]["text/plain"] = json!({"schema":{"type":"string"}});
        for (status, r) in op["responses"].as_object_mut().unwrap() {
            r["headers"] = json!({"Cache-Control":{"required":status!="400","schema":{"const":"no-store"},"description":"Handler responses use no-store; framework path rejection may omit it."}});
        }
        if let Some(request) = request {
            op["requestBody"] = json!({"required":true,"description":"application/json; body limit 16384 bytes.","content":{"application/json":{"schema":request}}});
        }
        let mut parameters = Vec::new();
        if method != "get" && auth != "node" {
            parameters.push(json!({"name":"Origin","in":"header","required":true,"schema":{"type":"string"},"description":"Exactly one trusted Origin."}));
        }
        if key {
            parameters.push(json!({"name":"Idempotency-Key","in":"header","required":true,"schema":{"type":"string"},"description":"Exactly one value; nonblank after trimming."}));
        }
        if id == "listHostedTasks" {
            parameters.push(json!({"name":"limit","in":"query","schema":{"type":"integer","minimum":1,"maximum":100,"default":100}}));
            parameters.push(json!({"name":"before","in":"query","schema":{"type":"string"},"description":"Thread ID from nextCursor; newest creation first."}));
            parameters.push(json!({"name":"state","in":"query","schema":{"enum":["ready","queued","running","awaiting_review","uncertain","cancel_requested","completed","failed","cancelled"]}}));
        }
        if !parameters.is_empty() {
            op["parameters"] = json!(parameters);
        }
        if id == "getHostedDispatchReceipt" {
            op["description"] = json!(
                "Read-only lookup of the exact original dispatch key and body. A 404 is a point-in-time observation and does not establish that an earlier transaction cannot commit later."
            );
        }
        if suffix.starts_with("/nodes/me/commands/") {
            // These URLs are tombstones, not an alternate delivery transport.
            op["deprecated"] = json!(true);
            op["description"] = json!("Removed. Node session commands, receipts and cancellation control use the authenticated Node WebSocket stream only. No HTTP polling or fallback.");
            op["security"] = json!([]);
            op.as_object_mut().unwrap().remove("requestBody");
            let bad_host = op["responses"]["400"].clone();
            op["responses"] = json!({
                "400": bad_host,
                "410": {
                    "description": "Node commands are WebSocket-only.",
                    "headers": {"Cache-Control":{"required":true,"schema":{"const":"no-store"}}},
                    "content": {"application/json":{"schema":{
                        "type":"object","required":["error"],"properties":{"error":{
                            "type":"object","required":["code"],"properties":{"code":{"const":"nodeCommandsWebSocketOnly"}}
                        }}
                    }}}
                }
            });
        }
        // These mounted read endpoints have typed success bodies and no request body.
        if matches!(id, "listHostedChannels" | "listHostedThreads" | "listHostedTasks" | "getHostedTask") {
            op["x-pharos-schema-status"] = json!("complete");
        }
        doc["paths"][format!("{base}{suffix}")][method] = op;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn receipt_contract_is_separate_read_only_exact_request_lookup() {
        let mut doc = json!({"components":{"schemas":{}},"paths":{}});
        install(&mut doc);
        let op =
            &doc["paths"]["/api/v1/tenants/{tenantId}/tasks/{threadId}/dispatch/receipt"]["post"];
        assert_eq!(op["operationId"], "getHostedDispatchReceipt");
        assert!(
            op["parameters"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["name"] == "Idempotency-Key" && p["required"] == true)
        );
        assert_eq!(
            op["security"],
            json!([{"ServerSessionCookie":[]},{"ServerSecureSessionCookie":[]},{"ServerUserBearer":[]}])
        );
        assert!(op["responses"].get("404").is_some());
        assert!(op["responses"].get("409").is_some());
        assert!(
            op["description"]
                .as_str()
                .unwrap()
                .contains("does not establish")
        );
    }
    #[test]
    fn installs_strict_node_and_permissive_channel_shapes() {
        let mut doc = json!({"components":{"schemas":{}},"paths":{}});
        install(&mut doc);
        assert_eq!(
            doc["components"]["schemas"]["HostedGrant"]["additionalProperties"],
            false
        );
        assert_eq!(
            doc["components"]["schemas"]["HostedGrant"]["properties"]["allowedOperations"]["enum"],
            json!([["session.send"], ["session.send", "desktop.control"]])
        );
        assert!(
            doc["paths"]["/api/v1/tenants/{tenantId}/channels"]["post"]["requestBody"]["content"]
                ["application/json"]["schema"]
                .get("additionalProperties")
                .is_none()
        );
        for suffix in ["claim", "{operationId}/receipt", "{operationId}/cancel-control", "{operationId}/cancel-report"] {
            let op = &doc["paths"][format!("/api/v1/tenants/{{tenantId}}/nodes/me/commands/{suffix}")]["post"];
            assert_eq!(op["security"], json!([]));
            assert_eq!(op["deprecated"], true);
            assert!(op["responses"].get("200").is_none());
            assert!(op.get("requestBody").is_none());
            assert_eq!(op["responses"]["410"]["content"]["application/json"]["schema"]["properties"]["error"]["properties"]["code"]["const"], "nodeCommandsWebSocketOnly");
        }
    }
}
