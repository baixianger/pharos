//! Invitation admission contracts. Install after the identity security schemes.
use serde_json::{Value, json};

pub(super) fn install(doc: &mut Value) {
    let schemas = doc["components"]["schemas"].as_object_mut().unwrap();
    schemas.insert("ServerInvitation".into(), json!({"type":"object","required":["id","email","role","status","expiresAt"],"properties":{"id":{"type":"string"},"email":{"type":"string"},"role":{"type":"string"},"status":{"type":"string"},"expiresAt":{"type":"string"}}}));
    schemas.insert("ServerInvitationCreate".into(), json!({"type":"object","additionalProperties":false,"required":["email","role"],"properties":{"email":{"type":"string","description":"Trimmed, ASCII lowercased; 3–254 bytes, contains @, no ASCII whitespace or controls."},"role":{"enum":["member","admin"]}}}));
    schemas.insert("ServerInvitationAccept".into(), json!({"type":"object","additionalProperties":false,"required":["token"],"properties":{"token":{"type":"string","description":"Exactly 69 UTF-8 bytes."},"name":{"description":"New users require a nonblank string of at most 256 UTF-8 bytes. Ignored for authenticated users."},"password":{"description":"New users require a string of 8–1024 UTF-8 bytes. Ignored for authenticated users."}}}));
    schemas.insert("ServerInvitationError".into(), json!({"type":"object","required":["error"],"properties":{"error":{"type":"object","required":["code","message"],"properties":{"code":{"type":"string"},"message":{"const":"Invitation request could not be completed"}}}}}));
    let user = json!([{"ServerSessionCookie":[]},{"ServerSecureSessionCookie":[]},{"ServerUserBearer":[]}]);
    for (path, method, id, request, response, statuses, description, anonymous) in [
        (
            "/api/v1/tenants/{tenantId}/invitations",
            "get",
            "listServerInvitations",
            None,
            json!({"type":"object","required":["invitations"],"properties":{"invitations":{"type":"array","items":{"$ref":"#/components/schemas/ServerInvitation"}}}}),
            vec!["401", "403", "503"],
            "Tenant owner or admin.",
            false,
        ),
        (
            "/api/v1/tenants/{tenantId}/invitations",
            "post",
            "createServerInvitation",
            Some("ServerInvitationCreate"),
            json!({"type":"object","required":["invitation","acceptLink"],"properties":{"invitation":{"$ref":"#/components/schemas/ServerInvitation"},"acceptLink":{"type":"string"}}}),
            vec!["400", "401", "403", "409", "503"],
            "Tenant owner or admin; exactly one trusted Origin and Idempotency-Key. Same request replays the same link until its original expiry; the link contains a secret.",
            false,
        ),
        (
            "/api/v1/tenants/{tenantId}/invitations/{invitationId}",
            "delete",
            "revokeServerInvitation",
            None,
            json!({"type":"object","required":["revoked"],"properties":{"revoked":{"const":true}}}),
            vec!["400", "401", "403", "404", "409", "503"],
            "Tenant owner or admin; exactly one trusted Origin.",
            false,
        ),
        (
            "/api/v1/invitations/accept",
            "post",
            "acceptServerInvitation",
            Some("ServerInvitationAccept"),
            json!({"type":"object","required":["accepted","tenantId","requiresLogin"],"properties":{"accepted":{"const":true},"tenantId":{"type":"string"},"requiresLogin":{"const":true}}}),
            vec!["400", "401", "403", "409", "503"],
            "Exactly one trusted Origin. Anonymous signup is permitted for an invited new user; existing users must authenticate with the matching email.",
            true,
        ),
    ] {
        let mut op = json!({"operationId":id,"x-pharos-role":"server","x-pharos-schema-status":"incomplete","security":if anonymous {json!([{}, {"ServerSessionCookie":[]},{"ServerSecureSessionCookie":[]},{"ServerUserBearer":[]}])} else {user.clone()},"description":description,"responses":{"200":{"description":"Success","content":{"application/json":{"schema":response}}}}});
        for status in statuses {
            let codes = match status {
                "400" => json!(["invalidRequest", "invitationInvalid"]),
                "401" => json!(["unauthorized", "invitationAuthenticationRequired"]),
                "403" => json!(["forbidden", "invitationEmailMismatch"]),
                "404" => json!(["invitationInvalid"]),
                "409" => json!([
                    "invitationAcceptanceInProgress",
                    "invitationRevoked",
                    "invitationConsumed",
                    "invitationExpired",
                    "conflict"
                ]),
                _ => json!(["unavailable", "uncertain"]),
            };
            op["responses"][status] = json!({"description":"Request rejected","content":{"application/json":{"schema":{"allOf":[{"$ref":"#/components/schemas/ServerInvitationError"},{"properties":{"error":{"properties":{"code":{"enum":codes}}}}}]}}}});
        }
        if path.contains('{') {
            op["responses"]["400"]["description"] =
                json!("Invalid request or Axum path extraction rejection");
            op["responses"]["400"]["content"]["text/plain"] = json!({"schema":{"type":"string"}});
        }
        for (status, r) in op["responses"].as_object_mut().unwrap() {
            r["headers"] = json!({"Cache-Control":{"required":status!="400","schema":{"const":"no-store"},"description":"Handler responses use no-store; framework path rejection may omit it."}});
        }
        if let Some(request) = request {
            op["requestBody"] = json!({"required":true,"description":"application/json; body limit 16384 bytes.","content":{"application/json":{"schema":{"$ref":format!("#/components/schemas/{request}")}}}});
        }
        if method != "get" {
            op["parameters"] = json!([{"name":"Origin","in":"header","required":true,"schema":{"type":"string"},"description":"Exactly one trusted Origin."}]);
        }
        if path == "/api/v1/tenants/{tenantId}/invitations" && method == "post" {
            op["parameters"].as_array_mut().unwrap().push(json!({"name":"Idempotency-Key","in":"header","required":true,"schema":{"type":"string","minLength":1,"maxLength":200}}));
        }
        doc["paths"][path][method] = op;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn installs_admin_and_anonymous_invitation_operations() {
        let mut doc = json!({"components":{"schemas":{}},"paths":{}});
        install(&mut doc);
        assert_eq!(
            doc["components"]["schemas"]["ServerInvitationCreate"]["additionalProperties"],
            false
        );
        assert_eq!(
            doc["paths"]["/api/v1/invitations/accept"]["post"]["security"][0],
            json!({})
        );
        assert_eq!(
            doc["paths"]["/api/v1/tenants/{tenantId}/invitations"]["post"]["responses"]["200"]["headers"]
                ["Cache-Control"]["schema"]["const"],
            "no-store"
        );
    }
}
