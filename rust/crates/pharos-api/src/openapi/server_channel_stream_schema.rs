//! Channel main stream, pending mounted HTTP acceptance.
use serde_json::{json, Value};

pub(super) fn install(doc: &mut Value) {
    let schemas = doc["components"]["schemas"].as_object_mut().unwrap();
    schemas.insert("HostedMessageAuthor".into(), json!({"allOf":[{"$ref":"#/components/schemas/HostedActor"},{"type":"object","required":["origin","homeTenantId"],"properties":{"origin":{"enum":["local","guest"]},"homeTenantId":{"type":["string","null"]}},"oneOf":[{"properties":{"origin":{"const":"local"},"homeTenantId":{"type":"null"}}},{"properties":{"origin":{"const":"guest"},"homeTenantId":{"type":"string"},"sessionRef":{"type":"null"}}}]}]}));
    schemas["HostedMessageAuthor"]["allOf"][1]["properties"]["displayName"] = json!({"type":"string","minLength":1});
    // Messages carry provenance; membership actors use the unchanged HostedActor.
    if let Some(message) = schemas.get_mut("HostedMessage") {
        message["properties"]["author"] =
            json!({"$ref":"#/components/schemas/HostedMessageAuthor"});
    }
    schemas.insert("ServerChannelMainMessage".into(),json!({"type":"object","required":["id","channelId","author","body","replyToMessageId","createdAtMs"],"properties":{"id":{"type":"string"},"channelId":{"type":"string"},"author":{"$ref":"#/components/schemas/HostedMessageAuthor"},"body":{"type":"string"},"createdAtMs":{"type":"integer","format":"int64"},"replyToMessageId":{"type":["string","null"],"description":"Source message in this Channel main stream, or null."}}}));
    schemas.insert("ServerChannelMainSend".into(),json!({"type":"object","additionalProperties":false,"required":["body"],"properties":{"body":{"type":"string","description":"Nonblank and at most 16384 UTF-8 bytes."},"replyToMessageId":{"type":["string","null"],"description":"Existing message in this Channel main stream."}}}));
    schemas["ServerChannelMainSend"]["properties"]["targetMemberIds"] = json!({"type":"array","items":{"type":"string"},"description":"Non-empty recipient lists are not supported and return 501 without writing a message."});
    schemas.insert("ServerChannelMainPage".into(),json!({"type":"object","required":["messages"],"properties":{"messages":{"type":"array","items":{"$ref":"#/components/schemas/ServerChannelMainMessage"}},"nextCursor":{"type":["string","null"]},"previousCursor":{"type":["string","null"]}},"oneOf":[{"required":["nextCursor"]},{"required":["previousCursor"]}]}));
    schemas.insert("ServerChannelMainError".into(),json!({"type":"object","required":["error"],"properties":{"error":{"type":"object","required":["code"],"properties":{"code":{"enum":["unauthorized","invalidRequest","forbidden","notFound","conflict","unavailable","unsupportedOperation"]}}}}}));
    let base = "/api/v1/tenants/{tenantId}/channels/{channelId}/messages";
    let key =
        json!({"type":"string","pattern":"^(?!\\.{1,2}$)[A-Za-z0-9._~-]{1,128}$"});
    for (path, method, id, response) in [
        (
            base.to_string(),
            "get",
            "listServerChannelMainMessages",
            "ServerChannelMainPage",
        ),
        (
            base.to_string(),
            "post",
            "sendServerChannelMainMessage",
            "ServerChannelMainMessage",
        ),
        (
            format!("{base}/requests/{{requestId}}"),
            "get",
            "getServerChannelMainRequest",
            "ServerChannelMainMessage",
        ),
    ] {
        let mut op = json!({"operationId":id,"x-pharos-role":"server","x-pharos-schema-status":"complete","security":[{"ServerSessionCookie":[]},{"ServerSecureSessionCookie":[]}],"description":"User cookie session only; Authorization headers are rejected. Current tenant and Channel membership required. This is the shared Channel main stream, not a child Thread.","responses":{"200":{"description":"Success","content":{"application/json":{"schema":{"$ref":format!("#/components/schemas/{response}")}}}}}});
        let statuses: &[&str] = if method == "post" {
            &["400", "401", "403", "404", "409", "501", "503"]
        } else {
            &["400", "401", "403", "404", "503"]
        };
        for &code in statuses {
            let value = match code {
                "400" => "invalidRequest",
                "401" => "unauthorized",
                "403" => "forbidden",
                "404" => "notFound",
                "409" => "conflict",
                "501" => "unsupportedOperation",
                _ => "unavailable",
            };
            op["responses"][code] = json!({"description":"Request rejected","content":{"application/json":{"schema":{"allOf":[{"$ref":"#/components/schemas/ServerChannelMainError"},{"properties":{"error":{"properties":{"code":{"const":value}}}}}]}}}});
        }
        op["responses"]["400"]["content"]["text/plain"] = json!({"schema":{"type":"string"}});
        for (code, r) in op["responses"].as_object_mut().unwrap() {
            r["headers"] = json!({"Cache-Control":{"required":code!="400","schema":{"const":"no-store"},"description":"Handler responses use no-store; framework rejection may omit it."}});
        }
        if method == "post" {
            op["description"]=json!("User cookie session and current Channel membership required. Exactly one trusted Origin and one idempotency key. Same actor/key/payload replays the canonical message; changed payload conflicts. Preserve the key and use the owner-scoped request endpoint to recover uncertain sends.");
            op["parameters"] = json!([{"name":"Origin","in":"header","required":true,"schema":{"type":"string"}},{"name":"Idempotency-Key","in":"header","required":true,"schema":key.clone()}]);
            op["requestBody"] = json!({"required":true,"description":"application/json; maximum body 17000 bytes.","content":{"application/json":{"schema":{"$ref":"#/components/schemas/ServerChannelMainSend"}}}});
        } else if id == "listServerChannelMainMessages" {
            op["description"]=json!("User cookie session and current Channel membership required. Rows are chronological. With no cursor the default is latest with previousCursor; latest/before pages backwards and after pages forwards with nextCursor. Cursors are exclusive and must belong to this Channel main stream. A full page returns its boundary cursor; otherwise null. Unknown query keys are rejected.");
            op["parameters"] = json!([{"name":"window","in":"query","schema":{"const":"latest"},"description":"Latest mode; cannot be combined with after."},{"name":"before","in":"query","schema":{"type":"string","minLength":1},"description":"Exclusive main-stream message ID; at most 256 UTF-8 bytes, no controls. Requires window=latest."},{"name":"after","in":"query","schema":{"type":"string","minLength":1},"description":"Exclusive main-stream message ID; at most 256 UTF-8 bytes, no controls. Cannot be combined with window or before."},{"name":"limit","in":"query","schema":{"type":"integer","minimum":1,"maximum":100,"default":50}}]);
        } else {
            op["description"]=json!("User cookie session and current Channel membership required. Resolves only the current actor membership's idempotency receipt; missing or another actor's receipt is notFound. Does not retry the send.");
            op["parameters"] =
                json!([{"name":"requestId","in":"path","required":true,"schema":key.clone()}]);
        }
        doc["paths"][&path][method] = op;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn main_message_send_is_cookie_only_and_strict() {
        let mut doc = json!({"components":{"schemas":{}},"paths":{}});
        install(&mut doc);
        assert_eq!(
            doc["components"]["schemas"]["ServerChannelMainSend"]["additionalProperties"],
            false
        );
        assert_eq!(doc["components"]["schemas"]["ServerChannelMainSend"]["properties"]["replyToMessageId"]["type"], json!(["string","null"]));
        assert_eq!(doc["components"]["schemas"]["ServerChannelMainMessage"]["properties"]["createdAtMs"]["type"], "integer");
        assert_eq!(
            doc["paths"]["/api/v1/tenants/{tenantId}/channels/{channelId}/messages"]["post"]
                ["security"],
            json!([{"ServerSessionCookie":[]},{"ServerSecureSessionCookie":[]}])
        );
    }
}
