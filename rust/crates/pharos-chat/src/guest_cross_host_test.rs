//! Cross-host discovery ID collision regression; included only in test builds.
use crate::{
    SqliteChatStore,
    guest_channel::{GuestDiscoveryEvent, GuestIdentity, GuestInvite},
};
#[test]
fn identical_event_ids_from_distinct_hosts_do_not_collide() {
    let dir = tempfile::tempdir().unwrap();
    let store = SqliteChatStore::initialize_tenant(&dir.path().join("b"), "home-b").unwrap();
    let identity = GuestIdentity {
        home_tenant_id: "home-b".into(),
        agent_id: "agent".into(),
        owner_principal_id: "owner".into(),
        owner_membership_id: "member".into(),
    };
    let event = |host: &str, id: &str| {
        let invite = GuestInvite {
            id: id.into(),
            channel_id: "channel".into(),
            issuer_principal_id: "issuer".into(),
            issuer_membership_id: "issuer-member".into(),
            identity: identity.clone(),
            read: true,
            post: false,
            expires_at: i64::MAX,
            history_mode: "all".into(),
            status: "pending".into(),
        };
        GuestDiscoveryEvent {
            sequence: 1,
            event_id: "same-event-id".into(),
            host_tenant_id: host.into(),
            home_tenant_id: "home-b".into(),
            subject_kind: "agent".into(),
            invite_id: id.into(),
            revision: 1,
            kind: "invited".into(),
            payload: serde_json::to_string(&invite).unwrap(),
        }
    };
    let a = event("host-a", "invite-a");
    let c = event("host-c", "invite-c");
    store.guest_apply_discovery("host-a", &a).unwrap();
    store.guest_apply_discovery("host-c", &c).unwrap();
    store.guest_apply_discovery("host-a", &a).unwrap();
    let page = store
        .guest_discovery_for_identity(&identity, None, 10)
        .unwrap();
    assert_eq!(page.items.len(), 2);
    assert!(page.items.iter().any(|i| i.host_tenant_id == "host-a"));
    assert!(page.items.iter().any(|i| i.host_tenant_id == "host-c"));
    let mut altered = a.clone();
    altered.payload.push(' ');
    assert!(store.guest_apply_discovery("host-a", &altered).is_err());
}
