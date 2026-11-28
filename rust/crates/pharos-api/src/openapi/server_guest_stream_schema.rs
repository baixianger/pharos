//! Guest discovery and scoped streams. Install after server_guest_invitation_schema.
use serde_json::{Value, json};
pub(super) fn install(doc: &mut Value) {
    let s = doc["components"]["schemas"].as_object_mut().unwrap();
    s.insert("ServerGuestThread".into(),json!({"type":"object","required":["id","channelId","title"],"properties":{"id":{"type":"string"},"channelId":{"type":"string"},"title":{"type":"string"}}}));
    s.insert("ServerGuestMessage".into(),json!({"type":"object","required":["id","channelId","threadId","text","replyTo","authorKind","authorHomeTenant","authorAgentId","authorPrincipalId"],"properties":{"id":{"type":"string"},"channelId":{"type":"string"},"threadId":{"type":["string","null"]},"text":{"type":"string"},"replyTo":{"type":["string","null"]},"authorKind":{"type":"string","description":"Historical author kind can be unknown."},"authorHomeTenant":{"type":["string","null"]},"authorAgentId":{"type":["string","null"]},"authorPrincipalId":{"type":["string","null"]}}}));
    s.insert("ServerGuestThreadBody".into(),json!({"type":"object","additionalProperties":false,"required":["title"],"properties":{"title":{"type":"string"}}}));
    for (kind, reply) in [("Agent", "replyTo"), ("Human", "replyToMessageId")] {
        s.insert(format!("Server{kind}GuestMessageBody"),json!({"type":"object","additionalProperties":false,"required":["body"],"properties":{"body":{"type":"string"},(reply):{"type":["string","null"]}}}));
    }
    let cursor = json!({"type":"string","description":"Opaque cursor, at most 256 UTF-8 bytes with no control characters."});
    for kind in ["Agent", "Human"] {
        let home = if kind == "Agent" {
            "guest-tenants"
        } else {
            "human-guest-tenants"
        };
        let base = format!("/api/v1/{home}/{{home}}/hosts/{{host}}/grants/{{grant}}");
        for (suffix, method, label, shape) in [
            ("/threads", "get", "listThreads", "threads"),
            ("/threads", "post", "createThread", "thread"),
            ("/messages", "get", "listMainMessages", "messages"),
            ("/messages", "post", "sendMainMessage", "message"),
            (
                "/threads/{thread}/messages",
                "get",
                "listThreadMessages",
                "messages",
            ),
            (
                "/threads/{thread}/messages",
                "post",
                "sendThreadMessage",
                "message",
            ),
            (
                "/thread-requests/{key}",
                "get",
                "getThreadRequest",
                "thread",
            ),
            (
                "/message-requests/{key}",
                "get",
                "getMessageRequest",
                "message",
            ),
        ] {
            let post = method == "post";
            let plural = shape == "threads" || shape == "messages";
            let singular = if shape == "thread" || shape == "threads" {
                "ServerGuestThread"
            } else {
                "ServerGuestMessage"
            };
            let response = if plural {
                json!({"type":"object","required":[shape,"nextCursor"],"properties":{(shape):{"type":"array","items":{"$ref":format!("#/components/schemas/{singular}")}},"nextCursor":{"type":["string","null"]}}})
            } else {
                json!({"type":"object","required":[shape],"properties":{(shape):{"$ref":format!("#/components/schemas/{singular}")}}})
            };
            let agent = kind == "Agent";
            let sec = if agent {
                json!([{"ServerAgentBearer":[]}])
            } else {
                json!([{"ServerSessionCookie":[]},{"ServerSecureSessionCookie":[]}])
            };
            let mut op = json!({"operationId":format!("{label}{kind}Guest"),"x-pharos-role":"server","x-pharos-schema-status":"incomplete","security":sec,"description":"Guest flag required; current home and host grants are checked for each operation. Agent bearer excludes Cookie and needs channel.read or channel.post. Human uses current User session. Request receipts are scoped to actor and grant.","responses":{"200":{"description":"Success","content":{"application/json":{"schema":response}}}}});
            for (status, code) in [
                ("400", "invalidRequest"),
                ("401", "unauthorized"),
                ("403", "forbidden"),
                ("404", "notFound"),
                ("503", "unavailable"),
            ] {
                if agent && !post && status == "403" {
                    continue;
                }
                op["responses"][status] = json!({"description":"Request rejected","content":{"application/json":{"schema":{"type":"object","required":["error"],"properties":{"error":{"type":"object","required":["code"],"properties":{"code":{"const":code}}}}}}}});
            }
            if post {
                op["responses"]["409"] = json!({"description":"Mutation conflict","content":{"application/json":{"schema":{"type":"object","required":["error"],"properties":{"error":{"type":"object","required":["code"],"properties":{"code":{"const":"conflict"}}}}}}}});
                op["parameters"] = json!([{"name":"Origin","in":"header","required":!agent,"schema":{"type":"string"},"description":"If supplied for Agent must be a single trusted Origin; Human requires it."},{"name":"Idempotency-Key","in":"header","required":true,"schema":{"type":"string","minLength":1,"maxLength":128,"pattern":"^[A-Za-z0-9_.~-]+$","not":{"enum":[".",".."]}}}]);
                let body = if shape == "thread" {
                    "ServerGuestThreadBody".into()
                } else {
                    format!("Server{kind}GuestMessageBody")
                };
                op["requestBody"] = json!({"required":true,"content":{"application/json":{"schema":{"$ref":format!("#/components/schemas/{body}")}}}});
            } else if plural {
                op["parameters"] = json!([{"name":"after","in":"query","schema":cursor},{"name":"limit","in":"query","schema":{"type":"integer","minimum":1,"maximum":100,"default":50}}]);
            }
            op["responses"]["400"]["content"]["text/plain"] = json!({"schema":{"type":"string"}});
            for (status, r) in op["responses"].as_object_mut().unwrap() {
                r["headers"] = json!({"Cache-Control":{"required":status!="400","schema":{"const":"no-store"}}});
            }
            doc["paths"][format!("{base}{suffix}")][method] = op;
        }
    }
    for (path, id, kind, discovery) in [
        (
            "/api/v1/guest-tenants/{home}/agents/{agent}/discovery",
            "discoverAgentGuest",
            "Agent",
            true,
        ),
        (
            "/api/v1/human-guest-tenants/{home}/discovery",
            "discoverHumanGuest",
            "Human",
            true,
        ),
        (
            "/api/v1/guest-tenants/{home}/hosts/{host}/agents/{agent}/grants",
            "listAgentGuestHomeGrants",
            "Agent",
            false,
        ),
    ] {
        let inv = format!("#/components/schemas/Server{kind}GuestInvitation");
        let grant = format!("#/components/schemas/Server{kind}GuestGrant");
        let body = if discovery {
            json!({"type":"object","required":["items","nextCursor"],"properties":{"items":{"type":"array","items":{"oneOf":[{"type":"object","required":["hostTenantId","invitation"],"properties":{"hostTenantId":{"type":"string"},"invitation":{"$ref":inv}}},{"type":"object","required":["hostTenantId","grant"],"properties":{"hostTenantId":{"type":"string"},"grant":{"$ref":grant}}}]}},"nextCursor":{"type":["string","null"]}}})
        } else {
            json!({"type":"object","required":["hostTenantId","grants"],"properties":{"hostTenantId":{"type":"string"},"grants":{"type":"array","items":{"$ref":grant}}}})
        };
        let mut op = json!({"operationId":id,"x-pharos-role":"server","x-pharos-schema-status":"incomplete","security":[{"ServerSessionCookie":[]},{"ServerSecureSessionCookie":[]}],"description":"Feature-gated; current User session, home membership, recipient identity and authoritative source are revalidated. Discovery cursor is opaque.","responses":{"200":{"description":"Success","content":{"application/json":{"schema":body}}}}});
        for (status, code) in [
            ("400", "invalidRequest"),
            ("401", "unauthorized"),
            ("403", "forbidden"),
            ("404", "notFound"),
            ("503", "unavailable"),
        ] {
            op["responses"][status] = json!({"description":"Request rejected","content":{"application/json":{"schema":{"type":"object","required":["error"],"properties":{"error":{"type":"object","required":["code"],"properties":{"code":{"const":code}}}}}}}});
        }
        if discovery {
            op["parameters"] = json!([{"name":"after","in":"query","schema":cursor},{"name":"limit","in":"query","schema":{"type":"integer","minimum":1,"maximum":100,"default":50}}]);
        }
        op["responses"]["400"]["content"]["text/plain"] = json!({"schema":{"type":"string"}});
        for (status, r) in op["responses"].as_object_mut().unwrap() {
            r["headers"] =
                json!({"Cache-Control":{"required":status!="400","schema":{"const":"no-store"}}});
        }
        doc["paths"][path]["get"] = op;
    }
}
