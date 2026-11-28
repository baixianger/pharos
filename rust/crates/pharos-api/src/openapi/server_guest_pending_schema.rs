//! Feature-gated Guest invitation withdrawal and decline; awaiting HTTP acceptance.
use serde_json::{Value, json};

pub(super) fn install(doc: &mut Value) {
    let operations = [
        (
            "/api/v1/tenants/{host}/guest-invitations/{invite}/revoke",
            "revokeAgentGuestInvitation",
            "revoked",
        ),
        (
            "/api/v1/guest-invitations/{host}/{invite}/decline",
            "declineAgentGuestInvitation",
            "declined",
        ),
        (
            "/api/v1/tenants/{host}/human-guest-invitations/{invite}/revoke",
            "revokeHumanGuestInvitation",
            "revoked",
        ),
        (
            "/api/v1/human-guest-invitations/{host}/{invite}/decline",
            "declineHumanGuestInvitation",
            "declined",
        ),
    ];
    for (path, id, field) in operations {
        let mut op = json!({"operationId":id,"x-pharos-role":"server","x-pharos-schema-status":"incomplete",
            "description":"Available only when Guest Channels are enabled. A current User cookie session is required; Authorization headers are rejected. A revoke requires host membership; decline requires the invited identity and current issuer membership. The handler validates the Idempotency-Key but does not read a request body.",
            "security":[{"ServerSessionCookie":[]},{"ServerSecureSessionCookie":[]}],
            "parameters":[{"name":"Origin","in":"header","required":true,"schema":{"type":"string"},"description":"Exactly one trusted Origin."},{"name":"Idempotency-Key","in":"header","required":true,"schema":{"type":"string","minLength":1,"maxLength":128,"pattern":"^[A-Za-z0-9_.~-]+$","not":{"enum":[".",".."]}},"description":"Exactly one URL-unreserved ASCII value. The handler validates this key; this route does not expose a key-scoped receipt."}],
            "responses":{"200":{"description":"Invitation updated","content":{"application/json":{"schema":{"type":"object","required":[field],"properties":{(field):{"const":true}}}}}}}});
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
        op["responses"]["400"]["content"]["text/plain"] =
            json!({"schema":{"type":"string","description":"Path extraction rejection."}});
        for (code, response) in op["responses"].as_object_mut().unwrap() {
            response["headers"] = json!({"Cache-Control":{"required":code!="400","schema":{"const":"no-store"},"description":"Handler responses use no-store; framework rejection may omit it."}});
        }
        doc["paths"][path]["post"] = op;
    }
}
