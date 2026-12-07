//! Server role read contracts; session security is pending runtime verification.
use serde_json::{Value, json};
pub(super) fn install(doc: &mut Value) {
    let schemas = doc["components"]["schemas"]
        .as_object_mut()
        .expect("schemas");
    schemas.insert(
        "ServerPrincipal".into(),
        json!({"type":"object","required":["id"],"properties":{"id":{"type":"string"},"displayName":{"type":"string"}}}),
    );
    schemas.insert("ServerTenant".into(), json!({"type":"object","required":["tenantId","orgId"],"properties":{"tenantId":{"type":"string"},"orgId":{"type":"string"}}}));
    schemas.insert("ServerTenantList".into(), json!({"type":"object","required":["tenants"],"properties":{"tenants":{"type":"array","items":{"$ref":"#/components/schemas/ServerTenant"}}}}));
    schemas.insert("ServerReadError".into(), json!({"type":"object","required":["error","contractsVersion"],"properties":{"contractsVersion":{"type":"string"},"error":{"type":"object","required":["code","message"],"properties":{"code":{"enum":["unauthorized","invalidRequest","forbidden","unavailable"]},"message":{"type":"string"}}}}}));
    doc["components"]["securitySchemes"]["ServerSessionCookie"] = json!({"type":"apiKey","in":"cookie","name":"better-auth.session_token","description":"Verified loopback HTTP fixture configuration. Better Auth may use a different cookie name and Secure attribute for HTTPS or custom configuration."});
    doc["components"]["securitySchemes"]["ServerSecureSessionCookie"] = json!({"type":"apiKey","in":"cookie","name":"__Secure-better-auth.session_token","description":"HTTPS Server cookie; exact attributes depend on configured framework policy."});
    doc["components"]["securitySchemes"]["ServerUserBearer"] = json!({"type":"http","scheme":"bearer","description":"Framework user session token (including device flow); machine credentials are separate and do not authorize user routes. Pending full device flow validation."});
    for (path, id, response) in [
        ("/api/v1/me", "serverCurrentPrincipal", "ServerPrincipal"),
        (
            "/api/v1/tenants",
            "serverAccessibleTenants",
            "ServerTenantList",
        ),
        ("/api/v1/tenants/{tenantId}", "serverTenant", "ServerTenant"),
    ] {
        doc["paths"][path] = json!({"get":{"operationId":id,"x-pharos-role":"server","x-pharos-schema-status":"incomplete","description":"Server role, verified loopback fixture profile. Each tenant access consults current membership; authentication configuration and cookie names may differ in other deployments.","responses":{
            "200":{"description":"Authorized read","content":{"application/json":{"schema":{"$ref":format!("#/components/schemas/{response}")}}}},
            "401":{"description":"Unauthenticated","content":{"application/json":{"schema":{"$ref":"#/components/schemas/ServerReadError"}}}},
            "403":{"description":"Access denied","content":{"application/json":{"schema":{"$ref":"#/components/schemas/ServerReadError"}}}},
            "503":{"description":"Authority unavailable","content":{"application/json":{"schema":{"$ref":"#/components/schemas/ServerReadError"}}}}
        }}});
        doc["paths"][path]["get"]["security"] = json!([{ "ServerSessionCookie": [] }, { "ServerSecureSessionCookie": [] }, { "ServerUserBearer": [] }]);
        for status in ["200", "401", "403", "503"] {
            doc["paths"][path]["get"]["responses"][status]["headers"] = json!({"Cache-Control":{"required":true,"schema":{"type":"string","const":"no-store"}}});
        }
        for (status, code) in [
            ("401", "unauthorized"),
            ("403", "forbidden"),
            ("503", "unavailable"),
        ] {
            doc["paths"][path]["get"]["responses"][status]["content"]["application/json"]["schema"] = json!({"allOf":[{"$ref":"#/components/schemas/ServerReadError"},{"type":"object","properties":{"error":{"type":"object","properties":{"code":{"const":code}}}}}]});
        }
        doc["paths"][path]["get"]["responses"]["400"] = json!({"description":"Ambiguous authentication (Cookie and Authorization) returns JSON invalidRequest with no-store; invalid UTF-8 path rejection is text/plain without the handler header.","content":{"application/json":{"schema":{"$ref":"#/components/schemas/ServerReadError"}}}});
        doc["paths"][path]["get"]["responses"]["400"]["headers"] = json!({"Cache-Control":{"required":false,"schema":{"type":"string","const":"no-store"}}});
        if path.ends_with("{tenantId}") {
            doc["paths"][path]["get"]["responses"]["400"]["content"]["text/plain"] =
                json!({"schema":{"type":"string"}});
        }
    }
}
