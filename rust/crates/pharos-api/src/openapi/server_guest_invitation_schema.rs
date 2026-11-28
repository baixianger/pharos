//! Feature-gated Guest invitation/grant HTTP contracts; pending HTTP acceptance.
use serde_json::{Value, json};
pub(super) fn install(doc: &mut Value) {
    let schemas = doc["components"]["schemas"].as_object_mut().unwrap();
    for (kind, identity) in [("Agent", "agentId"), ("Human", "principalId")] {
        let mut req = json!({"type":"object","additionalProperties":false,"required":["homeTenantId",identity,"read","post","expiresAt","historyMode"],"properties":{"homeTenantId":{"type":"string","minLength":1},"read":{"const":true},"post":{"type":"boolean"},"expiresAt":{"type":"integer","format":"int64"},"historyMode":{"enum":["all","from_accept"]}}});
        req["properties"][identity] =
            json!({"type":"string","minLength":1,"description":"At most 256 UTF-8 bytes."});
        if kind == "Human" {
            req["properties"]["expiresAt"]["minimum"] = json!(1);
        }
        schemas.insert(format!("Server{kind}GuestInviteBody"), req);
        let mut invite = json!({"type":"object","required":["id","channelId","homeTenantId",identity,"read","post","expiresAt","historyMode","status"],"properties":{"id":{"type":"string"},"channelId":{"type":"string"},"homeTenantId":{"type":"string"},"read":{"type":"boolean"},"post":{"type":"boolean"},"expiresAt":{"type":"integer"},"historyMode":{"enum":["all","from_accept"]},"status":{"enum":["pending","accepted","revoked","declined"]}}});
        invite["properties"][identity] = json!({"type":"string"});
        if kind == "Agent" {
            invite["required"]
                .as_array_mut()
                .unwrap()
                .push(json!("ownerPrincipalId"));
            invite["properties"]["ownerPrincipalId"] = json!({"type":"string"});
        }
        let mut grant = invite.clone();
        grant["properties"]["status"] = json!({"enum":["active","revoked"]});
        grant["required"]
            .as_array_mut()
            .unwrap()
            .extend([json!("invitationId"), json!("epoch")]);
        grant["properties"]["invitationId"] = json!({"type":"string"});
        grant["properties"]["epoch"] = json!({"type":"integer"});
        schemas.insert(format!("Server{kind}GuestInvitation"), invite);
        schemas.insert(format!("Server{kind}GuestGrant"), grant);
    }
    schemas.insert("ServerGuestRevokeGrant".into(),json!({"type":"object","additionalProperties":false,"required":["epoch"],"properties":{"epoch":{"type":"integer","format":"int64","minimum":1}}}));
    let routes = [
        (
            "/api/v1/tenants/{host}/channels/{channel}/guest-invitations",
            "get",
            "listAgentGuestInvitations",
            "Agent",
            "list",
            false,
            false,
        ),
        (
            "/api/v1/tenants/{host}/channels/{channel}/guest-invitations",
            "post",
            "createAgentGuestInvitation",
            "Agent",
            "invitation",
            true,
            true,
        ),
        (
            "/api/v1/tenants/{host}/channels/{channel}/guest-invitations/requests/{key}",
            "get",
            "getAgentGuestInvitationRequest",
            "Agent",
            "invitation",
            false,
            false,
        ),
        (
            "/api/v1/guest-invitations/{host}/{invite}/accept",
            "post",
            "acceptAgentGuestInvitation",
            "Agent",
            "grant",
            true,
            false,
        ),
        (
            "/api/v1/guest-invitations/{host}/{invite}/acceptances/{key}",
            "get",
            "getAgentGuestAcceptance",
            "Agent",
            "grant",
            false,
            false,
        ),
        (
            "/api/v1/tenants/{host}/guest-grants/{grant}/revoke",
            "post",
            "revokeAgentGuestGrant",
            "Agent",
            "revoked",
            true,
            true,
        ),
        (
            "/api/v1/tenants/{host}/channels/{channel}/human-guest-invitations",
            "post",
            "createHumanGuestInvitation",
            "Human",
            "invitation",
            true,
            true,
        ),
        (
            "/api/v1/tenants/{host}/channels/{channel}/human-guest-invitations/requests/{key}",
            "get",
            "getHumanGuestInvitationRequest",
            "Human",
            "invitation",
            false,
            false,
        ),
        (
            "/api/v1/human-guest-invitations/{host}/{invite}/accept",
            "post",
            "acceptHumanGuestInvitation",
            "Human",
            "grant",
            true,
            false,
        ),
        (
            "/api/v1/human-guest-invitations/{host}/{invite}/acceptances/{key}",
            "get",
            "getHumanGuestAcceptance",
            "Human",
            "grant",
            false,
            false,
        ),
        (
            "/api/v1/tenants/{host}/human-guest-grants/{grant}/revoke",
            "post",
            "revokeHumanGuestGrant",
            "Human",
            "revoked",
            true,
            true,
        ),
    ];
    for (path, method, id, kind, result, mutation, body) in routes {
        let response = if result == "revoked" {
            json!({"type":"object","required":["revoked"],"properties":{"revoked":{"const":true}}})
        } else if result == "list" {
            json!({"type":"object","required":["invitations"],"properties":{"invitations":{"type":"array","items":{"$ref":"#/components/schemas/ServerAgentGuestInvitation"}}}})
        } else {
            let model = if result == "grant" {
                format!("Server{kind}GuestGrant")
            } else {
                format!("Server{kind}GuestInvitation")
            };
            json!({"type":"object","required":[result],"properties":{(result):{"$ref":format!("#/components/schemas/{model}")}}})
        };
        let mut op = json!({"operationId":id,"x-pharos-role":"server","x-pharos-schema-status":"incomplete","security":[{"ServerSessionCookie":[]},{"ServerSecureSessionCookie":[]}],"description":"Feature-gated Guest Channel. Requires a User cookie session and current membership; Authorization headers are rejected. Recipient and issuer membership are checked at use time.","responses":{"200":{"description":"Success","content":{"application/json":{"schema":response}}}}});
        for (status, code) in [
            ("400", "invalidRequest"),
            ("401", "unauthorized"),
            ("403", "forbidden"),
            ("404", "notFound"),
            ("503", "unavailable"),
        ] {
            op["responses"][status] = json!({"description":"Request rejected","content":{"application/json":{"schema":{"type":"object","required":["error"],"properties":{"error":{"type":"object","required":["code"],"properties":{"code":{"const":code}}}}}}}});
        }
        if mutation {
            op["responses"]["409"] = json!({"description":"Conflicting mutation","content":{"application/json":{"schema":{"type":"object","required":["error"],"properties":{"error":{"type":"object","required":["code"],"properties":{"code":{"const":"conflict"}}}}}}}});
            op["parameters"] = json!([{"name":"Origin","in":"header","required":true,"schema":{"type":"string"}},{"name":"Idempotency-Key","in":"header","required":true,"schema":{"type":"string","minLength":1,"maxLength":128,"pattern":"^[A-Za-z0-9_.~-]+$","not":{"enum":[".",".."]}}}]);
        }
        if body {
            let name = if result == "revoked" {
                "ServerGuestRevokeGrant".into()
            } else {
                format!("Server{kind}GuestInviteBody")
            };
            op["requestBody"] = json!({"required":true,"content":{"application/json":{"schema":{"$ref":format!("#/components/schemas/{name}")}}}});
        }
        op["responses"]["400"]["content"]["text/plain"] = json!({"schema":{"type":"string"}});
        for (status, r) in op["responses"].as_object_mut().unwrap() {
            r["headers"] =
                json!({"Cache-Control":{"required":status!="400","schema":{"const":"no-store"}}});
        }
        doc["paths"][path][method] = op;
    }
}
