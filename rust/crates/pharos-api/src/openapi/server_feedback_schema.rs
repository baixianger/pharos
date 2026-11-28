//! Configured Feedback HTTP surface; pending new classification HTTP acceptance.
use serde_json::{Value, json};
pub(super) fn install(doc: &mut Value) {
    let schemas = doc["components"]["schemas"].as_object_mut().unwrap();
    schemas.insert("ServerFeedbackSubmit".into(),json!({"type":"object","additionalProperties":false,"required":["securityClass","title","body","configRevision"],"properties":{"securityClass":{"enum":["public_feedback","private_security"]},"title":{"type":"string"},"body":{"type":"string"},"configRevision":{"type":"string"},"sourceThreadId":{"type":["string","null"]},"reviewThreadId":{"type":["string","null"]},"returnToThread":{"type":"boolean","default":false}}}));
    schemas.insert("ServerFeedbackReceipt".into(),json!({"type":"object","required":["receipt","status","issue","sourceThreadId"],"properties":{"receipt":{"type":"string"},"status":{"enum":["accepted","external_start","published","uncertain","rejected"]},"issue":{"oneOf":[{"type":"null"},{"type":"object","required":["number","url"],"properties":{"number":{"type":"integer","minimum":0},"url":{"type":"string"}}}]},"sourceThreadId":{"type":["string","null"]}}}));
    schemas.insert("ServerFeedbackConfig".into(),json!({"type":"object","required":["configured"],"properties":{"configured":{"oneOf":[{"type":"null"},{"type":"object","required":["repository","revision","reviewRequired"],"properties":{"repository":{"type":"string"},"revision":{"type":"string"},"reviewRequired":{"type":"boolean"}}}]}}}));
    schemas.insert("ServerFeedbackReview".into(),json!({"type":"object","required":["securityClass","title","body","repository","returnToThread","sourceThreadId","reviewThreadId","payloadHash","sourceRevision"],"properties":{"securityClass":{"enum":["public_feedback","private_security"]},"title":{"type":"string"},"body":{"type":"string"},"repository":{"type":"string"},"returnToThread":{"type":"boolean"},"sourceThreadId":{"type":["string","null"]},"reviewThreadId":{"type":["string","null"]},"payloadHash":{"type":"string","pattern":"^[0-9a-f]{64}$"},"sourceRevision":{"type":"string"}}}));
    schemas.insert("ServerFeedbackConfirm".into(),json!({"type":"object","additionalProperties":false,"required":["payloadHash","sourceRevision"],"properties":{"payloadHash":{"type":"string"},"sourceRevision":{"type":"string"}}}));
    let base = "/api/v1/tenants/{tenantId}/channels/{channelId}";
    let routes = [
        (
            "/agent-feedback",
            "post",
            "submitAgentFeedback",
            "receipt",
            true,
            true,
        ),
        (
            "/agent-feedback/requests/{key}",
            "get",
            "getAgentFeedbackRequest",
            "receipt",
            true,
            false,
        ),
        (
            "/agent-feedback/config",
            "get",
            "getAgentFeedbackConfig",
            "config",
            true,
            false,
        ),
        (
            "/feedback",
            "post",
            "submitHumanFeedback",
            "receipt",
            false,
            true,
        ),
        (
            "/feedback/config",
            "get",
            "getHumanFeedbackConfig",
            "config",
            false,
            false,
        ),
        (
            "/feedback/{receipt}/reviews/{request}",
            "get",
            "getFeedbackReview",
            "review",
            false,
            false,
        ),
        (
            "/feedback/{receipt}/reviews/{request}/view",
            "post",
            "confirmFeedbackReviewView",
            "ok",
            false,
            false,
        ),
        (
            "/feedback/{receipt}",
            "get",
            "getHumanFeedbackReceipt",
            "receipt",
            false,
            false,
        ),
        (
            "/feedback/requests/{key}",
            "get",
            "getHumanFeedbackRequest",
            "receipt",
            false,
            false,
        ),
    ];
    for (suffix, method, id, model, agent, submit) in routes {
        let success = if submit { "202" } else { "200" };
        let schema = match model {
            "receipt" => json!({"$ref":"#/components/schemas/ServerFeedbackReceipt"}),
            "config" => json!({"$ref":"#/components/schemas/ServerFeedbackConfig"}),
            "review" => json!({"$ref":"#/components/schemas/ServerFeedbackReview"}),
            _ => json!({"type":"object","required":["ok"],"properties":{"ok":{"const":true}}}),
        };
        let security = if agent {
            json!([{"ServerAgentBearer":[]}])
        } else {
            json!([{"ServerSessionCookie":[]},{"ServerSecureSessionCookie":[]}])
        };
        let mut op = json!({"operationId":id,"x-pharos-role":"server","x-pharos-schema-status":"incomplete","security":security,"description":"Requires the configured worker and feedback binding, current tenant and Channel authority. User routes use cookie sessions; Agent routes require a registered Agent with feedback.submit and no Cookie. Private security submissions are not automatically published; release requires a dedicated review bound to the viewed payload and source revision.","responses":{(success):{"description":"Accepted or retrieved","content":{"application/json":{"schema":schema}}}}});
        for (status, codes) in [
            ("400", json!(["invalidRequest"])),
            ("401", json!(["unauthorized"])),
            ("403", json!(["forbidden", "unauthorized"])),
            ("404", json!(["notFound"])),
            (
                "409",
                json!(["conflict", "configurationChanged", "expired"]),
            ),
            ("503", json!(["unavailable", "unconfigured"])),
        ] {
            if status == "409"
                && !submit
                && id != "getFeedbackReview"
                && id != "confirmFeedbackReviewView"
            {
                continue;
            }
            let codes = if status == "503" && agent && submit {
                json!(["unavailable", "unconfigured", "unauthorized"])
            } else if status == "503" && agent {
                json!(["unavailable", "unauthorized"])
            } else if status == "503" && !submit {
                json!(["unavailable"])
            } else if status == "403" && !agent {
                json!(["forbidden"])
            } else if status == "409" && submit {
                json!(["conflict", "configurationChanged"])
            } else if status == "409" {
                json!(["conflict", "expired"])
            } else {
                codes
            };
            op["responses"][status] = json!({"description":"Request rejected; availability depends on the handler path.","content":{"application/json":{"schema":{"type":"object","required":["error"],"properties":{"error":{"type":"object","required":["code"],"properties":{"code":{"enum":codes}}}}}}}});
        }
        op["responses"]["400"]["content"]["text/plain"] =
            json!({"schema":{"type":"string","description":"Framework path rejection."}});
        for (status, response) in op["responses"].as_object_mut().unwrap() {
            response["headers"] =
                json!({"Cache-Control":{"required":status!="400","schema":{"const":"no-store"}}});
        }
        if submit {
            op["parameters"] = json!([{"name":"Idempotency-Key","in":"header","required":true,"schema":{"type":"string","minLength":1},"description":"Exactly one nonempty value, at most 128 UTF-8 bytes and no control characters."}]);
            if !agent {
                op["parameters"].as_array_mut().unwrap().push(json!({"name":"Origin","in":"header","required":true,"schema":{"type":"string"},"description":"Exactly one trusted Origin."}));
            }
            op["requestBody"] = json!({"required":true,"description":"application/json, maximum 128 KiB.","content":{"application/json":{"schema":{"$ref":"#/components/schemas/ServerFeedbackSubmit"}}}});
        }
        if id == "confirmFeedbackReviewView" {
            op["parameters"] =
                json!([{"name":"Origin","in":"header","required":true,"schema":{"type":"string"}}]);
            op["requestBody"] = json!({"required":true,"description":"application/json, maximum 1024 bytes.","content":{"application/json":{"schema":{"$ref":"#/components/schemas/ServerFeedbackConfirm"}}}});
        }
        doc["paths"][format!("{base}{suffix}")][method] = op;
    }
}
