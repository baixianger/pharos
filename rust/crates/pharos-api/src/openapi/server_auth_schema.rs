//! Curated Pharos consumers of the pinned BetterAuth integration.
use serde_json::{json, Value};

pub(super) fn install(doc: &mut Value) {
    let session_security = json!([{"ServerSessionCookie":[]},{"ServerSecureSessionCookie":[]},{"ServerUserBearer":[]}]);
    let object = json!({"type":"object"});
    let string = json!({"type":"string"});
    let entries = [
        (
            "/auth/sign-in/email",
            "post",
            "hostedAuthSignInEmail",
            json!([]),
            json!({"type":"object","required":["email","password"],"properties":{"email":string,"password":{"type":"string","format":"password","writeOnly":true},"callbackURL":{"type":"string"},"rememberMe":{"type":"boolean"}}}),
            json!({"type":"object","required":["redirect","user"],"properties":{"redirect":{"type":"boolean"},"user":{"type":"object"},"token":{"type":"string"},"url":{"type":"string"}}}),
        ),
        (
            "/auth/get-session",
            "get",
            "hostedAuthGetSession",
            json!([]),
            Value::Null,
            json!({"oneOf":[{"type":"null"},{"type":"object","required":["session","user"],"properties":{"session":{"type":"object"},"user":{"type":"object"}}}]}),
        ),
        (
            "/auth/organization/list",
            "get",
            "hostedAuthListOrganizations",
            session_security.clone(),
            Value::Null,
            json!({"type":"array","items":{"type":"object","required":["id","name","slug"],"properties":{"id":{"type":"string"},"name":{"type":"string"},"slug":{"type":"string"}}}}),
        ),
        (
            "/auth/sign-out",
            "post",
            "hostedAuthSignOut",
            json!([]),
            Value::Null,
            object.clone(),
        ),
        (
            "/auth/device/code",
            "post",
            "hostedAuthDeviceCode",
            json!([]),
            json!({"type":"object","required":["client_id"],"properties":{"client_id":{"const":"pharos-cli"},"user_id":{"type":"string"},"scope":{"type":"string"}}}),
            json!({"type":"object","required":["device_code","user_code","verification_uri","verification_uri_complete","expires_in","interval"],"properties":{"device_code":{"type":"string"},"user_code":{"type":"string"},"verification_uri":{"type":"string"},"verification_uri_complete":{"type":"string"},"expires_in":{"type":"integer"},"interval":{"type":"integer"}}}),
        ),
        (
            "/auth/device/token",
            "post",
            "hostedAuthDeviceToken",
            json!([]),
            json!({"type":"object","required":["grant_type","device_code","client_id"],"properties":{"grant_type":{"const":"urn:ietf:params:oauth:grant-type:device_code"},"device_code":{"type":"string"},"client_id":{"const":"pharos-cli"}}}),
            json!({"type":"object","required":["access_token","token_type","expires_in","scope"],"properties":{"access_token":{"type":"string"},"token_type":{"const":"Bearer"},"expires_in":{"type":"integer"},"scope":{"type":"string"}}}),
        ),
        (
            "/auth/device",
            "get",
            "hostedAuthDeviceClaim",
            json!([]),
            Value::Null,
            json!({"type":"object","required":["user_code","status"],"properties":{"user_code":{"type":"string"},"status":{"type":"string"},"client_id":{"type":["string","null"]},"scope":{"type":["string","null"]}}}),
        ),
        (
            "/auth/device/approve",
            "post",
            "hostedAuthDeviceApprove",
            session_security,
            json!({"type":"object","required":["userCode"],"properties":{"userCode":{"type":"string"}}}),
            json!({"type":"object","required":["success"],"properties":{"success":{"const":true}}}),
        ),
    ];
    let user = json!({"type":"object","required":["id","name","email","emailVerified","createdAt","updatedAt"],"properties":{"id":{"type":"string"},"name":{"type":["string","null"]},"email":{"type":["string","null"]},"emailVerified":{"type":"boolean"},"image":{"type":["string","null"]},"createdAt":{"type":"string","format":"date-time"},"updatedAt":{"type":"string","format":"date-time"}}});
    let session = json!({"type":"object","required":["id","token","expiresAt","createdAt","updatedAt","userId"],"properties":{"id":{"type":"string"},"token":{"type":"string"},"expiresAt":{"type":"string","format":"date-time"},"createdAt":{"type":"string","format":"date-time"},"updatedAt":{"type":"string","format":"date-time"},"userId":{"type":"string"},"ipAddress":{"type":["string","null"]},"userAgent":{"type":["string","null"]},"activeOrganizationId":{"type":["string","null"]},"activeTeamId":{"type":["string","null"]}}});
    let oauth_error = json!({"type":"object","required":["error","error_description"],"properties":{"error":{"type":"string"},"error_description":{"type":"string"}}});
    let auth_error = json!({"type":"object","required":["message"],"properties":{"code":{"type":"string"},"message":{"type":"string"}}});
    for (path, method, id, security, request, response) in entries {
        let mut op = json!({"operationId":id,"x-pharos-role":"server","x-pharos-schema-status":"incomplete","security":security,"description":"Pinned BetterAuth integration. Cookie, bearer, origin, failure and header behavior must be verified on the configured Host; do not log credentials or device codes.","responses":{"200":{"description":"Successful response; secret fields must be handled as credentials.","content":{"application/json":{"schema":response}}},"default":{"description":"Framework or Host rejection; exact wire envelope is not yet verified."}}});
        if path == "/auth/sign-in/email" {
            op["responses"]["200"]["content"]["application/json"]["schema"]["properties"]["user"] =
                user.clone();
        }
        if path == "/auth/get-session" {
            op["responses"]["200"]["content"]["application/json"]["schema"]["oneOf"][1]
                ["properties"]["user"] = user.clone();
            op["responses"]["200"]["content"]["application/json"]["schema"]["oneOf"][1]
                ["properties"]["session"] = session.clone();
        }
        if path == "/auth/sign-out" {
            op["responses"]["200"]["content"]["application/json"]["schema"] = json!({"type":"object","required":["success"],"properties":{"success":{"const":true}}});
            // The pinned framework accepts an absent body or an object with these
            // optional non-null fields; additional fields are ignored.
            op["requestBody"] = json!({"required":false,"content":{"application/json":{"schema":{"type":"object","properties":{"callbackURL":{"type":"string"},"disableRedirect":{"type":"boolean"},"state":{"type":"string"}}}}}});
            op["responses"]["400"] = json!({"description":"Framework request validation rejected the body; exact error variants require Host wire verification.","content":{"application/json":{"schema":auth_error}}});
        }
        if path == "/auth/organization/list" {
            op["responses"]["401"] = json!({"description":"No authenticated session","content":{"application/json":{"schema":auth_error}}});
        }
        if path == "/auth/sign-in/email" {
            op["responses"]["400"] = json!({"description":"Bad request, including request validation failure; other 400 paths may have additional error codes.","content":{"application/json":{"schema":auth_error}}});
            op["responses"]["403"] = json!({"description":"Untrusted Origin rejected","content":{"application/json":{"schema":auth_error}}});
            op["responses"]["401"] = json!({"description":"Invalid credentials","content":{"application/json":{"schema":auth_error}}});
        }
        if path == "/auth/device/code"
            || path == "/auth/device/token"
            || path == "/auth/device"
            || path == "/auth/device/approve"
        {
            op["responses"]["400"] = json!({"description":"Invalid, pending, expired or already processed request; validation failures may use a framework error envelope.","content":{"application/json":{"schema":{"oneOf":[oauth_error,auth_error]}}}});
        }
        if path == "/auth/device/approve" {
            for status in ["401", "403"] {
                op["responses"][status] = json!({"description":"Authentication or claimed-principal authorization rejected.","content":{"application/json":{"schema":oauth_error}}});
            }
        }
        if !request.is_null() {
            op["requestBody"] =
                json!({"required":true,"content":{"application/json":{"schema":request}}});
        }
        if path == "/auth/device/code" {
            op["requestBody"]["content"]["application/x-www-form-urlencoded"] =
                op["requestBody"]["content"]["application/json"].clone();
        }
        if path == "/auth/device" {
            op["parameters"] = json!([{"name":"user_code","in":"query","required":true,"schema":{"type":"string"},"description":"Valid code can be viewed without a session; a signed-in session can claim a pending unclaimed code. Do not log."}]);
        }
        doc["paths"][path][method] = op;
    }
}
