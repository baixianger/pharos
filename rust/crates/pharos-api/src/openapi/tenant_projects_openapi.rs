//! Tenant Project contract for the verified Server role.
use serde_json::{Value, json};
pub(super) fn install(doc: &mut Value) {
    let schemas = doc["components"]["schemas"]
        .as_object_mut()
        .expect("schemas");
    schemas.insert("TenantProjectLocation".into(), json!({"type":"object","additionalProperties":false,"required":["hostId","path"],"properties":{"hostId":{"type":"string","minLength":1,"description":"1–256 UTF-8 bytes; non-blank, no control characters. Unverified metadata; no execution authority."},"path":{"type":"string","minLength":1,"description":"1–4096 UTF-8 bytes, absolute POSIX path; no control characters, repeated separators, dot segments, or non-root trailing slash. No filesystem canonicalization."}}}));
    schemas.insert("TenantProject".into(), json!({"type":"object","required":["projectId","name","locations"],"properties":{"projectId":{"type":"string"},"name":{"type":"string"},"locations":{"type":"array","items":{"$ref":"#/components/schemas/TenantProjectLocation"}}}}));
    schemas.insert("TenantProjectList".into(), json!({"type":"object","required":["projects"],"properties":{"projects":{"type":"array","items":{"$ref":"#/components/schemas/TenantProject"}}}}));
    schemas.insert("CreateTenantProject".into(), json!({"type":"object","additionalProperties":false,"required":["name","location"],"properties":{"name":{"type":"string","minLength":1,"description":"1–256 UTF-8 bytes, non-blank, no control characters."},"location":{"$ref":"#/components/schemas/TenantProjectLocation"}}}));
    let projects = "/api/v1/tenants/{tenantId}/projects";
    let locations = "/api/v1/tenants/{tenantId}/projects/{projectId}/locations";
    for (path, method, operation, status, schema, request) in [
        (
            projects,
            "get",
            "listTenantProjects",
            "200",
            "TenantProjectList",
            None,
        ),
        (
            projects,
            "post",
            "createTenantProject",
            "201",
            "TenantProject",
            Some("CreateTenantProject"),
        ),
        (
            locations,
            "put",
            "attachTenantProjectLocation",
            "200",
            "TenantProject",
            Some("TenantProjectLocation"),
        ),
    ] {
        let mut op = json!({"operationId":operation,"x-pharos-role":"server","x-pharos-schema-status":"incomplete","security":[{"ServerSessionCookie":[]},{"ServerSecureSessionCookie":[]},{"ServerUserBearer":[]}],"responses":{(status):{"description":"Project response","content":{"application/json":{"schema":{"$ref":format!("#/components/schemas/{schema}")}}}}}});
        for (code, description) in [
            ("400", "Invalid input"),
            ("401", "Unauthenticated"),
            ("403", "Tenant membership or Origin denied"),
            ("404", "Project not found"),
            ("409", "Location or idempotency conflict"),
            ("503", "Service unavailable"),
        ] {
            op["responses"][code] = json!({"description":description,"content":{"application/json":{"schema":{"$ref":"#/components/schemas/TenantProjectError"}}}});
        }
        if method == "get" {
            op["responses"].as_object_mut().unwrap().remove("404");
            op["responses"].as_object_mut().unwrap().remove("409");
        } else if method == "post" {
            op["responses"].as_object_mut().unwrap().remove("404");
        }
        for (status, response) in op["responses"].as_object_mut().unwrap().iter_mut() {
            if status != "400" {
                response["headers"] = json!({"Cache-Control":{"required":true,"schema":{"type":"string","const":"no-store"}}});
            }
        }
        op["responses"]["400"]["headers"] = json!({"Cache-Control":{"required":false,"description":"no-store on JSON errors; absent on Axum path rejection","schema":{"type":"string","const":"no-store"}}});
        op["responses"]["400"]["description"] = json!(
            "JSON invalidRequest for handler parsing/validation; invalid UTF-8 path parameters are rejected by Axum as text/plain before handler and do not carry the handler no-store header."
        );
        op["responses"]["400"]["content"]["text/plain"] = json!({"schema":{"type":"string"}});
        if let Some(req) = request {
            op["requestBody"] = json!({"required":true,"content":{"application/json":{"schema":{"$ref":format!("#/components/schemas/{req}")}}}});
        }
        if method == "post" {
            op["parameters"] = json!([{"name":"Idempotency-Key","in":"header","required":true,"schema":{"type":"string"},"description":"1–128 UTF-8 bytes; durable, scoped by tenant and trusted principal. Same key and request returns original 201 snapshot; changed request returns 409."}]);
        }
        if method != "get" {
            op["description"] = json!(
                "Requires exactly one trusted Origin header. No Origin, null or untrusted Origin is forbidden. PUT is naturally idempotent."
            );
        }
        doc["paths"][path][method] = op;
    }
    doc["components"]["schemas"]["TenantProjectError"] = json!({"type":"object","required":["error","contractsVersion"],"properties":{"contractsVersion":{"type":"string"},"error":{"type":"object","required":["code","message"],"properties":{"code":{"enum":["unauthorized","forbidden","invalidRequest","notFound","locationConflict","idempotencyConflict","unavailable"]},"message":{"type":"string"}}}}});
}
