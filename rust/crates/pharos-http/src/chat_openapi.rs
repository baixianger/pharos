//! Canonical collaboration contract. Scope is always explicit on the wire.
use serde_json::{Value, json};
pub(crate) fn install(doc: &mut Value) {
    let paths = doc["paths"].as_object_mut().expect("OpenAPI paths");
    paths.retain(|path, _| path != "/api/v1/threads" && !path.starts_with("/api/v1/threads/"));
    let retired = json!({"description":"Retired group Thread endpoint. Upgrade to Channels; child Threads require both parent and child IDs.","responses":{"410":{"description":"legacyThreadsRouteRetired"}}});
    for path in ["/api/v1/threads", "/api/v1/threads/{legacy}"] {
        let mut methods = serde_json::Map::new();
        for method in ["get", "post", "put", "patch", "delete"] {
            methods.insert(method.into(), retired.clone());
        }
        paths.insert(path.into(), json!(methods));
    }
    let common = [
        ("", "get", "ConversationSummary"),
        ("/messages", "get", "ChatMessageList"),
        ("/messages", "post", "ChatMessage"),
        ("/reply", "post", "ChatMessage"),
        ("/members", "get", "ChatMembers"),
        ("/bindings", "get", "ChatBindings"),
        ("/bindings/{memberId}", "get", "ChatBinding"),
        ("/bindings/{memberId}", "put", "ChatBinding"),
        ("/bindings/{memberId}", "delete", "MutationResult"),
        ("/members/{memberId}/messages", "get", "ChatMessageList"),
        ("/members/{memberId}/ack", "post", "ReadReceipt"),
        ("/members/{memberId}/join", "post", "MemberEnrollment"),
        ("/members/{memberId}/leave", "post", "MutationResult"),
        ("/members/{memberId}/wake", "post", "MutationResult"),
        ("/members/{memberId}/hooks", "get", "SessionHookCursor"),
        ("/members/{memberId}/hooks", "post", "SessionHookReceipt"),
        ("/members/{memberId}/token", "post", "MemberCapability"),
        ("/members/{memberId}/revoke", "post", "MutationResult"),
        ("/deliveries", "get", "ChatDeliveries"),
        ("/messages/{messageId}/admission", "get", "ChatAdmission"),
        (
            "/deliveries/{messageId}/{memberId}/reconcile",
            "post",
            "MutationResult",
        ),
        ("/superagent", "get", "ChatSuperAgentConfig"),
        ("/superagent", "put", "ChatSuperAgentConfig"),
        ("/superagent/dispatch", "post", "ChatDispatch"),
        ("/join-prompt", "get", "JoinPrompt"),
    ];
    for prefix in [
        "/api/v1/channels/{channelId}",
        "/api/v1/channels/{channelId}/threads/{threadId}",
    ] {
        for (suffix, method, response) in common {
            operation(paths, &format!("{prefix}{suffix}"), method, response);
        }
        operation(
            paths,
            prefix,
            "patch",
            if prefix.contains("{threadId}") {
                "ThreadSummary"
            } else {
                "ChannelSummary"
            },
        );
    }
    operation(
        paths,
        "/api/v1/channels/{channelId}/threads/{threadId}/read-capabilities",
        "post",
        "ChildReadCapability",
    );
    operation(
        paths,
        "/api/v1/channels/{channelId}/threads/{threadId}/context",
        "get",
        "ThreadContextPage",
    );
    for (path, method, response) in [
        ("/api/v1/channels", "get", "ChannelList"),
        ("/api/v1/channels", "post", "ChannelSummary"),
        ("/api/v1/channels/{channelId}/threads", "get", "ThreadList"),
        (
            "/api/v1/channels/{channelId}/threads",
            "post",
            "ThreadSummary",
        ),
        (
            "/api/v1/channels/{channelId}/kanban",
            "get",
            "ChannelKanban",
        ),
        (
            "/api/v1/channels/{channelId}/kanban",
            "post",
            "ChannelKanbanCard",
        ),
        (
            "/api/v1/channels/{channelId}/kanban/{cardId}",
            "patch",
            "ChannelKanbanCard",
        ),
        (
            "/api/v1/channels/{channelId}/kanban/{cardId}",
            "delete",
            "ChannelKanban",
        ),
        (
            "/api/v1/channels/{channelId}/github-repos",
            "get",
            "ChannelGitHubRepoList",
        ),
        (
            "/api/v1/channels/{channelId}/github-repos",
            "post",
            "ChannelGitHubRepo",
        ),
        (
            "/api/v1/channels/{channelId}/github-repos/{host}/{repoId}",
            "delete",
            "MutationResult",
        ),
    ] {
        operation(paths, path, method, response);
    }
    for (path, spec) in paths
        .iter_mut()
        .filter(|(path, _)| path.starts_with("/api/v1/channels"))
    {
        for (method, op) in spec.as_object_mut().expect("path object") {
            if method == "parameters" {
                continue;
            }
            let request = if method == "post" && path == "/api/v1/channels" {
                Some("CreateChannelRequest")
            } else if method == "post" && path.ends_with("/threads") {
                Some("CreateThreadRequest")
            } else if method == "post" && path.ends_with("/messages") {
                Some("SendChatMessageRequest")
            } else if method == "post" && path.ends_with("/read-capabilities") {
                Some("ChildReadCapabilityRequest")
            } else if path.ends_with("/reply") {
                Some("ReplyChatMessageRequest")
            } else if method == "patch" && path.ends_with("{threadId}") {
                Some("UpdateThreadRequest")
            } else {
                None
            };
            if let Some(schema) = request {
                op["requestBody"] = json!({"required":true,"content":{"application/json":{"schema":{"$ref":format!("#/components/schemas/{schema}")}}}});
            }
            if method == "get" && path.ends_with("/context") {
                let params = op["parameters"].as_array_mut().unwrap();
                for (name, schema, description) in [
                    (
                        "start",
                        json!({"type":"string"}),
                        "Inclusive exact message-ID anchor; selects chronological forward paging.",
                    ),
                    (
                        "snapshot",
                        json!({"type":"string"}),
                        "Exact snapshotMessageId returned by page one; excludes later arrivals.",
                    ),
                    (
                        "offset",
                        json!({"type":"integer","minimum":0,"default":0}),
                        "Zero-based messages skipped from latest, or forward from start/oldest.",
                    ),
                    (
                        "limit",
                        json!({"type":"integer","minimum":1,"maximum":200,"default":20}),
                        "Maximum messages per page.",
                    ),
                    (
                        "oldest",
                        json!({"type":"boolean","default":false}),
                        "Read forward from the oldest message; used to traverse the full snapshot.",
                    ),
                ] {
                    params.push(
                        json!({"name":name,"in":"query","schema":schema,"description":description}),
                    );
                }
            }
            if method == "get" && path.ends_with("/messages") {
                let params = op["parameters"].as_array_mut().unwrap();
                params.push(json!({"name":"since","in":"query","schema":{"type":"string"},"description":"Exact message ID in this conversation. Pages return the earliest messages after this cursor, without gaps."}));
                params.push(json!({"name":"limit","in":"query","schema":{"type":"integer","minimum":1,"maximum":200}}));
            }
        }
    }
    doc["openapi"] = json!("3.1.0");
    doc["info"]["version"] = json!(pharos_api::CONTRACTS_VERSION);
    let schemas = doc["components"]["schemas"].as_object_mut();
    let mut canonical = serde_json::Map::new();
    canonical.insert("ChildReadCapabilityRequest".into(), json!({"type":"object","additionalProperties":false,"required":["memberId"],"properties":{"memberId":{"type":"string"}}}));
    canonical.insert("ChildReadCapability".into(), json!({"type":"object","required":["conversation","memberId","memberToken","permission","expiresInSeconds"],"properties":{"conversation":{"$ref":"#/components/schemas/ConversationRef"},"memberId":{"type":"string"},"memberToken":{"type":"string","description":"Returned once; save privately and never log."},"permission":{"const":"read"},"expiresInSeconds":{"const":3600}}}));
    canonical.insert("ThreadContextPage".into(),json!({"type":"object","required":["conversation","messages","snapshotMessageId","total","offset","oldest","hasMore","nextOffset"],"properties":{"conversation":{"$ref":"#/components/schemas/ConversationRef"},"messages":{"type":"array","items":{"$ref":"#/components/schemas/ChatMessage"}},"snapshotMessageId":{"type":["string","null"]},"total":{"type":"integer","minimum":0},"offset":{"type":"integer","minimum":0},"oldest":{"type":"boolean"},"hasMore":{"type":"boolean"},"nextOffset":{"type":["integer","null"],"minimum":0}}}));
    canonical.insert("ConversationRef".into(),json!({"oneOf":[{"type":"object","additionalProperties":false,"required":["kind","channelId"],"properties":{"kind":{"const":"channel"},"channelId":{"type":"string"}}},{"type":"object","additionalProperties":false,"required":["kind","channelId","threadId"],"properties":{"kind":{"const":"thread"},"channelId":{"type":"string"},"threadId":{"type":"string"}}}]}));
    canonical.insert("ChatReceiptState".into(),json!({"type":"string","enum":["stored","pending","delivered","deliveryUncertain","consumed","deliveryRejected","deliveryMixed","unverifiedFallback"]}));
    for (name, fields, required) in [
        (
            "ChannelSummary",
            json!({"channelId":{"type":"string"},"title":{"type":"string"},"projectIds":strings(),"memberIds":strings(),"unreadCount":{"type":"integer","minimum":0},"lastActivityAt":{"type":["string","null"],"format":"date-time"}}),
            vec![
                "channelId",
                "title",
                "projectIds",
                "memberIds",
                "unreadCount",
            ],
        ),
        (
            "ThreadSummary",
            json!({"channelId":{"type":"string"},"threadId":{"type":"string"},"title":{"type":"string"},"rootMessageId":{"type":["string","null"]},"projectIds":strings(),"participantIds":strings(),"defaultAssigneeMemberId":{"type":["string","null"]},"status":{"enum":["open","archived"]},"unreadCount":{"type":"integer","minimum":0},"lastActivityAt":{"type":["string","null"],"format":"date-time"}}),
            vec![
                "channelId",
                "threadId",
                "title",
                "status",
                "participantIds",
                "unreadCount",
            ],
        ),
        (
            "ChatMessage",
            json!({"id":{"type":"string"},"conversation":{"$ref":"#/components/schemas/ConversationRef"},"senderId":{"type":"string"},"senderName":{"type":"string"},"text":{"type":"string"},"timestamp":{"type":"string","format":"date-time"},"receipt":{"$ref":"#/components/schemas/ChatReceiptState"},"targetMemberIds":strings(),"replyTo":{"type":["object","null"]}}),
            vec![
                "id",
                "conversation",
                "senderId",
                "text",
                "timestamp",
                "receipt",
                "targetMemberIds",
            ],
        ),
        (
            "CreateChannelRequest",
            json!({"title":{"type":"string"},"projectIds":strings(),"memberIds":strings(),"idempotencyKey":{"type":"string","minLength":1}}),
            vec!["title", "idempotencyKey"],
        ),
        (
            "CreateThreadRequest",
            json!({"title":{"type":"string"},"rootMessageId":{"type":["string","null"]},"projectIds":strings(),"idempotencyKey":{"type":"string","minLength":1}}),
            vec!["title", "idempotencyKey"],
        ),
        (
            "SendChatMessageRequest",
            json!({"text":{"type":"string"},"targetMemberIds":strings(),"replyToMessageId":{"type":["string","null"]},"idempotencyKey":{"type":["string","null"]}}),
            vec!["text"],
        ),
        (
            "ReplyChatMessageRequest",
            json!({"asMember":{"type":"string"},"text":{"type":"string"},"messageId":{"type":["string","null"]},"targetMemberIds":strings(),"idempotencyKey":{"type":["string","null"]}}),
            vec!["asMember", "text"],
        ),
        (
            "UpdateThreadRequest",
            json!({"title":{"type":"string"},"projectIds":strings(),"status":{"enum":["open","archived"]},"defaultAssigneeMemberId":{"type":["string","null"],"description":"Explicit null clears assignment. Omission preserves it."}}),
            vec![],
        ),
    ] {
        canonical.insert(
            name.into(),
            json!({"type":"object","properties":fields,"required":required}),
        );
    }
    if let Some(schemas) = schemas {
        schemas.extend(canonical);
    } else {
        doc["components"]["schemas"] = json!(canonical);
    }
}
fn strings() -> Value {
    json!({"type":"array","items":{"type":"string"}})
}
fn operation(paths: &mut serde_json::Map<String, Value>, path: &str, method: &str, response: &str) {
    let params=path.split('/').filter_map(|p|p.strip_prefix('{')?.strip_suffix('}')).map(|name|json!({"name":name,"in":"path","required":true,"schema":{"type":"string"},"description":"Immutable exact ID, percent-decoded once; never a display title."})).collect::<Vec<_>>();
    let read_grant = method == "post" && path.ends_with("/read-capabilities");
    let status = if method == "post"
        && (path == "/api/v1/channels" || path.ends_with("/threads") || read_grant)
    {
        "201"
    } else {
        "200"
    };
    let mut responses = json!({"400":{"description":"invalidRequest or invalidRecipient; no partial admission"},"401":{"description":"Owner authentication or valid scoped member capability required"},"403":{"description":"forbiddenMemberToken or forbiddenAdminAction"},"404":{"description":"conversationNotFound; exact parent or reference mismatch"},"409":{"description":"conflict; archived destination, changed idempotency payload, or stale binding"}});
    responses[status] = json!({"description":response});
    if read_grant {
        responses[status]["content"] = json!({"application/json":{"schema":{"$ref":"#/components/schemas/ChildReadCapability"}}});
    }
    if response == "ThreadContextPage" {
        responses[status]["content"] = json!({"application/json":{"schema":{"$ref":"#/components/schemas/ThreadContextPage"}}});
    }
    let description = if response == "ThreadContextPage" {
        "Read an exact child's captured context window, using owner authentication or an exact child execution/read capability. No participation, binding, acknowledgement or wake is created. Default recent windows and explicit forward windows return chronological messages. Reuse snapshotMessageId on later pages to exclude new arrivals; all anchors must belong to this exact child."
    } else if read_grant {
        "Owner authentication or an active parent member capability may acquire an exact-child read grant for one hour. A member caller may grant only to its own identity; attempt-bound wake credentials cannot issue grants. The grant reads child metadata, members and history, never enrolls participation, binds a Session, acknowledges messages, sends replies or wakes an Agent. A parent credential is not accepted directly on ordinary child routes. Channel leave/revoke and exact-child revoke invalidate read grants durably across rejoin and restart. Save the returned token privately; only its hash persists."
    } else {
        "Destination determines the transcript; targetMemberIds determines Agent recipients. Owner main-stream messages without targets are transcript-only. Human child messages without targets use the explicit eligible child assignee. Textual @mentions grant no delivery authority. Member capabilities are exact-scope; parent capability grants no child authority."
    };
    paths.entry(path.to_owned()).or_insert_with(|| json!({}))[method] = json!({"summary":format!("{} {}",method.to_uppercase(),response),"parameters":params,"description":description,"responses":responses});
}
