//! Print the same document served by /openapi.json, without starting a daemon.
fn main() {
    if std::env::args().nth(1).as_deref() == Some("server") {
        println!(
            "{}",
            serde_json::to_string_pretty(&pharos_api::server_openapi_json()).unwrap()
        );
        return;
    }
    let profile = match std::env::args().nth(1).as_deref() {
        None | Some("bare") => pharos_api::OpenApiAuthProfile::Bare,
        Some("protected") => pharos_api::OpenApiAuthProfile::Protected,
        Some(other) => panic!("unknown OpenAPI auth profile: {other}"),
    };
    println!(
        "{}",
        serde_json::to_string_pretty(&pharos_api::openapi_json_for_profile(profile)).unwrap()
    );
}
