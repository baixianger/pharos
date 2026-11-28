//! Private feedback release review; source draft, pending source-bound HTTP acceptance.
//! Install after server_feedback_schema and server_human_request_schema.
use serde_json::{Value, json};
pub(super) fn install(doc: &mut Value) {
    let schemas = doc["components"]["schemas"].as_object_mut().unwrap();
    schemas.insert("ServerSecurityReleaseRequest".into(),json!({"type":"object","additionalProperties":false,"required":["reviewThreadId"],"properties":{"reviewThreadId":{"type":"string"},"previousRequestId":{"type":["string","null"]}}}));
    schemas.insert("ServerSecurityReleaseDecision".into(),json!({"type":"object","additionalProperties":false,"required":["revision","answer","payloadHash","sourceRevision"],"properties":{"revision":{"type":"integer","format":"int64","minimum":-9223372036854775808i64,"maximum":9223372036854775807i64},"answer":{"type":"object","additionalProperties":false,"required":["optionId"],"properties":{"optionId":{"enum":["publish","keep_private"]},"text":{"type":"null"}}},"payloadHash":{"type":"string"},"sourceRevision":{"type":"string"}}}));
    let base = "/api/v1/tenants/{tenantId}/channels/{channelId}/feedback/{receiptId}";
    for (suffix, method, id, request, result, keyed) in [
        (
            "/security-releases",
            "post",
            "requestFeedbackSecurityRelease",
            "ServerSecurityReleaseRequest",
            "attempt",
            true,
        ),
        (
            "/security-reviews/{requestId}",
            "get",
            "getFeedbackSecurityReview",
            "",
            "review",
            false,
        ),
        (
            "/security-reviews/{requestId}/view",
            "post",
            "confirmFeedbackSecurityReviewView",
            "ServerFeedbackConfirm",
            "ok",
            false,
        ),
        (
            "/security-reviews/{requestId}/decision",
            "post",
            "decideFeedbackSecurityReview",
            "ServerSecurityReleaseDecision",
            "decision",
            true,
        ),
    ] {
        let schema = match result {
            "attempt" => {
                json!({"type":"object","required":["attemptId","requestId"],"properties":{"attemptId":{"type":"string"},"requestId":{"type":"string"}}})
            }
            "review" => {
                json!({"allOf":[{"$ref":"#/components/schemas/ServerFeedbackReview"},{"properties":{"securityClass":{"const":"private_security"}}}]})
            }
            "decision" => {
                json!({"type":"object","required":["decision"],"properties":{"decision":{"$ref":"#/components/schemas/ServerHumanDecision"}}})
            }
            _ => json!({"type":"object","required":["ok"],"properties":{"ok":{"const":true}}}),
        };
        let mut op = json!({"operationId":id,"x-pharos-role":"server","x-pharos-schema-status":"incomplete","security":[{"ServerSessionCookie":[]},{"ServerSecureSessionCookie":[]}],"description":"Configured Feedback binding; current human cookie session and current Channel owner or reviewer required. A release decision is bound to the exact private payload hash, source revision and viewed review. View confirmation must precede decision. Generic HumanRequest decisions do not authorize this release.","responses":{"200":{"description":"Successful review operation","content":{"application/json":{"schema":schema}}}}});
        for (status, codes) in [
            ("400", json!(["invalidRequest"])),
            ("401", json!(["unauthorized"])),
            (
                "403",
                if result == "decision" {
                    json!(["forbidden", "reviewRequired"])
                } else {
                    json!(["forbidden"])
                },
            ),
            ("404", json!(["notFound"])),
            ("409", json!(["conflict", "expired"])),
            ("503", json!(["unavailable"])),
        ] {
            let codes = if status == "409" && result == "attempt" {
                json!(["conflict"])
            } else {
                codes
            };
            op["responses"][status] = json!({"description":"Request rejected","content":{"application/json":{"schema":{"type":"object","required":["error"],"properties":{"error":{"type":"object","required":["code"],"properties":{"code":{"enum":codes}}}}}}}});
        }
        op["responses"]["400"]["content"]["text/plain"] = json!({"schema":{"type":"string","description":"Framework path extraction rejection."}});
        for (status, r) in op["responses"].as_object_mut().unwrap() {
            r["headers"] =
                json!({"Cache-Control":{"required":status!="400","schema":{"const":"no-store"}}});
        }
        if method == "post" {
            op["parameters"] =
                json!([{"name":"Origin","in":"header","required":true,"schema":{"type":"string"}}]);
            if keyed {
                op["parameters"].as_array_mut().unwrap().push(json!({"name":"Idempotency-Key","in":"header","required":true,"schema":{"type":"string","minLength":1},"description":"Exactly one nonempty value of at most 128 UTF-8 bytes, without control characters."}));
            }
            op["requestBody"] = json!({"required":true,"description":if result=="ok" {"application/json, maximum 1024 bytes"} else {"application/json, maximum 4096 bytes"},"content":{"application/json":{"schema":{"$ref":format!("#/components/schemas/{request}")}}}});
        }
        doc["paths"][format!("{base}{suffix}")][method] = op;
    }
}
