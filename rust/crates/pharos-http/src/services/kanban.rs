use super::map_session_error;
use super::{
    ChannelKanbanBoardResponse, ChannelKanbanCardView, CreateChannelKanbanCardRequest,
    UpdateChannelKanbanCardRequest,
};
use async_trait::async_trait;
use pharos_api::PharosApiError;
use pharos_session::{ChannelKanbanCardPatch, LifecycleStore};
use std::sync::Arc;

#[async_trait]
pub trait ChannelKanbanService: Send + Sync {
    async fn list_channel_kanban_cards(
        &self,
        channel_id: &str,
    ) -> Result<ChannelKanbanBoardResponse, PharosApiError>;
    async fn create_channel_kanban_card(
        &self,
        channel_id: &str,
        request: CreateChannelKanbanCardRequest,
    ) -> Result<ChannelKanbanCardView, PharosApiError>;
    async fn update_channel_kanban_card(
        &self,
        channel_id: &str,
        card_id: &str,
        request: UpdateChannelKanbanCardRequest,
    ) -> Result<ChannelKanbanCardView, PharosApiError>;
    async fn delete_channel_kanban_card(
        &self,
        channel_id: &str,
        card_id: &str,
    ) -> Result<ChannelKanbanBoardResponse, PharosApiError>;
}

pub struct LifecycleChannelKanbanService {
    store: Arc<LifecycleStore>,
}
impl LifecycleChannelKanbanService {
    pub fn in_memory() -> Result<Self, pharos_session::SessionError> {
        Ok(Self::new(Arc::new(LifecycleStore::open_in_memory()?)))
    }

    pub fn new(store: Arc<LifecycleStore>) -> Self {
        Self { store }
    }
}
#[async_trait]
impl ChannelKanbanService for LifecycleChannelKanbanService {
    async fn list_channel_kanban_cards(
        &self,
        channel_id: &str,
    ) -> Result<ChannelKanbanBoardResponse, PharosApiError> {
        let store = &self.store;
        let cards = store
            .list_channel_kanban_cards(channel_id)
            .map_err(map_session_error)?
            .into_iter()
            .map(card_from_record)
            .collect();
        Ok(ChannelKanbanBoardResponse {
            channel_id: channel_id.to_owned(),
            cards,
        })
    }

    async fn create_channel_kanban_card(
        &self,
        channel_id: &str,
        request: CreateChannelKanbanCardRequest,
    ) -> Result<ChannelKanbanCardView, PharosApiError> {
        let store = &self.store;
        let record = store
            .create_channel_kanban_card(
                channel_id,
                &request.title,
                request.status.as_deref(),
                request.assignee_member_id.as_deref(),
                request.session_id.as_deref(),
                request.blocker_reason.as_deref(),
            )
            .map_err(map_session_error)?;
        Ok(card_from_record(record))
    }

    async fn update_channel_kanban_card(
        &self,
        channel_id: &str,
        card_id: &str,
        request: UpdateChannelKanbanCardRequest,
    ) -> Result<ChannelKanbanCardView, PharosApiError> {
        let store = &self.store;
        let patch = ChannelKanbanCardPatch {
            title: request.title,
            status: request.status,
            assignee_member_id: normalize_kanban_patch_opt(request.assignee_member_id),
            session_id: normalize_kanban_patch_opt(request.session_id),
            blocker_reason: normalize_kanban_patch_opt(request.blocker_reason),
            position: request.position,
        };
        let Some(record) = store
            .update_channel_kanban_card(channel_id, card_id, patch)
            .map_err(map_session_error)?
        else {
            return Err(PharosApiError::SessionNotFound {
                id: card_id.to_owned(),
            });
        };
        Ok(card_from_record(record))
    }

    async fn delete_channel_kanban_card(
        &self,
        channel_id: &str,
        card_id: &str,
    ) -> Result<ChannelKanbanBoardResponse, PharosApiError> {
        let store = &self.store;
        let deleted = store
            .delete_channel_kanban_card(channel_id, card_id)
            .map_err(map_session_error)?;
        if !deleted {
            return Err(PharosApiError::SessionNotFound {
                id: card_id.to_owned(),
            });
        }
        let cards = store
            .list_channel_kanban_cards(channel_id)
            .map_err(map_session_error)?
            .into_iter()
            .map(card_from_record)
            .collect();
        Ok(ChannelKanbanBoardResponse {
            channel_id: channel_id.to_owned(),
            cards,
        })
    }
}

