//! Event-driven Session queue consumption independent of an open client.

use pharos_api::{ClientEvent, SessionActivityStatus};

use crate::state::NodeState;

/// Attempt one queued item. The queue store provides durable single-claim and
/// uncertain-result protection; the Session service serializes actual sends.
pub(crate) async fn drain_node_if_ready(state: &NodeState, session_id: &str) {
    drain(state, session_id, false).await;
}
pub(crate) async fn drain_node_after_explicit_retry(state: &NodeState, session_id: &str) {
    drain(state, session_id, true).await;
}

async fn drain(state: &NodeState, session_id: &str, allow_unknown: bool) {
    let lock = state.session_dispatch_lock(session_id);
    let _guard = lock.lock().await;
    let Ok(session) = state.sessions.get_session(session_id).await else {
        return;
    };
    if !matches!(
        session.status,
        SessionActivityStatus::Idle | SessionActivityStatus::Stopped
    ) && !(allow_unknown && session.status == SessionActivityStatus::Unknown)
    {
        return;
    }
    let Ok(approvals) = state
        .approvals
        .list_pending(Some(session_id.to_owned()))
        .await
    else {
        return;
    };
    let Ok(questions) = state
        .questions
        .list_pending(Some(session_id.to_owned()))
        .await
    else {
        return;
    };
    if !approvals.is_empty() || !questions.is_empty() {
        return;
    }
    if let Err(error) = state.sessions.drain_session_queue(session_id).await {
        tracing::warn!(session_id, ?error, "automatic session queue drain failed");
    }
}

async fn reconcile_ready_sessions(state: &NodeState, tasks: &mut tokio::task::JoinSet<()>) {
    match state.sessions.list_sessions().await {
        Ok(sessions) => {
            for session in sessions {
                if matches!(
                    session.status,
                    SessionActivityStatus::Idle | SessionActivityStatus::Stopped
                ) {
                    let state = state.clone();
                    tasks.spawn(async move {
                        drain(&state, &session.session_id, false).await;
                    });
                }
            }
        }
        Err(error) => tracing::warn!(?error, "could not reconcile session queues"),
    }
}

/// Start one listener for the application runtime. No periodic polling is used.
pub(crate) fn spawn(
    state: NodeState,
    mut stop: tokio::sync::watch::Receiver<bool>,
) -> tokio::task::JoinHandle<()> {
    let mut events = state.events.subscribe();
    tokio::spawn(async move {
        let mut tasks = tokio::task::JoinSet::new();
        tokio::select! {
            biased;
            _ = stop.changed() => { tasks.shutdown().await; return; },
            _ = reconcile_ready_sessions(&state, &mut tasks) => {}
        }
        loop {
            let event = tokio::select! {
                biased;
                _ = stop.changed() => break,
                event = events.recv() => event,
            };
            let session_id = match event {
                Ok(ClientEvent::SessionUpdated { session })
                    if session.status == SessionActivityStatus::Idle =>
                {
                    session.session_id
                }
                Ok(ClientEvent::TurnCompleted { turn }) => turn.session_id,
                Ok(_) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    tracing::warn!("session queue event listener lagged; reconciling queues");
                    tokio::select! {
                        biased;
                        _ = stop.changed() => break,
                        _ = reconcile_ready_sessions(&state, &mut tasks) => {}
                    }
                    continue;
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            };
            let state = state.clone();
            tasks.spawn(async move { drain(&state, &session_id, false).await });
            while tasks.try_join_next().is_some() {}
        }
        tasks.shutdown().await;
    })
}
