//! Organization-to-tenant provisioning; pending source-bound HTTP comparison.
use serde_json::{Value, json};

pub(super) fn install(doc: &mut Value) {
    let schemas = doc["components"]["schemas"].as_object_mut().unwrap();
    schemas.insert("ServerProvisionedTenant".into(),json!({"type":"object","required":["tenantId","orgId"],"properties":{"tenantId":{"type":"string"},"orgId":{"type":"string"}}}));
    schemas.insert("ServerProvisionTenantError".into(),json!({"type":"object","required":["error"],"properties":{"error":{"type":"object","required":["code","message"],"properties":{"code":{"enum":["unauthorized","forbidden","unavailable","invalidRequest","conflict","uncertain"]},"message":{"const":"Request rejected"}}}}}));
    let mut op = json!({"operationId":"provisionOrganizationTenant","x-pharos-role":"server","x-pharos-schema-status":"incomplete","description":"Exactly one trusted Origin and a current authenticated organization owner or admin are required. A single Idempotency-Key is required; same key and organization recover the canonical result, and changed input conflicts. No request body is read. User bearer availability follows the configured session authenticator; Node credentials do not confer User authority.","security":[{"ServerSessionCookie":[]},{"ServerSecureSessionCookie":[]},{"ServerUserBearer":[]}],"parameters":[{"name":"Origin","in":"header","required":true,"schema":{"type":"string"},"description":"Exactly one configured Origin."}],"responses":{"200":{"description":"Existing or newly provisioned tenant","content":{"application/json":{"schema":{"$ref":"#/components/schemas/ServerProvisionedTenant"}}}}}});
    for (status, code) in [
        ("401", "unauthorized"),
        ("403", "forbidden"),
        ("409", "conflict"),
    ] {
        op["responses"][status] = json!({"description":"Request rejected","content":{"application/json":{"schema":{"allOf":[{"$ref":"#/components/schemas/ServerProvisionTenantError"},{"properties":{"error":{"properties":{"code":{"const":code}}}}}]}}}});
    }
    op["responses"]["400"] = json!({"description":"Invalid request or framework rejection","content":{"application/json":{"schema":{"allOf":[{"$ref":"#/components/schemas/ServerProvisionTenantError"},{"properties":{"error":{"properties":{"code":{"const":"invalidRequest"}}}}}]}},"text/plain":{"schema":{"type":"string"}}}});
    op["responses"]["503"] = json!({"description":"Unavailable or outcome unknown","content":{"application/json":{"schema":{"allOf":[{"$ref":"#/components/schemas/ServerProvisionTenantError"},{"properties":{"error":{"properties":{"code":{"enum":["unavailable","uncertain"]}}}}}]}}}});
    for (status, r) in op["responses"].as_object_mut().unwrap() {
        r["headers"] = json!({"Cache-Control":{"required":status!="400","schema":{"const":"no-store"},"description":"Handler responses use no-store; framework rejection may omit it."}});
    }
    op["parameters"].as_array_mut().unwrap().push(json!({"name":"Idempotency-Key","in":"header","required":true,"schema":{"type":"string","minLength":1,"maxLength":200}}));
    doc["paths"]["/api/v1/organizations/{organizationId}/tenant"]["post"] = op;
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn provisioning_does_not_claim_a_request_body() {
        let mut doc = json!({"components":{"schemas":{}},"paths":{}});
        install(&mut doc);
        let op = &doc["paths"]["/api/v1/organizations/{organizationId}/tenant"]["post"];
        assert!(op.get("requestBody").is_none());
        assert_eq!(
            op["responses"]["200"]["headers"]["Cache-Control"]["schema"]["const"],
            "no-store"
        );
    }
}
