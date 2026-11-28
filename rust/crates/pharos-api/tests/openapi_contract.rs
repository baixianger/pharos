use pharos_api::{HealthResponse, OpenApiAuthProfile, openapi_json, openapi_json_for_profile};
use serde_json::Value;
use std::collections::BTreeSet;

#[test]
fn exported_contract_matches_generator() {
    let published: Value =
        serde_json::from_str(include_str!("../../../../contracts/openapi/current.json"))
            .expect("exported OpenAPI must be valid JSON");
    assert_eq!(published, openapi_json(), "regenerate the OpenAPI artifact");
}

#[test]
fn protected_export_matches_generator_and_profile_security() {
    let published: Value =
        serde_json::from_str(include_str!("../../../../contracts/openapi/protected.json")).unwrap();
    assert_eq!(
        published,
        openapi_json_for_profile(OpenApiAuthProfile::Protected)
    );
    let bare = openapi_json_for_profile(OpenApiAuthProfile::Bare);
    for (path, method) in [
        ("/api/v1/channels/{channelId}/kanban", "get"),
        ("/api/v1/channels/{channelId}/kanban", "post"),
        ("/api/v1/channels/{channelId}/kanban/{cardId}", "patch"),
        ("/api/v1/channels/{channelId}/kanban/{cardId}", "delete"),
    ] {
        assert_eq!(
            bare["paths"][path][method]["security"],
            serde_json::json!([])
        );
        assert_eq!(
            published["paths"][path][method]["security"],
            serde_json::json!([{"PharosOwnerBearer":[]},{"PharosOwnerQueryToken":[]}])
        );
    }
}

#[test]
fn health_wire_fields_match_published_schema() {
    let document = openapi_json();
    let wire = serde_json::to_value(HealthResponse::ok_meshd()).unwrap();
    let properties = document["components"]["schemas"]["HealthResponse"]["properties"]
        .as_object()
        .unwrap();
    assert_eq!(
        wire.as_object().unwrap().keys().collect::<BTreeSet<_>>(),
        properties.keys().collect::<BTreeSet<_>>()
    );
    for (key, value) in wire.as_object().unwrap() {
        match properties[key]["type"].as_str().unwrap() {
            "boolean" => assert!(value.is_boolean()),
            "string" => assert!(value.is_string()),
            other => panic!("unverified wire type: {other}"),
        }
    }
}

#[test]
fn generated_operation_ids_are_readable_and_stable() {
    let doc = openapi_json();
    assert_eq!(
        doc["paths"]["/api/v1/channels/{channelId}/messages"]["get"]["operationId"],
        "getApiV1ChannelsByChannelIdMessages"
    );
    assert_eq!(doc["paths"]["/health"]["get"]["operationId"], "health");
}