fn card_from_record(record: pharos_session::ChannelKanbanCardRecord) -> ChannelKanbanCardView {
    ChannelKanbanCardView {
        card_id: record.card_id,
        channel_id: record.channel_id,
        title: record.title,
        status: record.status,
        assignee_member_id: record.assignee_member_id,
        session_id: record.session_id,
        blocker_reason: record.blocker_reason,
        position: record.position,
        created_at_ms: record.created_at_ms,
        updated_at_ms: record.updated_at_ms,
    }
}

fn normalize_kanban_patch_opt(raw: Option<String>) -> Option<Option<String>> {
    raw.map(|value| {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_owned())
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn persists_without_provider_and_preserves_patch_and_channel_boundaries() {
        let dir = tempfile::tempdir().unwrap();
        let lifecycle = Arc::new(LifecycleStore::open_under_data_dir(dir.path()).unwrap());
        let service = LifecycleChannelKanbanService::new(lifecycle);
        let card = service
            .create_channel_kanban_card(
                "channel-a",
                CreateChannelKanbanCardRequest {
                    title: "Existing decision".into(),
                    status: Some("blocked".into()),
                    assignee_member_id: Some("human".into()),
                    session_id: Some("session".into()),
                    blocker_reason: Some("waiting".into()),
                },
            )
            .await
            .unwrap();
        drop(service);
        let service = LifecycleChannelKanbanService::new(Arc::new(
            LifecycleStore::open_under_data_dir(dir.path()).unwrap(),
        ));
        let reopened = service
            .list_channel_kanban_cards("channel-a")
            .await
            .unwrap();
        assert_eq!(reopened.cards, vec![card.clone()]);
        assert!(
            service
                .update_channel_kanban_card(
                    "channel-b",
                    &card.card_id,
                    UpdateChannelKanbanCardRequest::default()
                )
                .await
                .is_err()
        );
        assert!(
            service
                .delete_channel_kanban_card("channel-b", &card.card_id)
                .await
                .is_err()
        );
        let updated = service
            .update_channel_kanban_card(
                "channel-a",
                &card.card_id,
                UpdateChannelKanbanCardRequest {
                    assignee_member_id: Some("  ".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(updated.card_id, card.card_id);
        assert_eq!(updated.assignee_member_id, None);
        assert_eq!(updated.session_id, card.session_id);
        assert_eq!(updated.blocker_reason, card.blocker_reason);
        assert!(
            service
                .delete_channel_kanban_card("channel-a", &card.card_id)
                .await
                .unwrap()
                .cards
                .is_empty()
        );
    }
    #[tokio::test]
    async fn combined_builder_reopens_same_board_without_provider() {
        let dir = tempfile::tempdir().unwrap();
        let options = crate::services::RealOptions::new(dir.path());
        use pharos_chat::ChatService;
        let initialized = crate::services::build_real_app_state(options.clone()).unwrap();
        drop(initialized);
        let mesh_dir = dir.path().join("mesh");
        std::fs::create_dir_all(&mesh_dir).unwrap();
        let chat = crate::SqliteChatStore::open(&mesh_dir.join("replica.sqlite3")).unwrap();
        let channel = chat.create_channel("Old channel", &[], &[], "old").unwrap();
        let lifecycle = LifecycleStore::open_under_data_dir(dir.path()).unwrap();
        let old_card = lifecycle
            .create_channel_kanban_card(
                &channel.channel_id,
                "Preserve me",
                Some("review"),
                Some("human"),
                None,
                None,
            )
            .unwrap();
        let card = card_from_record(old_card);
        drop(lifecycle);
        drop(chat);
        let mut reopened = crate::services::build_real_app_state(options).unwrap();
        reopened.sessions = Arc::new(
            crate::services::RemoteSessionMergedService::new(reopened.sessions.clone(), vec![])
                .unwrap(),
        );
        assert_eq!(
            reopened
                .channel_kanban
                .as_ref()
                .unwrap()
                .list_channel_kanban_cards(&channel.channel_id)
                .await
                .unwrap()
                .cards,
            vec![card]
        );
    }
}
