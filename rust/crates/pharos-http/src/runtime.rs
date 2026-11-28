//! Explicit ownership of Node and combined background services.
use crate::state::{AppState, NodeState};
use std::sync::atomic::Ordering;

/// Owns Node workers; dropping it requests shutdown, while `shutdown` also joins.
pub struct NodeRuntime {
    stop: tokio::sync::watch::Sender<bool>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
    approval: Option<tokio::task::JoinHandle<()>>,
    approval_stop: tokio::sync::watch::Sender<bool>,
    active: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl NodeRuntime {
    pub fn start(state: &NodeState) -> Result<Self, &'static str> {
        tokio::runtime::Handle::try_current().map_err(|_| "Node runtime requires Tokio")?;
        state
            .runtime_active
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| "Node runtime already started")?;
        let (stop, rx) = tokio::sync::watch::channel(false);
        let mut tasks = vec![crate::services::session_queue_worker::spawn(
            state.clone(),
            rx.clone(),
        )];
        let (approval_stop, approval_rx) = tokio::sync::watch::channel(false);
        let approval = Some(state.spawn_approval_tap_until(approval_rx));
        if let Some(sessions) = &state.native_sessions {
            if let Some(task) = sessions.spawn_native_question_poller(rx) {
                tasks.push(task);
            }
        }
        Ok(Self {
            stop,
            tasks,
            approval,
            approval_stop,
            active: state.runtime_active.clone(),
        })
    }

    pub async fn stop_producers(&mut self) {
        let _ = self.stop.send(true);
        while let Some(task) = self.tasks.last_mut() {
            if let Err(error) = task.await {
                tracing::warn!(?error, "Node producer failed during shutdown");
            }
            self.tasks.pop();
        }
    }
    pub async fn finish(mut self) {
        self.stop_producers().await;
        let _ = self.approval_stop.send(true);
        if let Some(task) = self.approval.as_mut() {
            if let Err(error) = task.await {
                tracing::warn!(?error, "approval tap failed during shutdown");
            }
        }
        self.approval.take();
        self.active.store(false, Ordering::Release);
    }
    pub async fn shutdown(self) {
        self.finish().await;
    }
}
impl Drop for NodeRuntime {
    fn drop(&mut self) {
        if self.tasks.is_empty() && self.approval.is_none() {
            return;
        }
        let _ = self.stop.send(true);
        let tasks = std::mem::take(&mut self.tasks);
        let approval = self.approval.take();
        let approval_stop = self.approval_stop.clone();
        let active = self.active.clone();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                for task in tasks {
                    let _ = task.await;
                }
                let _ = approval_stop.send(true);
                if let Some(task) = approval {
                    let _ = task.await;
                }
                active.store(false, Ordering::Release);
            });
        } else {
            for task in tasks {
                task.abort();
            }
            if let Some(task) = approval {
                task.abort();
            }
            active.store(false, Ordering::Release);
        }
    }
}

/// Combined composition adds collaboration workers to the same Node runtime.
pub struct AppRuntime {
    node: Option<NodeRuntime>,
    stop: tokio::sync::watch::Sender<bool>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}
