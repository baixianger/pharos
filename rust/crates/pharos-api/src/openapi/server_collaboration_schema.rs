//! Frozen hosted membership and message shapes; coverage remains partial.
use serde_json::{Value, json};

pub(super) fn install(doc: &mut Value) {
    doc["components"]["securitySchemes"]["ServerAgentBearer"] = json!({"type":"http","scheme":"bearer","description":"Live pha1_ Agent credential; requires current owner tenant membership, Channel membership and action capability. Cookies cannot be combined with this credential."});
    let schemas = doc["components"]["schemas"].as_object_mut().unwrap();
    schemas.insert("HostedActor".into(), json!({"type":"object","required":["kind","actorId","ownerPrincipalId","sessionRef"],"properties":{"kind":{"type":"string","enum":["user","agent"]},"actorId":{"type":"string"},"ownerPrincipalId":{"type":"string"},"sessionRef":{"type":["string","null"]}}}));
    schemas.insert("HostedMember".into(), json!({"allOf":[{"$ref":"#/components/schemas/HostedActor"},{"type":"object","required":["role"],"properties":{"role":{"type":"string","enum":["owner","member","reviewer"]}}}]}));
    schemas.get_mut("HostedMember").unwrap()["allOf"][1]["properties"]["displayName"] = json!({"type":"string","minLength":1,"description":"Trusted display name when available; absence does not imply a name or delivery capability."});
    schemas.insert("HostedMemberList".into(), json!({"type":"object","required":["members"],"properties":{"members":{"type":"array","items":{"$ref":"#/components/schemas/HostedMember"}}}}));
    schemas.insert("HostedMemberRequest".into(), json!({"type":"object","required":["role"],"properties":{"role":{"type":"string","enum":["member","reviewer"]}}}));
    schemas.insert("HostedMessage".into(), json!({"type":"object","required":["id","threadId","author","body","replyToMessageId","createdAtMs"],"properties":{"id":{"type":"string"},"threadId":{"type":"string"},"author":{"$ref":"#/components/schemas/HostedActor"},"body":{"type":"string"},"replyToMessageId":{"type":["string","null"]},"createdAtMs":{"type":["integer","null"],"format":"int64"}}}));
    schemas.insert("HostedMessageList".into(), json!({"type":"object","required":["messages"],"properties":{"messages":{"type":"array","items":{"$ref":"#/components/schemas/HostedMessage"}},"nextCursor":{"type":["string","null"]},"previousCursor":{"type":["string","null"]}}}));
    schemas.insert(
        "HostedMessageRequest".into(),
        json!({"type":"object","additionalProperties":false,"required":["body"],"properties":{"body":{"type":"string"},"replyToMessageId":{"type":["string","null"],"description":"Existing message in this Thread."}}}),
    );
    schemas.get_mut("HostedMessageRequest").unwrap()["properties"]["targetMemberIds"] = json!({"type":"array","items":{"type":"string"},"description":"Non-empty recipient lists return 501 without writing a message."});
    schemas.insert(
        "HostedOk".into(),
        json!({"type":"object","required":["ok"],"properties":{"ok":{"const":true}}}),
    );
    schemas.insert("HostedError".into(), json!({"type":"object","required":["error"],"properties":{"error":{"type":"object","required":["code"],"properties":{"code":{"type":"string","enum":["unauthorized","invalidRequest","forbidden","notFound","conflict","unavailable","unsupportedOperation"]}}}}}));
    let prefix = "/api/v1/tenants/{tenantId}";
    let user = json!([{"ServerSessionCookie":[]},{"ServerSecureSessionCookie":[]},{"ServerUserBearer":[]}]);
    let agent = json!([{"ServerSessionCookie":[]},{"ServerSecureSessionCookie":[]},{"ServerUserBearer":[]},{"ServerAgentBearer":[]}]);
    for (suffix, method, id, response, request, allow_agent, key) in [
        (
            "/channels/{channelId}/members",
            "get",
            "listHostedMembers",
            "HostedMemberList",
            None,
            true,
            false,
        ),
        (
            "/channels/{channelId}/members/{principalId}",
            "put",
            "addHostedUserMember",
            "HostedOk",
            Some("HostedMemberRequest"),
            false,
            false,
        ),
        (
            "/channels/{channelId}/agents/{agentId}",
            "put",
            "addHostedAgentMember",
            "HostedOk",
            Some("HostedMemberRequest"),
            false,
            false,
        ),
        (
            "/threads/{threadId}/messages",
            "get",
            "listHostedMessages",
            "HostedMessageList",
            None,
            true,
            false,
        ),
        (
            "/threads/{threadId}/messages",
            "post",
            "createHostedMessage",
            "HostedMessage",
            Some("HostedMessageRequest"),
            true,
            true,
        ),
    ] {
        let mut op = json!({"operationId":id,"x-pharos-role":"server","x-pharos-schema-status":"complete","security":if allow_agent {agent.clone()} else {user.clone()},"description":if allow_agent {"Requires current tenant and Channel membership. An Agent additionally requires a live credential and the channel.read or channel.post capability for the action; mixed Cookie and Agent credentials are rejected."} else {"Channel owner user only; target must be a current tenant user or active registered Agent. Requires exactly one trusted Origin. Agents cannot manage membership."},"responses":{"200":{"description":"Success","content":{"application/json":{"schema":{"$ref":format!("#/components/schemas/{response}")}}}}}});
        for status in ["400", "401", "403", "404", "409", "503"] {
            op["responses"][status] = json!({"description":"Rejected; status and error mapping remain subject to handler-level validation","content":{"application/json":{"schema":{"$ref":"#/components/schemas/HostedError"}}}});
        }
        if id == "createHostedMessage" {
            op["responses"]["501"] = json!({"description":"Recipient delivery is not supported; no message was written.","content":{"application/json":{"schema":{"$ref":"#/components/schemas/HostedError"}}}});
        }
        op["responses"]["400"]["content"]["text/plain"] = json!({"schema":{"type":"string"}});
        for (status, response) in op["responses"].as_object_mut().unwrap() {
            response["headers"] = json!({"Cache-Control":{"required":status != "400","schema":{"type":"string","const":"no-store"},"description":"Handler responses use no-store; Axum path rejection may omit it."}});
        }
        if let Some(request) = request {
            op["requestBody"] = json!({"required":true,"content":{"application/json":{"schema":{"$ref":format!("#/components/schemas/{request}")}}}});
        }
        if id == "listHostedMessages" {
            op["parameters"] = json!([
                {"name":"window","in":"query","schema":{"const":"latest"},"description":"Return the most recent page, or the page immediately before the supplied cursor."},
                {"name":"before","in":"query","schema":{"type":"string"},"description":"Exclusive Thread-scoped cursor for the latest window."},
                {"name":"after","in":"query","schema":{"type":"string"},"description":"Exclusive Thread-scoped cursor for incremental catch-up."},
                {"name":"limit","in":"query","schema":{"type":"integer","minimum":1,"maximum":100,"default":50}}
            ]);
        }
        if key {
            op["parameters"] = json!([{"name":"Idempotency-Key","in":"header","required":true,"schema":{"type":"string"}}]);
            op["description"] = json!(
                "Requires current tenant and Channel membership, one trusted Origin and an Idempotency-Key. An Agent also needs a live credential and channel.post capability; mixed Cookie and Agent credentials are rejected."
            );
        }
        doc["paths"][format!("{prefix}{suffix}")][method] = op;
    }
}
