use pharos_iroh::{EndpointAddr, PeerDial, SecretKey};

#[test]
fn routing_hints_cannot_replace_the_selected_authenticated_peer() {
    let selected = SecretKey::from_bytes(&[1; 32]).public();
    let other = SecretKey::from_bytes(&[2; 32]).public();
    let peer = PeerDial {
        endpoint_id: selected,
        addr: Some(EndpointAddr::new(other)),
        tcp_address: None,
    };
    assert!(
        peer.validated_addr().is_err(),
        "a stored address must not dial another owner"
    );
}

#[test]
fn matching_hints_and_id_only_discovery_keep_the_selected_peer() {
    let selected = SecretKey::from_bytes(&[1; 32]).public();
    for addr in [None, Some(EndpointAddr::new(selected))] {
        let peer = PeerDial {
            endpoint_id: selected,
            addr,
            tcp_address: None,
        };
        assert_eq!(peer.validated_addr().unwrap().id, selected);
    }
}
