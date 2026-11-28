//! Thread-originated HumanRequest Server contract, pending integration acceptance.
use serde_json::{json, Value};

pub(super) fn install(doc: &mut Value) {
    let schemas = doc["components"]["schemas"].as_object_mut().unwrap();
    for (name, schema) in [
        (
            "ServerHumanOption",
            json!({"type":"object","additionalProperties":false,"required":["id","label"],"properties":{"id":{"type":"string","minLength":1,"description":"Nonblank, at most 128 UTF-8 bytes; unique within the request."},"label":{"type":"string","minLength":1,"description":"Nonblank, at most 1024 UTF-8 bytes."}}}),
        ),
        (
            "ServerHumanCreate",
            json!({"type":"object","additionalProperties":false,"required":["kind","question","options","eligible"],"properties":{"kind":{"enum":["approval","clarification","choice"]},"question":{"type":"string","minLength":1,"description":"Nonblank, at most 8192 UTF-8 bytes."},"options":{"type":"array","maxItems":32,"items":{"$ref":"#/components/schemas/ServerHumanOption"},"description":"Option IDs must be unique."},"eligible":{"enum":["members","reviewers"]},"expiresAt":{"type":["integer","null"],"format":"int64","minimum":-9223372036854775808i64,"maximum":9223372036854775807i64,"description":"Unix seconds, if supplied must be in the future."}},"allOf":[{"if":{"properties":{"kind":{"enum":["approval","choice"]}},"required":["kind"]},"then":{"properties":{"options":{"minItems":1}}}}]}),
        ),
        (
            "ServerHumanAnswer",
            json!({"type":"object","additionalProperties":false,"properties":{"optionId":{"type":["string","null"],"minLength":1,"description":"If set, must name one of the request's options."},"text":{"type":["string","null"],"minLength":1,"description":"If set, nonblank and at most 8192 UTF-8 bytes."}},"anyOf":[{"required":["optionId"],"properties":{"optionId":{"type":"string","minLength":1}}},{"required":["text"],"properties":{"text":{"type":"string","minLength":1}}}],"description":"At least one non-null answer is required; approval and choice require an option."}),
        ),
        (
            "ServerHumanDecide",
            json!({"type":"object","additionalProperties":false,"required":["revision","answer"],"properties":{"revision":{"type":"integer","format":"int64","minimum":-9223372036854775808i64,"maximum":9223372036854775807i64},"answer":{"$ref":"#/components/schemas/ServerHumanAnswer"}}}),
        ),
        (
            "ServerHumanRequest",
            json!({"type":"object","required":["id","channelId","threadId","kind","question","options","eligible","expiresAt","revision","state","delivery","sourceKind","sourceId","sourceRevision","sourceHash"],"properties":{"id":{"type":"string"},"channelId":{"type":"string"},"threadId":{"type":"string"},"kind":{"enum":["approval","clarification","choice"]},"question":{"type":"string"},"options":{"type":"array","items":{"$ref":"#/components/schemas/ServerHumanOption"}},"eligible":{"enum":["members","reviewers"]},"expiresAt":{"type":["integer","null"],"format":"int64"},"revision":{"type":"integer","format":"int64"},"state":{"enum":["pending","answered","expired"]},"delivery":{"enum":[null,"pending","acknowledged"]},"sourceKind":{"type":"string"},"sourceId":{"type":"string"},"sourceRevision":{"type":"string"},"sourceHash":{"type":"string"}}}),
        ),
        (
            "ServerHumanDecision",
            json!({"type":"object","required":["id","requestId","revision","answer","delivery","decidedAt"],"properties":{"id":{"type":"string"},"requestId":{"type":"string"},"revision":{"type":"integer","format":"int64"},"answer":{"allOf":[{"$ref":"#/components/schemas/ServerHumanAnswer"},{"required":["optionId","text"]}]},"delivery":{"enum":["pending","acknowledged"]},"decidedAt":{"type":"integer","format":"int64","description":"Unix seconds."}}}),
        ),
        (
            "ServerHumanError",
            json!({"type":"object","required":["error"],"properties":{"error":{"type":"object","required":["code"],"properties":{"code":{"enum":["unauthorized","invalidRequest","forbidden","notFound","conflict","unavailable"]}}}}}),
        ),
    ] {
        schemas.insert(name.into(), schema);
    }
    let base = "/api/v1/tenants/{tenantId}/channels/{channelId}";
    for (suffix, method, id, request, response) in [
        (
            "/threads/{threadId}/human-requests",
            "post",
            "createServerHumanRequest",
            Some("ServerHumanCreate"),
            "request",
        ),
        (
            "/human-requests",
            "get",
            "listServerHumanRequests",
            None,
            "requests",
        ),
        (
            "/human-requests/{requestId}/decisions",
            "post",
            "decideServerHumanRequest",
            Some("ServerHumanDecide"),
            "decision",
        ),
    ] {
        let schema = if response == "requests" {
            json!({"type":"object","required":["requests"],"properties":{"requests":{"type":"array","items":{"$ref":"#/components/schemas/ServerHumanRequest"}}}})
        } else {
            let model = if response == "request" {
                "ServerHumanRequest"
            } else {
                "ServerHumanDecision"
            };
            json!({"type":"object","required":[response],"properties":{(response):{"$ref":format!("#/components/schemas/{model}")}}})
        };
        let mut op = json!({"operationId":id,"x-pharos-role":"server","x-pharos-schema-status":"incomplete","security":[{"ServerSessionCookie":[]},{"ServerSecureSessionCookie":[]},{"ServerUserBearer":[]}],"description":"A verified human cookie or user bearer session is required; mixed credentials, Agent and Node bearer credentials are rejected. Current tenant and Channel membership required. Decisions require an eligible user and current request revision. Pending delivery means the source has not acknowledged the decision.","responses":{"200":{"description":"Success","content":{"application/json":{"schema":schema}}}}});
        let codes: &[&str] = if method == "post" {
            &["400", "401", "403", "404", "409", "503"]
        } else {
            &["400", "401", "403", "404", "503"]
        };
        for &code in codes {
            let value = match code {
                "400" => "invalidRequest",
                "401" => "unauthorized",
                "403" => "forbidden",
                "404" => "notFound",
                "409" => "conflict",
                _ => "unavailable",
            };
            op["responses"][code] = json!({"description":"Request rejected","content":{"application/json":{"schema":{"allOf":[{"$ref":"#/components/schemas/ServerHumanError"},{"properties":{"error":{"properties":{"code":{"const":value}}}}}]}}}});
        }
        op["responses"]["400"]["content"]["text/plain"] = json!({"schema":{"type":"string"}});
        for (code, r) in op["responses"].as_object_mut().unwrap() {
            r["headers"] = json!({"Cache-Control":{"required":code!="400","schema":{"const":"no-store"},"description":"Handler responses use no-store; framework rejection may omit it."}});
        }
        if let Some(request) = request {
            op["parameters"] = json!([{"name":"Origin","in":"header","required":true,"schema":{"type":"string"},"description":"Exactly one trusted Origin."},{"name":"Idempotency-Key","in":"header","required":true,"schema":{"type":"string","minLength":1},"description":"Exactly one nonblank value, at most 256 UTF-8 bytes; same actor/key/payload replays, changed payload conflicts."}]);
            op["requestBody"] = json!({"required":true,"description":"application/json; maximum body 16384 bytes.","content":{"application/json":{"schema":{"$ref":format!("#/components/schemas/{request}")}}}});
        } else {
            op["parameters"] = json!([{"name":"threadId","in":"query","schema":{"type":"string"},"description":"Optional Thread filter; unknown query keys are rejected."}]);
        }
        doc["paths"][format!("{base}{suffix}")][method] = op;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn human_requests_accept_only_human_sessions_and_are_strict() {
        let mut doc = json!({"components":{"schemas":{}},"paths":{}});
        install(&mut doc);
        for (path, method) in [
            ("/api/v1/tenants/{tenantId}/channels/{channelId}/threads/{threadId}/human-requests", "post"),
            ("/api/v1/tenants/{tenantId}/channels/{channelId}/human-requests", "get"),
            ("/api/v1/tenants/{tenantId}/channels/{channelId}/human-requests/{requestId}/decisions", "post"),
        ] {
            assert_eq!(doc["paths"][path][method]["security"], json!([{"ServerSessionCookie":[]},{"ServerSecureSessionCookie":[]},{"ServerUserBearer":[]}]));
        }
        assert_eq!(
            doc["components"]["schemas"]["ServerHumanCreate"]["additionalProperties"],
            false
        );
        assert_eq!(
            doc["paths"]["/api/v1/tenants/{tenantId}/channels/{channelId}/human-requests"]["get"]
                ["security"],
            json!([{"ServerSessionCookie":[]},{"ServerSecureSessionCookie":[]},{"ServerUserBearer":[]}])
        );
    }
}
