use pharos_api::{OpenApiAuthProfile, openapi_json_for_profile, server_openapi_json};
use serde_json::{Value, json};

#[test]
fn server_profile_is_separate_and_scoped() {
    let doc = server_openapi_json();
    assert_eq!(doc["x-pharos-role"], "server");
    assert_eq!(doc["x-pharos-coverage"], "partial");
    let paths = doc["paths"].as_object().unwrap();
    assert!(paths.contains_key("/api/v1/tenants/{tenantId}/invitations"));
    assert!(paths.contains_key("/api/v1/tenants/{tenantId}/tasks/{threadId}"));
    assert!(paths.contains_key("/api/v1/tenants/{tenantId}/channels/{channelId}/messages"));
    assert!(paths.contains_key("/api/v1/tenants/{tenantId}/channels/{channelId}/human-requests"));
    assert!(paths.contains_key("/api/v1/organizations/{organizationId}/tenant"));
    for path in [
        "/api/v1/me",
        "/api/v1/tenants",
        "/api/v1/tenants/{tenantId}",
    ] {
        assert_eq!(doc["paths"][path]["get"]["x-pharos-role"], "server");
        assert_eq!(
            doc["paths"][path]["get"]["x-pharos-schema-status"],
            "incomplete"
        );
        for status in ["200", "401", "403", "503"] {
            assert!(doc["paths"][path]["get"]["responses"][status].is_object());
        }
        for profile in [OpenApiAuthProfile::Bare, OpenApiAuthProfile::Protected] {
            assert!(
                openapi_json_for_profile(profile)["paths"]
                    .get(path)
                    .is_none()
            );
        }
    }
    assert_eq!(
        doc["paths"]["/api/v1/tenants/{tenantId}"]["get"]["parameters"][0]["name"],
        "tenantId"
    );
}

#[test]
fn server_snapshot_and_security_match_the_scoped_contract() {
    let doc = server_openapi_json();
    let published: Value = serde_json::from_str(include_str!("../../../../contracts/openapi/server.json")).unwrap();
    assert_eq!(published, doc, "regenerate the Server snapshot");
    let node = "/api/v1/tenants/{tenantId}/nodes/me";
    assert_eq!(doc["paths"][node]["get"]["security"], json!([{"NodeCredential": []}]));
    let projects = "/api/v1/tenants/{tenantId}/projects";
    let user_security = &doc["paths"][projects]["post"]["security"];
    assert_eq!(user_security, &json!([{"ServerSessionCookie":[]},{"ServerSecureSessionCookie":[]},{"ServerUserBearer":[]}]));
    assert!(!user_security.to_string().contains("NodeCredential"));
    for (path, method) in [(projects, "post"), ("/api/v1/tenants/{tenantId}/nodes/challenges", "post")] {
        assert!(doc["paths"][path][method]["description"].as_str().unwrap().contains("Origin"));
        assert!(doc["paths"][path][method]["responses"]["403"].is_object());
        assert!(doc["paths"][path][method]["responses"]["422"].is_null(), "handler maps invalid JSON to 400, not 422");
    }
}

#[test]
fn request_schemas_and_dtos_reject_missing_and_extra_fields() {
    use pharos_api::tenant_project::{CreateTenantProject, TenantProjectLocation};
    let doc = server_openapi_json();
    let create = &doc["components"]["schemas"]["CreateTenantProject"];
    assert_eq!(create["required"], json!(["name", "location"]));
    assert_eq!(create["additionalProperties"], false);
    let location = &doc["components"]["schemas"]["TenantProjectLocation"];
    assert_eq!(location["required"], json!(["hostId", "path"]));
    assert_eq!(location["additionalProperties"], false);
    assert!(serde_json::from_value::<CreateTenantProject>(json!({"name":"demo"})).is_err());
    assert!(serde_json::from_value::<CreateTenantProject>(json!({"name":"demo","location":{"hostId":"h","path":"/a"},"extra":true})).is_err());
    assert!(serde_json::from_value::<TenantProjectLocation>(json!({"hostId":"h","path":"/a","extra":true})).is_err());
    assert!(serde_json::from_value::<CreateTenantProject>(json!({"name":"demo","location":{"hostId":"h","path":"/a"}})).is_ok());
    let challenge = &doc["paths"]["/api/v1/tenants/{tenantId}/nodes/challenges"]["post"]["requestBody"]["content"]["application/json"]["schema"];
    assert_eq!(challenge["maxProperties"], 0);
    let enroll = &doc["components"]["schemas"]["NodeEnrollRequest"];
    assert_eq!(enroll["required"], json!(["proof", "signature"]));
    assert_eq!(enroll["additionalProperties"], false);
}