impl AppRuntime {
    pub fn start(state: &AppState) -> Result<Self, &'static str> {
        let node = NodeRuntime::start(&state.node_state())?;
        let (stop, rx) = tokio::sync::watch::channel(false);
        let mut tasks = Vec::new();
        if state.chat_store.is_some() {
            tasks.push(
                crate::services::thread_delivery::spawn_event_driven_wake_replay(state.clone(), rx),
            );
        }
        Ok(Self {
            node: Some(node),
            stop,
            tasks,
        })
    }
    pub async fn stop_producers(&mut self) {
        let _ = self.stop.send(true);
        if let Some(node) = self.node.as_mut() {
            node.stop_producers().await;
        }
        while let Some(task) = self.tasks.last_mut() {
            if let Err(error) = task.await {
                tracing::warn!(?error, "collaboration worker failed during shutdown");
            }
            self.tasks.pop();
        }
    }
    pub async fn finish(mut self) {
        self.stop_producers().await;
        if let Some(node) = self.node.take() {
            node.finish().await;
        }
    }
    pub async fn shutdown(self) {
        self.finish().await;
    }
}
impl Drop for AppRuntime {
    fn drop(&mut self) {
        let _ = self.stop.send(true);
        let tasks = std::mem::take(&mut self.tasks);
        let node = self.node.take();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                for task in tasks {
                    let _ = task.await;
                }
                if let Some(node) = node {
                    node.finish().await;
                }
            });
        } else {
            for task in tasks {
                task.abort();
            }
            drop(node);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        SqliteChatStore, api_router,
        services::{EventBus, FakeSessionService, SessionService},
    };
    use std::sync::Arc;

    #[tokio::test]
    async fn cancelled_stop_retains_producer_until_joined() {
        let (stop, _) = tokio::sync::watch::channel(false);
        let (approval_stop, _) = tokio::sync::watch::channel(false);
        let (release, wait) = tokio::sync::oneshot::channel::<()>();
        let active = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let mut runtime = NodeRuntime {
            stop,
            approval_stop,
            active: active.clone(),
            approval: None,
            tasks: vec![tokio::spawn(async move {
                let _ = wait.await;
            })],
        };
        assert!(
            tokio::time::timeout(
                std::time::Duration::from_millis(10),
                runtime.stop_producers()
            )
            .await
            .is_err()
        );
        assert_eq!(runtime.tasks.len(), 1);
        drop(runtime);
        tokio::task::yield_now().await;
        assert!(active.load(Ordering::Acquire));
        release.send(()).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(1), async {
            while active.load(Ordering::Acquire) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn routers_are_pure_and_runtime_can_stop_and_restart() {
        let events = EventBus::new(32);
        let state = AppState::new(
            Arc::new(SqliteChatStore::open_in_memory().unwrap()),
            Arc::new(FakeSessionService::new(events.clone())),
            events.clone(),
        );
        let _first = api_router(state.clone());
        let _second = api_router(state.clone());
        assert_eq!(events.receiver_count(), 0);
        let runtime = AppRuntime::start(&state).unwrap();
        assert_eq!(events.receiver_count(), 3);
        assert!(AppRuntime::start(&state).is_err());
        let _third = api_router(state.clone());
        assert_eq!(events.receiver_count(), 3);
        runtime.shutdown().await;
        assert_eq!(events.receiver_count(), 0);
        let runtime = AppRuntime::start(&state).unwrap();
        assert_eq!(events.receiver_count(), 3);
        runtime.shutdown().await;
        assert_eq!(events.receiver_count(), 0);
    }
    struct QueueProbe {
        fake: FakeSessionService,
        pending: std::sync::atomic::AtomicUsize,
        hang_list: bool,
        list_entered: tokio::sync::Notify,
    }

    #[async_trait::async_trait]
    impl crate::services::SessionService for QueueProbe {
        async fn list_sessions(
            &self,
        ) -> Result<Vec<pharos_api::SessionSummary>, pharos_api::PharosApiError> {
            if self.hang_list {
                self.list_entered.notify_one();
                std::future::pending().await
            } else {
                self.fake.list_sessions().await
            }
        }
        async fn get_session(
            &self,
            id: &str,
        ) -> Result<pharos_api::SessionSummary, pharos_api::PharosApiError> {
            self.fake.get_session(id).await
        }
        async fn list_history(
            &self,
            id: &str,
        ) -> Result<Vec<pharos_api::CanonicalTurn>, pharos_api::PharosApiError> {
            self.fake.list_history(id).await
        }
        async fn send_message(
            &self,
            id: &str,
            req: pharos_api::SendSessionMessageRequest,
        ) -> Result<pharos_api::CanonicalTurn, pharos_api::PharosApiError> {
            self.fake.send_message(id, req).await
        }
        async fn steer(
            &self,
            id: &str,
            req: pharos_api::SteerSessionRequest,
        ) -> Result<(), pharos_api::PharosApiError> {
            self.fake.steer(id, req).await
        }
        async fn resolve_approval(
            &self,
            id: &str,
            req: pharos_api::ResolveApprovalRequest,
        ) -> Result<(), pharos_api::PharosApiError> {
            self.fake.resolve_approval(id, req).await
        }
        async fn progress(
            &self,
            id: &str,
        ) -> Result<pharos_api::SessionProgress, pharos_api::PharosApiError> {
            self.fake.progress(id).await
        }
        async fn list_projects(
            &self,
        ) -> Result<Vec<pharos_api::ProjectSummary>, pharos_api::PharosApiError> {
            self.fake.list_projects().await
        }
        async fn inventory(
            &self,
        ) -> Result<pharos_api::HostInventorySnapshot, pharos_api::PharosApiError> {
            self.fake.inventory().await
        }
        async fn drain_session_queue(
            &self,
            id: &str,
        ) -> Result<crate::services::SessionQueueListResponse, pharos_api::PharosApiError> {
            self.pending.store(0, Ordering::SeqCst);
            Ok(crate::services::SessionQueueListResponse {
                session_id: id.into(),
                items: vec![],
            })
        }
    }

    #[tokio::test]
    async fn stopped_runtime_does_not_drain_and_restart_reconciles() {
        let events = EventBus::new(32);
        let probe = Arc::new(QueueProbe {
            fake: FakeSessionService::new(events.clone()),
            pending: std::sync::atomic::AtomicUsize::new(0),
            hang_list: false,
            list_entered: tokio::sync::Notify::new(),
        });
        let state = AppState::new(
            Arc::new(SqliteChatStore::open_in_memory().unwrap()),
            probe.clone(),
            events.clone(),
        );
        let session = probe.list_sessions().await.unwrap().remove(0);
        let runtime = AppRuntime::start(&state).unwrap();
        runtime.shutdown().await;
        probe.pending.store(1, Ordering::SeqCst);
        let _router = api_router(state.clone());
        events.publish(pharos_api::ClientEvent::SessionUpdated { session });
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        assert_eq!(probe.pending.load(Ordering::SeqCst), 1);
        let runtime = AppRuntime::start(&state).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while probe.pending.load(Ordering::SeqCst) != 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        runtime.shutdown().await;
    }
    #[tokio::test]
    async fn shutdown_interrupts_stalled_startup_reconciliation() {
        let events = EventBus::new(32);
        let probe = Arc::new(QueueProbe {
            fake: FakeSessionService::new(events.clone()),
            pending: std::sync::atomic::AtomicUsize::new(0),
            hang_list: true,
            list_entered: tokio::sync::Notify::new(),
        });
        let state = AppState::new(
            Arc::new(SqliteChatStore::open_in_memory().unwrap()),
            probe.clone(),
            events,
        );
        let runtime = AppRuntime::start(&state).unwrap();
        probe.list_entered.notified().await;
        tokio::time::timeout(std::time::Duration::from_millis(200), runtime.shutdown())
            .await
            .expect("stalled list_sessions prevented shutdown");
    }
    #[tokio::test]
    async fn approval_published_during_shutdown_is_durable_after_finish() {
        use crate::services::{ApprovalService, FileApprovalService};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("approvals.json");
        let events = EventBus::new(32);
        let state = AppState::with_approvals(
            Arc::new(SqliteChatStore::open_in_memory().unwrap()),
            Arc::new(FakeSessionService::new(events.clone())),
            events.clone(),
            Arc::new(FileApprovalService::open(&path).unwrap()),
        );
        let mut runtime = AppRuntime::start(&state).unwrap();
        let mut stop = runtime.stop.subscribe();
        runtime.tasks.push(tokio::spawn(async move {
            let _ = stop.changed().await;
            events.publish(pharos_api::ClientEvent::ApprovalRequired {
                approval: pharos_api::ApprovalRequest {
                    approval_id: "shutdown-approval".into(),
                    session_id: "session".into(),
                    native: Default::default(),
                    kind: pharos_api::ApprovalKind::ToolPermission {
                        tool_name: "shell".into(),
                        params: serde_json::json!({}),
                        explanation: None,
                    },
                    available_choices: None,
                },
            });
        }));
        runtime.shutdown().await;
        let reopened = FileApprovalService::open(&path).unwrap();
        assert!(reopened.get("shutdown-approval").await.unwrap().is_some());
    }
}
