//! Opt-in Server Native Human transit and ephemeral read relay.
use serde_json::{Value, json};
pub(super) fn install(doc: &mut Value) {
    let s = doc["components"]["schemas"].as_object_mut().unwrap();
    let text = json!({"type":"string","minLength":1,"description":"At most 512 UTF-8 bytes."});
    let number = json!({"type":"integer","format":"int64","minimum":-9223372036854775808i64,"maximum":9223372036854775807i64});
    let mut scope = json!({"type":"object","required":["channelId","nodeId","sessionRef","grantId","grantRevision","kind","interactionId","revision","fingerprint"],"properties":{}});
    for name in [
        "channelId",
        "nodeId",
        "sessionRef",
        "grantId",
        "interactionId",
        "fingerprint",
    ] {
        scope["properties"][name] = text.clone();
    }
    for name in ["grantRevision", "revision"] {
        scope["properties"][name] = number.clone();
    }
    scope["properties"]["grantRevision"]["minimum"] = json!(1);
    scope["properties"]["revision"]["minimum"] = json!(1);
    scope["properties"]["kind"] = json!({"enum":["approval","question"]});
    s.insert("ServerNativeReadScope".into(), scope.clone());
    let mut answer = scope.clone();
    answer["required"].as_array_mut().unwrap().extend([
        json!("operationId"),
        json!("expiresAt"),
        json!("answer"),
        json!("readRequestId"),
    ]);
    answer["properties"]["operationId"] = text.clone();
    answer["properties"]["readRequestId"] = text.clone();
    answer["properties"]["expiresAt"] = number.clone();
    let item = json!({"type":"object","additionalProperties":false,"required":["questionId"],"properties":{"questionId":{"type":"string","minLength":1},"selected":{"type":"array","maxItems":64,"items":{"type":"string"}},"text":{"type":"string"}}});
    answer["properties"]["transitMode"] =
        json!({"enum":["serverDurable","ephemeral"],"default":"serverDurable"});
    answer["allOf"] = json!([{"oneOf":[
      {"properties":{"kind":{"const":"approval"},"transitMode":{"const":"serverDurable"},"answer":{"type":"object","additionalProperties":false,"required":["decision"],"properties":{"decision":{"enum":["allowedOnce","allowedSession","allowedAlways","rejected","cancelled","skipped"]},"questionnaireAnswers":{"type":"array","maxItems":64,"items":item}}}}},
      {"properties":{"kind":{"const":"question"},"transitMode":{"const":"serverDurable"},"answer":{"type":"object","additionalProperties":false,"required":["outcome","answers"],"properties":{"outcome":{"enum":["answered","skipped","cancelled","timedOut"]},"answers":{"type":"array","maxItems":64,"items":item}}}}},
      {"required":["transitMode"],"properties":{"kind":{"const":"approval"},"transitMode":{"const":"ephemeral"},"answer":{"type":"object","additionalProperties":false,"required":["decision","questionnaireAnswers"],"properties":{"decision":{"enum":["allowedOnce","allowedSession","allowedAlways","rejected","cancelled","skipped"]},"questionnaireAnswers":{"type":"array","maxItems":64,"items":item}}}}},
      {"required":["transitMode"],"properties":{"kind":{"const":"question"},"transitMode":{"const":"ephemeral"},"answer":{"type":"object","additionalProperties":false,"required":["outcome","answers"],"properties":{"outcome":{"const":"answered"},"answers":{"type":"array","maxItems":64,"items":item}}}}}
    ]}]);
    answer["description"] = json!(
        "Requires an unexpired read permit for the exact card and current human/Channel/Node. Missing transitMode defaults to serverDurable, requiring the durable grant. Durable structured approval answers require an exact current nonsecret card; secret or unknown secrecy cannot use durable transit. This schema describes wire shape and cannot establish card-specific authorization. Current Node owner projections provide explicit secrecy metadata; older Nodes without it require coordinated upgrade and remain unsupported for durable answers. Ephemeral mode requires the explicit ephemeral grant, current secret question card and exact question schema; payload exists only in bounded process memory and is not durable. A missing, swept or lost in-memory permit returns 503 and does not establish permanent revocation; re-read the current card to obtain a new permit. Do not automatically retry a potentially side-effecting answer after 503. Different scope and secret-card denial return 403. Unknown top-level fields are ignored by the handler."
    );
    s.insert("ServerNativeAnswer".into(), answer);
    let mut grant = json!({"type":"object","required":["allowedOperations","revision","channelId","sessionRef","expiresAt","enabled"],"properties":{"allowedOperations":{"type":"array","items":{"enum":["hitl.read","hitl.answer","hitl.server_durable_transit","hitl.server_ephemeral_transit"]}},"enabled":{"type":"boolean"}}});
    for name in ["channelId", "sessionRef"] {
        grant["properties"][name] = text.clone();
    }
    for name in ["revision", "expiresAt"] {
        grant["properties"][name] = number.clone();
    }
    s.insert("ServerNativeGrant".into(), grant);
    let mut card = scope.clone();
    card["required"]
        .as_array_mut()
        .unwrap()
        .retain(|v| v != &json!("nodeId"));
    card["required"]
        .as_array_mut()
        .unwrap()
        .retain(|v| v != &json!("grantId"));
    card["required"]
        .as_array_mut()
        .unwrap()
        .push(json!("grantId"));
    s.insert("ServerNativeCardProjection".into(), card);
    let tool_context = json!({"type":"object","additionalProperties":false,"required":["type","toolName","params"],"properties":{"type":{"const":"toolPermission"},"toolName":{"type":"string","minLength":1},"params":{},"explanation":{}}});
    let approval_context = json!({"type":"object","additionalProperties":false,"required":["type","intent","questions"],"properties":{"type":{"const":"structuredQuestionnaire"},"intent":{"type":"string"},"questions":{"type":"array","minItems":1,"maxItems":64,"items":{"type":"object","required":["id","question","options"],"properties":{"id":{"type":"string","minLength":1},"question":{"type":"string","minLength":1},"options":{"type":"array"},"isSecret":{"type":"boolean"},"secret":{"type":"boolean"}}}}}});
    let mut question_context = json!({"type":"object","additionalProperties":false,"required":["type","intent","questions","isBlocking"],"properties":{"type":{"const":"question"},"title":{},"intent":{"type":"string"},"isBlocking":{"type":"boolean"},"questions":{"type":"array","minItems":1,"maxItems":64,"items":{"type":"object","required":["id","prompt","options"],"properties":{"id":{"type":"string","minLength":1},"prompt":{"type":"string","minLength":1},"options":{"type":"array"},"secret":{"type":"boolean"},"isSecret":{"type":"boolean"}}}}}});
    // Native question options are sanitized to these fields. Description is
    // intentionally unconstrained because the sanitizer does not type it.
    question_context["properties"]["questions"]["items"]["properties"]["options"]["items"] =
        json!({"type":"object","additionalProperties":false,"required":["id","label"],"properties":{"id":{"type":"string"},"label":{"type":"string"},"description":{}}});
    let read_card = json!({"type":"object","additionalProperties":false,"required":["kind","interactionId","revision","fingerprint","context"],"properties":{"kind":{"enum":["approval","question"]},"interactionId":{"type":"string"},"revision":{"type":"integer"},"fingerprint":{"type":"string"},"state":{},"deliveryState":{},"withdrawn":{},"expiresAt":{},"availableChoices":{},"context":{"oneOf":[tool_context,approval_context,question_context]}},"allOf":[{"if":{"properties":{"kind":{"const":"question"}}},"then":{"properties":{"context":{"properties":{"type":{"const":"question"}}}}}},{"if":{"properties":{"kind":{"const":"approval"}}},"then":{"properties":{"context":{"properties":{"type":{"enum":["toolPermission","structuredQuestionnaire"]}}}}}}]});
    s.insert("ServerNativeReadCard".into(), read_card);
    s.insert("ServerNativeError".into(),json!({"type":"object","required":["error"],"properties":{"error":{"const":"unavailable"}}}));
    let base = "/api/v1/tenants/{tenantId}";
    let routes = [
        (
            "/human-board/native/read",
            "post",
            "requestNativeHumanRead",
            false,
            "readScope",
            "readId",
        ),
        (
            "/human-board/native/read/{requestId}",
            "get",
            "takeNativeHumanRead",
            false,
            "none",
            "readResult",
        ),
        (
            "/nodes/me/hitl/read/claim",
            "post",
            "claimNativeHumanRead",
            true,
            "none",
            "readClaim",
        ),
        (
            "/nodes/me/hitl/read/{requestId}/response",
            "post",
            "completeNativeHumanRead",
            true,
            "readComplete",
            "ok",
        ),
        (
            "/nodes/me/hitl-grants/{grantId}",
            "put",
            "publishNativeHumanGrant",
            true,
            "grant",
            "ok",
        ),
        (
            "/nodes/me/hitl-cards",
            "post",
            "publishNativeHumanCard",
            true,
            "card",
            "ok",
        ),
        (
            "/human-board/native",
            "get",
            "listNativeHumanCards",
            false,
            "none",
            "cards",
        ),
        (
            "/human-board/native/answers/{operationId}",
            "get",
            "getNativeHumanAnswerStatus",
            false,
            "none",
            "humanStatus",
        ),
        (
            "/human-board/native/answers",
            "post",
            "enqueueNativeHumanAnswer",
            false,
            "answer",
            "queued",
        ),
        (
            "/nodes/me/hitl/claim",
            "post",
            "claimNativeHumanAnswer",
            true,
            "none",
            "commandClaim",
        ),
        (
            "/nodes/me/hitl/{operationId}/{action}",
            "post",
            "updateNativeHumanAnswer",
            true,
            "command",
            "commandStatus",
        ),
    ];
    for (suffix, method, id, node, request, response) in routes {
        let sec = if node {
            json!([{"NodeCredential":[]}])
        } else {
            json!([{"ServerSessionCookie":[]},{"ServerSecureSessionCookie":[]}])
        };
        let data = match response {
            "ok" => json!({"type":"object","required":["ok"],"properties":{"ok":{"const":true}}}),
            "readId" => {
                json!({"type":"object","required":["requestId"],"properties":{"requestId":{"type":"string"}}})
            }
            "readResult" => {
                json!({"oneOf":[{"type":"object","required":["state"],"properties":{"state":{"const":"pending"}}},{"type":"object","required":["state","card"],"properties":{"state":{"const":"ready"},"card":{"$ref":"#/components/schemas/ServerNativeReadCard","description":"Sanitized owner card, returned once. Secret content stays in the short-lived in-memory relay."}}}]})
            }
            "readClaim" => {
                json!({"type":"object","required":["request"],"properties":{"request":{"oneOf":[{"type":"null"},{"type":"object","required":["requestId","tenantId","channelId","nodeId","sessionRef","grantId","grantRevision","humanId","humanMembership","kind","interactionId","revision","fingerprint","epoch","expiresAt"],"properties":{"requestId":{"type":"string"},"tenantId":{"type":"string"},"channelId":{"type":"string"},"nodeId":{"type":"string"},"sessionRef":{"type":"string"},"grantId":{"type":"string"},"grantRevision":{"type":"integer"},"humanId":{"type":"string"},"humanMembership":{"type":"string"},"kind":{"enum":["approval","question"]},"interactionId":{"type":"string"},"revision":{"type":"integer"},"fingerprint":{"type":"string"},"epoch":{"type":"integer"},"expiresAt":{"type":"integer"}}}]}}})
            }
            "cards" => {
                json!({"type":"object","required":["items","partial"],"properties":{"items":{"type":"array","items":{"type":"object","required":["channelId","nodeId","sessionRef","grantId","grantRevision","kind","interactionId","revision","fingerprint","observedAt","quality"],"properties":{"channelId":{"type":"string"},"nodeId":{"type":"string"},"sessionRef":{"type":"string"},"grantId":{"type":"string"},"grantRevision":{"type":"integer"},"kind":{"type":"string"},"interactionId":{"type":"string"},"revision":{"type":"integer"},"fingerprint":{"type":"string"},"observedAt":{"type":"integer"},"quality":{"enum":["recent","stale"]}}}},"partial":{"const":true}}})
            }
            "humanStatus" => {
                json!({"type":"object","required":["operationId","state"],"properties":{"operationId":{"type":"string"},"state":{"enum":["queued","leased","started","acknowledged","sentUnconfirmed","withdrawn","rejected","unknown","denied","expired","not_sent"]}}})
            }
            "queued" => {
                json!({"type":"object","required":["operationId","state"],"properties":{"operationId":{"type":"string"},"state":{"const":"queued"}}})
            }
            "commandStatus" => {
                json!({"type":"object","required":["state","leaseEpoch"],"properties":{"state":{"type":"string"},"leaseEpoch":{"type":"integer"}}})
            }
            _ => {
                json!({"type":"object","required":["command"],"properties":{"command":{"oneOf":[{"type":"null"},{"type":"object","required":["tenantId","channelId","nodeId","sessionRef","grantId","grantRevision","humanId","humanMembership","kind","interactionId","revision","fingerprint","operationId","expiresAt","transitMode","answer","leaseEpoch","leaseExpiresAt"],"properties":{"tenantId":{"type":"string"},"channelId":{"type":"string"},"nodeId":{"type":"string"},"sessionRef":{"type":"string"},"grantId":{"type":"string"},"grantRevision":{"type":"integer"},"humanId":{"type":"string"},"humanMembership":{"type":"string"},"kind":{"enum":["approval","question"]},"interactionId":{"type":"string"},"revision":{"type":"integer"},"fingerprint":{"type":"string"},"operationId":{"type":"string"},"expiresAt":{"type":"integer"},"transitMode":{"enum":["serverDurable","ephemeral"]},"answer":{"type":"object"},"leaseEpoch":{"type":"integer"},"leaseExpiresAt":{"type":"integer"}}}]}}})
            }
        };
        let mut op = json!({"operationId":id,"x-pharos-role":"server","x-pharos-schema-status":"incomplete","security":sec,"description":"Opt-in native Human service; current membership, Channel, Node binding and local grants are rechecked. Node routes require the bound Node bearer and reject Cookie. Human routes require one User cookie and reject Authorization; mutations require one trusted Origin. The read relay is short-lived in memory; a ready card is returned once. An answer requires its exact retrieved read permit and an explicit grant for the chosen transit mode; secret questions cannot use durable transit.","responses":{"200":{"description":"Success","content":{"application/json":{"schema":data}}}}});
        for status in ["400", "401", "403", "503"] {
            op["responses"][status] = json!({"description":"All handler errors use the same unavailable envelope; HTTP status distinguishes invalid input, unauthenticated, denied and unavailable.","content":{"application/json":{"schema":{"$ref":"#/components/schemas/ServerNativeError"}}}});
        }
        if [
            "publishNativeHumanGrant",
            "publishNativeHumanCard",
            "enqueueNativeHumanAnswer",
            "updateNativeHumanAnswer",
            "completeNativeHumanRead",
        ]
        .contains(&id)
        {
            op["responses"]["409"] = json!({"description":"Conflicting revision, lease, or relay state","content":{"application/json":{"schema":{"$ref":"#/components/schemas/ServerNativeError"}}}});
        }
        if ["getNativeHumanAnswerStatus", "updateNativeHumanAnswer"].contains(&id) {
            op["responses"]["404"] = json!({"description":"Unknown operation or action","content":{"application/json":{"schema":{"$ref":"#/components/schemas/ServerNativeError"}}}});
        }
        op["responses"]["400"]["content"]["text/plain"] =
            json!({"schema":{"type":"string","description":"Framework path/query rejection."}});
        for (status, r) in op["responses"].as_object_mut().unwrap() {
            r["headers"] =
                json!({"Cache-Control":{"required":status!="400","schema":{"const":"no-store"}}});
        }
        if !node && method == "post" {
            op["parameters"] =
                json!([{"name":"Origin","in":"header","required":true,"schema":{"type":"string"}}]);
        }
        if ["listNativeHumanCards", "getNativeHumanAnswerStatus"].contains(&id) {
            op["parameters"] = json!([{"name":"channelId","in":"query","required":true,"schema":{"type":"string"}}]);
        }
        if id == "updateNativeHumanAnswer" {
            op["parameters"] = json!([{"name":"action","in":"path","required":true,"schema":{"enum":["start","receipt","status"]}}]);
        }
        let req = match request {
            "readScope" => Some(json!({"$ref":"#/components/schemas/ServerNativeReadScope"})),
            "answer" => Some(json!({"$ref":"#/components/schemas/ServerNativeAnswer"})),
            "grant" => Some(json!({"$ref":"#/components/schemas/ServerNativeGrant"})),
            "card" => Some(json!({"$ref":"#/components/schemas/ServerNativeCardProjection"})),
            "command" => Some(
                json!({"type":"object","required":["leaseEpoch"],"properties":{"leaseEpoch":{"type":"integer"},"status":{"enum":["acknowledged","sentUnconfirmed","withdrawn","rejected","unknown"]}},"description":"status is required for receipt action."}),
            ),
            "readComplete" => Some(
                json!({"type":"object","required":["epoch","card"],"properties":{"epoch":{"type":"integer"},"card":{"type":"object","description":"Owner card matching the exact requested interaction, revision and fingerprint; sanitized before relay."}}}),
            ),
            _ => None,
        };
        if let Some(req) = req {
            op["requestBody"] = json!({"required":true,"description":"application/json; at most 32768 bytes. Unknown top-level fields are ignored.","content":{"application/json":{"schema":req}}});
        }
        doc["paths"][format!("{base}{suffix}")][method] = op;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Focused structural probe for the four oneOf branches. Full Draft 2020-12
    // validation against actual wire records remains an independent gate.
    fn matching_approval_branches(schema: &Value, mode: Option<&str>, answer: &Value) -> usize {
        let branches = schema["allOf"][0]["oneOf"].as_array().unwrap();
        branches.iter().filter(|branch| {
            let props = &branch["properties"];
            if props["kind"]["const"] != "approval" { return false; }
            let needs_mode = branch["required"].as_array().is_some_and(|v| v.iter().any(|x| x == "transitMode"));
            if needs_mode && mode.is_none() { return false; }
            if mode.is_some_and(|m| props["transitMode"]["const"] != m) { return false; }
            let shape = &props["answer"];
            let Some(object) = answer.as_object() else { return false; };
            let allowed = shape["properties"].as_object().unwrap();
            if shape["additionalProperties"] == false && object.keys().any(|key| !allowed.contains_key(key)) { return false; }
            if shape["required"].as_array().unwrap().iter().any(|key| !object.contains_key(key.as_str().unwrap())) { return false; }
            if !shape["properties"]["decision"]["enum"].as_array().unwrap().iter().any(|d| Some(d) == object.get("decision")) { return false; }
            if let Some(items) = object.get("questionnaireAnswers") {
                let Some(items) = items.as_array() else { return false; };
                if items.len() > 64 || items.iter().any(|item| {
                    let Some(item) = item.as_object() else { return true; };
                    item.keys().any(|key| !["questionId", "selected", "text"].contains(&key.as_str()))
                        || !item.get("questionId").and_then(Value::as_str).is_some_and(|v| !v.is_empty())
                        || item.get("text").is_some_and(|v| !v.is_string())
                        || item.get("selected").is_some_and(|v| !v.as_array().is_some_and(|v| v.len() <= 64 && v.iter().all(Value::is_string)))
                }) { return false; }
            }
            true
        }).count()
    }

    #[test]
    fn durable_and_ephemeral_approval_shapes_are_unambiguous() {
        let doc = crate::openapi::server_openapi_json();
        let schema = &doc["components"]["schemas"]["ServerNativeAnswer"];
        assert_eq!(schema["properties"]["transitMode"]["default"], "serverDurable");
        for mode in [None, Some("serverDurable")] {
            for answer in [json!({"decision":"rejected"}), json!({"decision":"skipped","questionnaireAnswers":[]}), json!({"decision":"allowedOnce","questionnaireAnswers":[{"questionId":"q","selected":["Yes"]}]})] {
                assert_eq!(matching_approval_branches(schema, mode, &answer), 1);
            }
            for answer in [json!({"decision":"invented"}), json!({"decision":"rejected","questionnaireAnswers":[{"questionId":"q","secret":true}]}), json!({"decision":"rejected","questionnaireAnswers":"bad"}), json!({"decision":"rejected","notes":"bad"})] {
                assert_eq!(matching_approval_branches(schema, mode, &answer), 0);
            }
        }
        assert_eq!(matching_approval_branches(schema, Some("ephemeral"), &json!({"decision":"allowedOnce","questionnaireAnswers":[]})), 1);
        assert_eq!(matching_approval_branches(schema, Some("ephemeral"), &json!({"decision":"rejected"})), 0);
        assert_eq!(matching_approval_branches(schema, Some("unknown"), &json!({"decision":"rejected"})), 0);
    }

    #[test]
    fn optional_read_card_secrecy_fields_have_boolean_type() {
        let doc = crate::openapi::server_openapi_json();
        let contexts = doc["components"]["schemas"]["ServerNativeReadCard"]["properties"]["context"]["oneOf"].as_array().unwrap();
        for index in [1, 2] {
            let item = &contexts[index]["properties"]["questions"]["items"];
            for flag in ["isSecret", "secret"] {
                assert_eq!(item["properties"][flag]["type"], "boolean");
                assert!(!item["required"].as_array().unwrap().iter().any(|v| v == flag));
            }
        }
    }
}
