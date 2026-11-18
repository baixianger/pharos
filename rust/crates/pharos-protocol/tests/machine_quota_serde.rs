use pharos_protocol::session_intent::{MachineProviderUsage, MachineUsageWindow};
use serde_json::{json, to_value};

#[test]
fn unlimited_quota_does_not_invent_a_percentage() {
    let window: MachineUsageWindow = serde_json::from_value(json!({
        "label":"Unlimited", "unlimited":true
    }))
    .unwrap();
    let value = to_value(window).unwrap();
    assert_eq!(value["unlimited"], true);
    assert!(value.get("usedPercent").is_none());
}

#[test]
fn counted_quota_and_unknown_account_session_count_survive_roundtrip() {
    let provider: MachineProviderUsage = serde_json::from_value(json!({
        "id":"account", "name":"Quota account", "provider":"codex", "quotaKind":"balance",
        "balance":"$12.00", "installed":false, "loggedIn":true, "status":"stale",
        "windows":[{"label":"credits", "usedAmount":12.5, "limitAmount":100.0,"unit":"credits"}]
    }))
    .unwrap();
    let value = to_value(provider).unwrap();
    assert_eq!(value["provider"], "codex");
    assert_eq!(value["quotaKind"], "balance");
    assert_eq!(value["balance"], "$12.00");
    assert_eq!(value["windows"][0]["usedAmount"], 12.5);
    assert_eq!(value["windows"][0]["unit"], "credits");
    assert!(value.get("sessionCount").is_none());
}

#[test]
fn existing_percentage_and_observed_session_count_stay_numeric() {
    let provider: MachineProviderUsage = serde_json::from_value(json!({
        "id":"codex", "name":"Codex", "installed":true, "loggedIn":true, "status":"connected",
        "sessionCount":3,"windows":[{"label":"5h","usedPercent":25.0}]
    }))
    .unwrap();
    let value = to_value(provider).unwrap();
    assert_eq!(value["windows"][0]["usedPercent"], 25.0);
    assert_eq!(value["sessionCount"], 3);
}
