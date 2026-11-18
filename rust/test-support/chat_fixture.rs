// Test scenario labels are resolved only here. Production store operations
// receive the returned immutable, tagged identity, never a display title.
pub fn channel_scope(
    store: &pharos_chat::SqliteChatStore,
    scenario: &str,
) -> pharos_chat::ConversationRef {
    use pharos_chat::ChatService;
    let channels = store.list_channels().unwrap();
    let channel = channels
        .iter()
        .find(|channel| channel.channel_id == scenario)
        .or_else(|| {
            let mut matching = channels.iter().filter(|channel| channel.title == scenario);
            let first = matching.next();
            assert!(matching.next().is_none(), "ambiguous test scenario label");
            first
        })
        .expect("test must create its Channel before resolving the scenario");
    pharos_chat::ConversationRef::channel(&channel.channel_id)
}

#[allow(dead_code)] // Shared by suites that also create scenarios through HTTP.
pub fn create_scenario(
    store: &pharos_chat::SqliteChatStore,
    title: &str,
) -> Result<String, pharos_chat::ChatError> {
    use pharos_chat::ChatService;
    Ok(store
        .create_channel(title, &[], &[], &format!("fixture/{title}"))?
        .channel_id)
}

#[allow(dead_code)]
pub fn enroll_scenario(
    store: &pharos_chat::SqliteChatStore,
    title: &str,
    member: &str,
    nick: &str,
) -> Result<(), pharos_chat::ChatError> {
    let channel = create_scenario(store, title)?;
    if member != "human" {
        store.enroll_chat_member(
            &pharos_chat::ConversationRef::channel(channel),
            member,
            nick,
            None,
        )?;
    }
    Ok(())
}
