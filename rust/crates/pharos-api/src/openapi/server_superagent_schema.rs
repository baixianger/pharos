//! Server SuperAgent information desk contract; pending mounted HTTP acceptance.
use serde_json::{Value, json};

pub(super) fn install(doc: &mut Value) {
    let schemas = doc["components"]["schemas"].as_object_mut().unwrap();
    for (name, schema) in [
        (
            "ServerSuperAgentContextSettings",
            json!({"type":"object","additionalProperties":false,"required":["contextCompressionPercent"],"properties":{"contextCompressionPercent":{"type":"integer","minimum":1,"maximum":100,"default":85,"description":"Automatic compaction trigger as a percentage of the current model context window. Per authenticated user within this tenant."}}}),
        ),
        (
            "ServerSuperAgentCompactionSize",
            json!({"type":"object","description":"Size of the compacted prefix before compaction or the new summary afterwards, not the complete request context. Estimated tokens are serialized bytes divided by four, rounded up.","required":["messageCount","serializedBytes","estimatedTokens","tokenEstimateMethod"],"properties":{"messageCount":{"type":"integer","minimum":0},"serializedBytes":{"type":"integer","minimum":0},"estimatedTokens":{"type":"integer","minimum":0},"tokenEstimateMethod":{"const":"serialized_bytes_div_4"}}}),
        ),
        (
            "ServerSuperAgent",
            json!({"type":"object","required":["channelId","agentId","availability","schedulerHealth"],"properties":{"inputConfig":{"$ref":"#/components/schemas/ServerSuperAgentInputConfig"},"channelId":{"type":"string"},"agentId":{"type":"string"},"availability":{"enum":["unknown","ready","unavailable"]},"schedulerHealth":{"type":"object","required":["progress","lastProgressMs","lastCronSuccessMs","lastCronErrorMs","lastCronError"],"properties":{"progress":{"enum":["unknown","fresh","stale"]},"lastProgressMs":{"type":["integer","null"]},"lastCronSuccessMs":{"type":["integer","null"]},"lastCronErrorMs":{"type":["integer","null"]},"lastCronError":{"type":["string","null"]}}}}}),
        ),
        (
            "ServerSuperAgentInputConfig",
            json!({"type":"object","required":["model","reasoningEffort","approvalPolicy","sandbox","mode","models"],"properties":{"models":{"type":"array","maxItems":33,"items":{"type":"object","additionalProperties":false,"required":["id","name"],"properties":{"id":{"type":"string"},"name":{"type":"string"}}}},"model":{"$ref":"#/components/schemas/ServerSuperAgentInputField"},"reasoningEffort":{"$ref":"#/components/schemas/ServerSuperAgentInputField"},"approvalPolicy":{"$ref":"#/components/schemas/ServerSuperAgentInputField"},"sandbox":{"$ref":"#/components/schemas/ServerSuperAgentInputField"},"mode":{"$ref":"#/components/schemas/ServerSuperAgentInputField"}}}),
        ),
        (
            "ServerSuperAgentInputField",
            json!({"type":"object","required":["current","pending","options","writable","reason","scope"],"properties":{"current":{"type":["string","null"]},"pending":{"type":["string","null"]},"options":{"type":"array","items":{"type":"string"}},"writable":{"type":"boolean"},"reason":{"type":["string","null"]},"scope":{"const":"nextRun"}}}),
        ),
        (
            "ServerSuperAgentConsent",
            json!({"type":"object","additionalProperties":false,"required":["actions","threadIds"],"properties":{"actions":{"type":"array","maxItems":4,"uniqueItems":true,"items":{"enum":["create_thread","create_task","publish_message","dispatch_task"]}},"threadIds":{"type":"array","maxItems":100,"uniqueItems":true,"items":{"type":"string","minLength":1,"description":"At most 256 UTF-8 bytes and no control characters."}}},"allOf":[{"if":{"properties":{"actions":{"maxItems":0}}},"then":{"properties":{"threadIds":{"maxItems":0}}}},{"if":{"properties":{"threadIds":{"maxItems":0},"actions":{"minItems":1}}},"then":{"properties":{"actions":{"contains":{"const":"create_thread"}}}}}],"description":"Thread IDs require at least one action. Without thread IDs, a nonempty action list must include create_thread."}),
        ),
        (
            "ServerSuperAgentSend",
            json!({"type":"object","additionalProperties":false,"required":["body"],"properties":{"body":{"type":"string","description":"Nonblank and at most 16384 UTF-8 bytes; never log private message content."},"modelSelection":{"type":"string","minLength":1,"maxLength":128},"consent":{"oneOf":[{"type":"null"},{"$ref":"#/components/schemas/ServerSuperAgentConsent"}]}}}),
        ),
        (
            "ServerSuperAgentAccepted",
            json!({"type":"object","required":["messageId","runId","status"],"properties":{"messageId":{"type":"string"},"runId":{"type":"string"},"status":{"const":"accepted"}}}),
        ),
        (
            "ServerSuperAgentMessage",
            json!({"type":"object","required":["id","runId","role","body"],"properties":{"id":{"type":"string"},"runId":{"type":"string"},"role":{"enum":["user","assistant"]},"body":{"type":"string"},"author":{"type":"object","required":["kind","actorId"],"properties":{"kind":{"enum":["user","superagent"]},"actorId":{"type":"string"},"displayName":{"type":"string"}}}}}),
        ),
        (
            "ServerSuperAgentRun",
            json!({"type":"object","required":["runId","status","blockedReason","effects"],"properties":{"runId":{"type":"string"},"status":{"enum":["accepted","blocked","running","waiting","completed","failed","cancelled","uncertain"]},"blockedReason":{"type":["string","null"],"enum":["scope_mismatch","retry_pending",null]},"effects":{"type":"array","description":"Actual tool ledger facts, independent of assistant text. succeeded is a tool outcome; dispatch admission does not prove Node task completion. Legacy unstructured receipts remain unclassified.","items":{"$ref":"#/components/schemas/ServerSuperAgentEffect"}}}}),
        ),
        (
            "ServerSuperAgentEffect",
            json!({"type":"object","required":["operationId","tool","state","outcome","references"],"properties":{
                "operationId":{"type":"string"},"tool":{"type":"string"},"state":{"enum":["pending","waiting","unknown","complete"]},
                "outcome":{"enum":["pending","waiting","uncertain","succeeded","rejected","unclassified"]},
                "references":{"type":"object","additionalProperties":false,"properties":{
                    "id":{"type":"string","maxLength":512},"messageId":{"type":"string","maxLength":512},"channelId":{"type":"string","maxLength":512},"threadId":{"type":"string","maxLength":512},"operationId":{"type":"string","maxLength":512},"requestId":{"type":"string","maxLength":512},"decisionId":{"type":"string","maxLength":512},"resultDigest":{"type":"string","maxLength":512},"state":{"type":"string","maxLength":512},"revision":{"type":"integer","minimum":0}
                }}
            }}),
        ),
        (
            "ServerSuperAgentReceipt",
            json!({"type":"object","required":["messageId","runId","status","blockedReason"],"properties":{"messageId":{"type":"string"},"runId":{"type":"string"},"status":{"enum":["accepted","blocked","running","waiting","completed","failed","cancelled","uncertain"]},"blockedReason":{"type":["string","null"],"enum":["scope_mismatch","retry_pending",null]}}}),
        ),
        (
            "ServerSuperAgentError",
            json!({"type":"object","required":["error"],"properties":{"error":{"type":"object","required":["code"],"properties":{"code":{"enum":["unauthorized","invalidRequest","forbidden","notFound","conflict","unavailable"]}}}}}),
        ),
    ] {
        schemas.insert(name.into(), schema);
    }
    let reference = |name: &str| json!({"$ref":format!("#/components/schemas/{name}")});
    let base = "/api/v1/tenants/{tenantId}";
    let prefix = "/channels/{channelId}/superagent";
    let entries = vec![
        (
            "/superagents/settings".to_string(), "get", "getServerSuperAgentContextSettings", "200",
            reference("ServerSuperAgentContextSettings"),
        ),
        (
            "/superagents/settings".to_string(), "patch", "updateServerSuperAgentContextSettings", "200",
            reference("ServerSuperAgentContextSettings"),
        ),
        (
            "/superagents".to_string(),
            "get",
            "listServerSuperAgents",
            "200",
            json!({"type":"object","required":["superagents"],"properties":{"superagents":{"type":"array","items":{"$ref":"#/components/schemas/ServerSuperAgent"}}}}),
        ),
        (
            prefix.to_string(),
            "get",
            "getServerSuperAgent",
            "200",
            json!({"type":"object","required":["superagent"],"properties":{"superagent":{"oneOf":[{"type":"null"},{"$ref":"#/components/schemas/ServerSuperAgent"}]}}}),
        ),
        (
            format!("{prefix}/status"),
            "get",
            "getServerSuperAgentContextStatus",
            "200",
            json!({"type":"object","required":["channelId","lastUsage","contextWindow","contextPercent","contextBasis","contextBreakdown","compactionSupported","compactionState","lastCompaction"],"properties":{
                "channelId":{"type":"string"},
                "lastUsage":{"oneOf":[{"type":"null"},{"type":"object","required":["observedAtMs","usage"],"properties":{
                    "observedAtMs":{"type":"integer","format":"int64"},
                    "usage":{"type":"object","required":["inputTokens","outputTokens","totalTokens"],"properties":{
                        "inputTokens":{"type":["integer","null"],"minimum":0},
                        "outputTokens":{"type":["integer","null"],"minimum":0},
                        "totalTokens":{"type":["integer","null"],"minimum":0},
                        "contextWindow":{"type":["integer","null"],"minimum":1},
                        "modelId":{"type":["string","null"]},
                        "contextWindowSource":{"type":["string","null"]}
                    }}
                }}]},
                "contextWindow":{"type":["integer","null"],"minimum":1},
                "contextPercent":{"type":["integer","null"],"minimum":0,"maximum":100,"description":"Last successful request's provider-reported input tokens divided by context window; not a live measurement."},
                "contextBasis":{"const":"lastRequestInputTokens"},
                "contextBreakdown":{"oneOf":[{"type":"null"},{"type":"object","description":"Estimated from serialized UTF-8 bytes divided by four; not an exact tokenizer count and excludes the provider envelope.","required":["method","serializedBytes","estimatedTokens","parts"],"properties":{
                    "method":{"const":"serializedUtf8BytesDiv4V1"},
                    "serializedBytes":{"type":"integer","minimum":0},"estimatedTokens":{"type":"integer","minimum":0},
                    "parts":{"type":"array","items":{"type":"object","required":["kind","serializedBytes","estimatedTokens","itemCount"],"properties":{
                        "kind":{"enum":["systemInstructions","toolDefinitions","conversationSummary","chatHistory","toolCalls","toolResults","currentUserMessage"]},
                        "serializedBytes":{"type":"integer","minimum":0},"estimatedTokens":{"type":"integer","minimum":0},"itemCount":{"type":"integer","minimum":0}
                    }}}
                }}]},
                "compactionSupported":{"type":"boolean"},
                "compactionState":{"enum":["queued","complete","failed",null]},
                "lastCompaction":{"oneOf":[{"type":"null"},{"type":"object","required":["runId","state","trigger","requestedAtMs","finishedAtMs","throughSequence","before","after","summaryId","summaryBytes","errorCode"],"properties":{
                    "runId":{"type":"string"},"state":{"enum":["queued","running","complete","failed","interrupted"]},"trigger":{"enum":["manual","automatic"]},
                    "requestedAtMs":{"type":"integer","format":"int64"},"finishedAtMs":{"type":["integer","null"],"format":"int64"},
                    "throughSequence":{"type":["integer","null"],"minimum":0},
                    "before":{"oneOf":[{"type":"null"},{"$ref":"#/components/schemas/ServerSuperAgentCompactionSize"}]},
                    "after":{"oneOf":[{"type":"null"},{"$ref":"#/components/schemas/ServerSuperAgentCompactionSize"}]},
                    "summaryId":{"type":["string","null"]},"summaryBytes":{"type":["integer","null"],"minimum":0},"errorCode":{"type":["string","null"]}
                }}]}
            }}),
        ),
        (
            format!("{prefix}/messages"),
            "post",
            "sendServerSuperAgentMessage",
            "202",
            reference("ServerSuperAgentAccepted"),
        ),
        (
            format!("{prefix}/messages"),
            "get",
            "listServerSuperAgentMessages",
            "200",
            json!({"type":"object","required":["messages"],"properties":{"messages":{"type":"array","items":{"$ref":"#/components/schemas/ServerSuperAgentMessage"}},"nextCursor":{"type":["string","null"]},"previousCursor":{"type":["string","null"]}},"oneOf":[{"required":["nextCursor"]},{"required":["previousCursor"]}]}),
        ),
        (
            format!("{prefix}/runs/{{runId}}"),
            "get",
            "getServerSuperAgentRun",
            "200",
            reference("ServerSuperAgentRun"),
        ),
        (
            format!("{prefix}/runs/{{runId}}/stream"),
            "get",
            "streamServerSuperAgentRun",
            "200",
            json!({"type":"string"}),
        ),
        (
            format!("{prefix}/runs/{{runId}}/cancel"),
            "post",
            "cancelServerSuperAgentRun",
            "200",
            reference("ServerSuperAgentRun"),
        ),
        (
            format!("{prefix}/requests/{{requestId}}"),
            "get",
            "getServerSuperAgentRequest",
            "200",
            reference("ServerSuperAgentReceipt"),
        ),
    ];
    for (suffix, method, id, status, response) in entries {
        let mut op = json!({"operationId":id,"x-pharos-role":"server","x-pharos-schema-status":"complete","security":[{"ServerSessionCookie":[]},{"ServerSecureSessionCookie":[]}],"description":"User cookie session only; Authorization headers are rejected. Channel membership is required. Private messages and run/request recovery are scoped to the requesting membership and Channel; do not log message content. A 202 accepted receipt confirms a committed wake, not model completion.","responses":{(status):{"description":"Success","content":{"application/json":{"schema":response}}}}});
        let statuses: &[&str] = match id {
            "listServerSuperAgents" => &["400", "401", "403", "503"],
            "sendServerSuperAgentMessage"
            | "listServerSuperAgentMessages"
            | "getServerSuperAgentRun"
            | "streamServerSuperAgentRun"
            | "cancelServerSuperAgentRun"
            | "getServerSuperAgentRequest" => &["400", "401", "403", "404", "409", "503"],
            _ => &["400", "401", "403", "404", "503"],
        };
        for &code in statuses {
            let value = match code {
                "400" => "invalidRequest",
                "401" => "unauthorized",
                "403" => "forbidden",
                "404" => "notFound",
                "409" => "conflict",
                _ => "unavailable",
            };
            op["responses"][code] = json!({"description":"Request rejected","content":{"application/json":{"schema":{"allOf":[{"$ref":"#/components/schemas/ServerSuperAgentError"},{"properties":{"error":{"properties":{"code":{"const":value}}}}}]}}}});
        }
        op["responses"]["400"]["content"]["text/plain"] = json!({"schema":{"type":"string"}});
        for (code, r) in op["responses"].as_object_mut().unwrap() {
            r["headers"] = json!({"Cache-Control":{"required":code!="400","schema":{"const":"no-store"},"description":"Handler responses use no-store; framework extraction rejection may omit it."}});
        }
        if matches!(id, "getServerSuperAgentContextSettings" | "updateServerSuperAgentContextSettings") {
            op["security"] = json!([{"ServerSessionCookie":[]},{"ServerSecureSessionCookie":[]},{"ServerUserBearer":[]}]);
            op["description"] = json!("Current tenant membership and a human cookie session or human Bearer session required; mixed Cookie/Authorization and Node/Agent credentials are rejected. Reads or updates only the authenticated user's default across all server-hosted SuperAgents in this tenant. Direct work uses the private caller; shared/background work uses the binding owner. Native vendor sessions retain their own policies. Read at each worker checkpoint; missing provider input/window never triggers compaction. No user ID can be supplied. Cookie PATCH requires an allowed Origin; Bearer-only clients may omit Origin, but any supplied Origin must be allowed. Null resets to 85 percent.");
            if method == "patch" {
                op["parameters"] = json!([{"name":"Origin","in":"header","required":false,"description":"Required for cookie authentication; human Bearer-only clients may omit it. Any supplied Origin must be allowed.","schema":{"type":"string"}}]);
                op["requestBody"] = json!({"required":true,"content":{"application/json":{"schema":{"type":"object","additionalProperties":false,"required":["contextCompressionPercent"],"properties":{"contextCompressionPercent":{"type":["integer","null"],"minimum":1,"maximum":100}}}}}});
            }
        } else if id == "cancelServerSuperAgentRun" {
            op["description"] = json!(
                "Fence the owner's active run. An in-flight external effect may remain uncertain; this does not cancel an already dispatched task."
            );
            op["parameters"] = json!([{"name":"Origin","in":"header","required":true,"schema":{"type":"string"}},{"name":"runId","in":"path","required":true,"schema":{"type":"string"}}]);
        } else if method == "post" {
            op["requestBody"] = json!({"required":true,"description":"application/json; maximum body 17000 bytes.","content":{"application/json":{"schema":{"$ref":"#/components/schemas/ServerSuperAgentSend"}}}});
            op["parameters"] = json!([{"name":"Origin","in":"header","required":true,"schema":{"type":"string"},"description":"Exactly one trusted Origin."},{"name":"Idempotency-Key","in":"header","required":true,"schema":{"type":"string","pattern":"^([A-Za-z0-9_~-]|[A-Za-z0-9_~-][A-Za-z0-9._~-]|[.][A-Za-z0-9_~-]|[A-Za-z0-9._~-]{3,128})$"},"description":"Exactly one value. Scoped to membership and Channel; a mismatched replay conflicts. Use the owner-scoped requests endpoint to recover an uncertain send."}]);
        } else if id == "getServerSuperAgentContextStatus" {
            op["description"] = json!(
                "Current user session, tenant membership and Channel access required. Returns the last provider-reported usage persisted for a committed model turn."
            );
        } else if id == "listServerSuperAgentMessages" {
            op["parameters"] = json!([{"name":"after","in":"query","schema":{"type":"string","maxLength":19},"description":"Positive i64 cursor; omitted starts at the oldest. Incompatible with window=latest."},{"name":"window","in":"query","schema":{"const":"latest"},"description":"Latest page mode; incompatible with after."},{"name":"before","in":"query","schema":{"type":"string","maxLength":19},"description":"Exclusive positive i64 cursor, only with window=latest; omitted returns the most recent page."},{"name":"limit","in":"query","schema":{"type":"integer","minimum":1,"maximum":100,"default":50}}]);
            op["description"] = json!(
                "User cookie session only; Authorization headers are rejected. Current Channel membership required. Returns only this owner's private direct messages in ascending ID order; do not log content. Default mode returns nextCursor; latest mode returns previousCursor. A full page supplies its boundary cursor, otherwise it is null. Unknown query keys are rejected."
            );
        }
        if id == "streamServerSuperAgentRun" {
            op["security"] = json!([{"ServerSessionCookie":[]},{"ServerSecureSessionCookie":[]},{"ServerUserBearer":[]}]);
            op["parameters"] = json!([{"name":"runId","in":"path","required":true,"schema":{"type":"string"}}]);
            op["description"] = json!("Owner-scoped ephemeral SSE stream. partial events carry {runId,turn,text} for the current uncommitted text snapshot; reset clears it; terminal requires resynchronization from the existing run and messages endpoints. Disconnect never restarts model work. Tool arguments and reasoning are not streamed.");
            op["responses"]["200"]["content"] = json!({"text/event-stream":{"schema":{"type":"string"}}});
        }
        if id == "getServerSuperAgentRun" {
            op["parameters"] =
                json!([{"name":"runId","in":"path","required":true,"schema":{"type":"string"}}]);
        }
        if id == "getServerSuperAgentRequest" {
            op["parameters"] = json!([{"name":"requestId","in":"path","required":true,"schema":{"type":"string","pattern":"^([A-Za-z0-9_~-]|[A-Za-z0-9_~-][A-Za-z0-9._~-]|[.][A-Za-z0-9_~-]|[A-Za-z0-9._~-]{3,128})$"}}]);
        }
        doc["paths"][format!("{base}{suffix}")][method] = op;
    }
    let skill_id = json!({"type":"string","format":"uuid"});
    let digest = json!({"type":"string","pattern":"^[0-9a-f]{64}$"});
    doc["components"]["schemas"]["ServerSuperAgentSkillVersion"] = json!({
        "type":"object","required":["id","version","name","body","digest","state"],
        "properties":{
            "id":skill_id,"version":{"type":"integer","minimum":1},
            "name":{"type":"string"},"body":{"type":"string"},"digest":digest,
            "state":{"enum":["draft","approved","superseded"]}
        }
    });
    let skills = format!("{base}{prefix}/skills");
    let approve = format!("{skills}/{{skillId}}/{{version}}/approve");
    for (path, method, id, status, body, response) in [
        (
            &skills,
            "get",
            "listServerSuperAgentSkills",
            "200",
            None,
            json!({"type":"object","required":["skills"],"properties":{"skills":{"type":"array","items":reference("ServerSuperAgentSkillVersion")}}}),
        ),
        (
            &skills,
            "post",
            "draftServerSuperAgentSkill",
            "201",
            Some(
                json!({"type":"object","additionalProperties":false,"required":["name","body"],"properties":{"id":skill_id,"name":{"type":"string"},"body":{"type":"string"}}}),
            ),
            json!({"type":"object","required":["skill"],"properties":{"skill":reference("ServerSuperAgentSkillVersion")}}),
        ),
        (
            &approve,
            "post",
            "approveServerSuperAgentSkill",
            "200",
            Some(
                json!({"type":"object","additionalProperties":false,"required":["digest"],"properties":{"digest":digest}}),
            ),
            json!({"type":"object","required":["status"],"properties":{"status":{"const":"approved"}}}),
        ),
    ] {
        let desc = if path == &approve {
            "Current Channel owner or reviewer only. Approves the specified version and its content digest."
        } else {
            "Requires a user session and current tenant and Channel membership."
        };
        let mut op = json!({
            "operationId":id,"x-pharos-role":"server","x-pharos-schema-status":"incomplete",
            "security":[{"ServerSessionCookie":[]},{"ServerSecureSessionCookie":[]}],
            "description":desc,
            "responses":{(status):{"description":"Success","content":{"application/json":{"schema":response}}}}
        });
        for error in ["400", "401", "403", "404", "409", "503"] {
            op["responses"][error] = json!({"description":"Rejected","content":{"application/json":{"schema":reference("ServerSuperAgentError")}}});
        }
        let mut parameters = vec![];
        if let Some(body) = body {
            op["requestBody"] =
                json!({"required":true,"content":{"application/json":{"schema":body}}});
            parameters.push(
                json!({"name":"Origin","in":"header","required":true,"schema":{"type":"string"}}),
            );
            if path == &skills {
                parameters.push(json!({"name":"Idempotency-Key","in":"header","required":true,"schema":{"type":"string","pattern":"^([A-Za-z0-9_~-]|[A-Za-z0-9_~-][A-Za-z0-9._~-]|[.][A-Za-z0-9_~-]|[A-Za-z0-9._~-]{3,128})$"}}));
            }
        }
        if path == &approve {
            parameters
                .push(json!({"name":"skillId","in":"path","required":true,"schema":skill_id}));
            parameters.push(json!({"name":"version","in":"path","required":true,"schema":{"type":"integer","minimum":1}}));
        }
        if !parameters.is_empty() {
            op["parameters"] = json!(parameters);
        }
        doc["paths"][path][method] = op;
    }
    let details_schema = doc["paths"][format!("{base}{prefix}/status")]["get"]["responses"]["200"]["content"]["application/json"]["schema"]["properties"]["lastCompaction"].clone();
    doc["paths"][format!("{base}{prefix}/compact")]["get"] = json!({
        "operationId":"getServerSuperAgentCompaction",
        "x-pharos-role":"server",
        "x-pharos-schema-status":"incomplete",
        "description":"Returns the latest visible compaction and its generated summary when complete. The summary is generated content, not an authorization or execution receipt.",
        "security":[{"ServerSessionCookie":[]},{"ServerSecureSessionCookie":[]}],
        "responses":{
            "200":{"description":"Latest compaction","content":{"application/json":{"schema":{"type":"object","required":["lastCompaction","summary"],"properties":{"lastCompaction":details_schema,"summary":{"type":["string","null"],"description":"At most 65536 UTF-8 bytes."}}}}}},
            "401":{"description":"Unauthenticated"},"403":{"description":"Forbidden"},"404":{"description":"Channel or Super Agent unavailable"},"409":{"description":"Compaction record conflict"},"503":{"description":"Unavailable"}
        }
    });
    doc["paths"][format!("{base}{prefix}/compact")]["post"] = json!({
        "operationId":"queueServerSuperAgentCompaction",
        "x-pharos-role":"server",
        "x-pharos-schema-status":"incomplete",
        "description":"Requires a current Channel owner or administrator with an eligible ready run. The worker processes the request at a safe checkpoint. The current user message stays intact. A run with no earlier history to summarize reports failed. Check compactionState on the status endpoint.",
        "security":[{"ServerSessionCookie":[]},{"ServerSecureSessionCookie":[]}],
        "parameters":[{"name":"Origin","in":"header","required":true,"schema":{"type":"string"}}],
        "responses":{
            "202":{"description":"Compaction queued","content":{"application/json":{"schema":{"type":"object","required":["status"],"properties":{"status":{"const":"queued"}}}}}},
            "401":{"description":"Unauthenticated"},
            "403":{"description":"Forbidden"},
            "404":{"description":"Channel or Super Agent unavailable"},
            "409":{"description":"No eligible ready run, or compaction is already queued"},
            "503":{"description":"Unavailable"}
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn installs_cookie_only_private_send() {
        let mut doc = json!({"components":{"schemas":{}},"paths":{}});
        install(&mut doc);
        let op = &doc["paths"]["/api/v1/tenants/{tenantId}/channels/{channelId}/superagent/messages"]
            ["post"];
        assert_eq!(
            op["security"],
            json!([{"ServerSessionCookie":[]},{"ServerSecureSessionCookie":[]}])
        );
        assert!(op["responses"].get("202").is_some());
        let actions =
            &doc["components"]["schemas"]["ServerSuperAgentConsent"]["properties"]["actions"];
        assert_eq!(actions["maxItems"], 4);
        assert_eq!(
            actions["items"]["enum"],
            json!([
                "create_thread",
                "create_task",
                "publish_message",
                "dispatch_task"
            ])
        );

        assert_eq!(
            doc["components"]["schemas"]["ServerSuperAgentSend"]["additionalProperties"],
            false
        );
    }
}
