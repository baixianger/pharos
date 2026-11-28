//! Product-feedback evidence review surface; staged pending official integration.
use serde_json::{Value, json};
pub(super) fn install(doc: &mut Value) {
    let s = doc["components"]["schemas"].as_object_mut().unwrap();
    s.insert("ServerProductEvidenceIssue".into(),json!({"type":"object","additionalProperties":false,"required":["kind"],"properties":{"kind":{"enum":["release","verification"]}}}));
    s.insert("ServerProductEvidenceView".into(),json!({"type":"object","additionalProperties":false,"required":["sourceHash","sourceRevision"],"properties":{"sourceHash":{"type":"string"},"sourceRevision":{"type":"string"}}}));
    s.insert("ServerProductEvidenceDecide".into(),json!({"type":"object","additionalProperties":false,"required":["revision","answer","sourceHash","sourceRevision"],"properties":{"revision":{"type":"integer","format":"int64","minimum":-9223372036854775808i64,"maximum":9223372036854775807i64},"answer":{"type":"object","additionalProperties":false,"required":["optionId"],"properties":{"optionId":{"enum":["approve","reject"]},"text":{"type":"null"}}},"sourceHash":{"type":"string"},"sourceRevision":{"type":"string"}}}));
    s.insert("ServerProductEvidencePreview".into(),json!({"type":"object","required":["kind","releaseVersion","commitSha","taskRevision","taskResultDigest","releaseReference","artifactHash","sourceHash","sourceRevision","initiatorPrincipalId","initiatorMembershipId"],"properties":{"kind":{"enum":["release","verification"]},"releaseVersion":{"type":"string","minLength":1,"maxLength":128,"description":"At most 128 UTF-8 bytes."},"commitSha":{"type":"string","pattern":"^(?:[A-Fa-f0-9]{40}|[A-Fa-f0-9]{64})$","not":{"pattern":"[^A-Fa-f0-9]"}},"taskRevision":{"type":"integer","format":"int64","minimum":1,"maximum":9223372036854775807i64},"taskResultDigest":{"type":"string","minLength":64,"maxLength":64,"pattern":"^[0-9a-f]{64}$"},"releaseReference":{"type":["string","null"],"minLength":71,"maxLength":71,"pattern":"^sha256:[0-9a-f]{64}$"},"artifactHash":{"type":"string","minLength":71,"maxLength":71,"pattern":"^sha256:[0-9a-f]{64}$"},"sourceHash":{"type":"string","minLength":64,"maxLength":64,"pattern":"^[0-9a-f]{64}$"},"sourceRevision":{"type":"string","maxLength":19,"pattern":"^[1-9][0-9]*$","not":{"pattern":"[^0-9]"},"description":"Canonical decimal taskRevision, checked against the current task on every access."},"initiatorPrincipalId":{"type":"string"},"initiatorMembershipId":{"type":"string"}},"allOf":[{"if":{"properties":{"kind":{"const":"release"}}},"then":{"properties":{"releaseReference":{"type":"null"}}}},{"if":{"properties":{"kind":{"const":"verification"}}},"then":{"properties":{"releaseReference":{"type":"string"}}}}]}));
    let base = "/api/v1/tenants/{tenantId}/channels/{channelId}/threads/{threadId}/product-feedback/evidence-requests";
    for (suffix, method, id, request, shape, keyed) in [
        (
            "",
            "post",
            "issueProductFeedbackEvidence",
            "ServerProductEvidenceIssue",
            "issue",
            true,
        ),
        (
            "/{requestId}",
            "get",
            "previewProductFeedbackEvidence",
            "",
            "preview",
            false,
        ),
        (
            "/{requestId}/view",
            "post",
            "viewProductFeedbackEvidence",
            "ServerProductEvidenceView",
            "preview",
            false,
        ),
        (
            "/{requestId}/decision",
            "post",
            "decideProductFeedbackEvidence",
            "ServerProductEvidenceDecide",
            "decision",
            true,
        ),
    ] {
        let response = match shape {
            "issue" => {
                json!({"type":"object","required":["requestId","revision","state"],"properties":{"requestId":{"type":"string"},"revision":{"type":"integer"},"state":{"type":"string"}}})
            }
            "preview" => {
                json!({"type":"object","required":["evidence"],"properties":{"evidence":{"$ref":"#/components/schemas/ServerProductEvidencePreview"}}})
            }
            _ => {
                json!({"type":"object","required":["decision"],"properties":{"decision":{"$ref":"#/components/schemas/ServerHumanDecision"}}})
            }
        };
        let mut op = json!({"operationId":id,"x-pharos-role":"server","x-pharos-schema-status":"incomplete","security":[{"ServerSessionCookie":[]},{"ServerSecureSessionCookie":[]}],"description":"Separate product-feedback evidence flow. Current human and reviewer authority, exact source hash and revision, and view before decision are checked. The Host resolves the configured source binding; callers cannot supply paths or source authority. Generic HumanRequest decision is not this evidence decision.","responses":{"200":{"description":"Success","content":{"application/json":{"schema":response}}}}});
        if method == "post" {
            op["parameters"] = json!([{"name":"Origin","in":"header","required":true,"schema":{"type":"string"},"description":"Exactly one trusted Origin."}]);
            if keyed {
                op["parameters"].as_array_mut().unwrap().push(json!({"name":"Idempotency-Key","in":"header","required":true,"schema":{"type":"string"},"description":if shape=="issue" {"Exactly one value; issue rejects blank, control characters, or more than 200 UTF-8 bytes."} else {"Exactly one value; decision rejects blank or more than 256 UTF-8 bytes."}}));
            }
            op["requestBody"] = json!({"required":true,"description":"application/json, maximum 16384 bytes.","content":{"application/json":{"schema":{"$ref":format!("#/components/schemas/{request}")}}}});
        }
        for (status, code) in [
            ("400", "invalidRequest"),
            ("401", "unauthorized"),
            ("403", "forbidden"),
            ("404", "notFound"),
            ("409", "conflict"),
            ("503", "unavailable"),
        ] {
            op["responses"][status] = json!({"description":"Request rejected","content":{"application/json":{"schema":{"type":"object","required":["error"],"properties":{"error":{"type":"object","required":["code"],"properties":{"code":{"const":code}}}}}}}});
        }
        op["responses"]["400"]["content"]["text/plain"] = json!({"schema":{"type":"string","description":"Framework path extraction rejection."}});
        for (status, r) in op["responses"].as_object_mut().unwrap() {
            r["headers"] = json!({"Cache-Control":{"required":status!="400","schema":{"const":"no-store"},"description":"Handler replies use no-store; framework 400 may omit it."}});
        }
        doc["paths"][format!("{base}{suffix}")][method] = op;
    }
}
