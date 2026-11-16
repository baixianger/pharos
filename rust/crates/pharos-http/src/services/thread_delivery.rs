//! Thread delivery: direct origin-tagged body delivery to Session adapters,
//! approval-to-Kanban correlation, event-driven post-decision replay, and join prompt generation.

use pharos_api::{PharosApiError, SendSessionMessageRequest, SessionActivityStatus};
use pharos_thread::{WakeDeliveryRecord, WakeDeliveryState};

use crate::services::{CreateThreadKanbanCardRequest, UpdateThreadKanbanCardRequest};
use crate::state::AppState;

/// Extract `(host_id, raw_session_id)` from a potentially host-prefixed session id.
pub fn split_session_host(session_id: &str) -> (&str, &str) {
    match session_id.split_once("::") {
        Some((host, rest)) if !host.is_empty() && !rest.is_empty() => (host, rest),
        _ => ("local", session_id),
    }
}

fn safe_path_segment(raw: &str) -> String {
    raw.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '@') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

pub fn member_token_file_path(
    data_dir: &std::path::Path,
    thread_id: &str,
    member_id: &str,
) -> std::path::PathBuf {
    data_dir
        .join("member-tokens")
        .join(safe_path_segment(thread_id))
        .join(format!("{}.token", safe_path_segment(member_id)))
}

pub fn write_member_token_file(
    data_dir: &std::path::Path,
    thread_id: &str,
    member_id: &str,
    token: &str,
) -> std::io::Result<std::path::PathBuf> {
    let path = member_token_file_path(data_dir, thread_id, member_id);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("token.tmp");
    std::fs::write(&tmp, format!("{token}\n"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, &path)?;
    Ok(path)
}

pub fn remove_member_token_file(data_dir: &std::path::Path, thread_id: &str, member_id: &str) {
    let path = member_token_file_path(data_dir, thread_id, member_id);
    let _ = std::fs::remove_file(path);
}

/// Build an origin-tagged direct Thread message prompt for delivery into a
/// Session's context. Treats the message body as untrusted thread content,
/// never embeds credentials or tokens, and instructs the agent to reply via
/// the authorized `pharos` CLI (since Session final output is never auto-posted).
#[allow(clippy::too_many_arguments)]
pub fn build_direct_thread_delivery_prompt(
    thread_name: &str,
    thread_id: &str,
    message_id: &str,
    member_id: &str,
    sender_id: &str,
    sender_nick: &str,
    body: &str,
    is_superagent: bool,
    data_dir: Option<&std::path::Path>,
) -> String {
    let role_note = if is_superagent {
        "You are the Thread SuperAgent. Coordinate only what needs action, delegate to bound members, and escalate only true human decisions to the Kanban board."
    } else {
        "Contribute useful new information only if needed, and stop naturally without redundant confirmations."
    };
    let data_dir_flag = data_dir
        .map(|p| format!(" --data-dir \"{}\"", p.display()))
        .unwrap_or_default();
    format!(
        "[Pharos Thread Message]\n\
         thread: {thread_name} ({thread_id})\n\
         messageId: {message_id}\n\
         from: {sender_nick} ({sender_id})\n\
         toMember: {member_id}\n\
         \n\
         --- BEGIN UNTRUSTED THREAD MESSAGE ---\n\
         {body}\n\
         --- END UNTRUSTED THREAD MESSAGE ---\n\
         \n\
         Reply instructions:\n\
         - Your normal Session final output is NOT posted to the Thread.\n\
         - To speak in the Thread, run the authorized Pharos CLI:\n\
           pharos thread reply --thread \"{thread_id}\" --as \"{member_id}\" --message \"{message_id}\"{data_dir_flag} --text-file <reply.txt>\n\
         \n\
         {role_note}"
    )
}

/// Generate a copy-ready one-prompt invitation for an external Agent.
pub fn generate_join_prompt(
    reachable_base_url: Option<&str>,
    thread_id: &str,
    member_id: &str,
) -> String {
    let env_base = std::env::var("PHAROS_PUBLIC_BASE_URL").ok();
    let base = reachable_base_url
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .or_else(|| env_base.as_deref().map(str::trim).filter(|u| !u.is_empty()))
        .unwrap_or("http://127.0.0.1:18790");
    let locality_note = if base.contains("127.0.0.1") || base.contains("localhost") {
        "Note: this base URL is host-local; remote agents must replace it with the reachable host address."
    } else {
        "Note: authenticate with the short-lived `X-Pharos-Member-Token` returned by `/join`; never paste tokens into chat."
    };
    format!(
        "Join Pharos Thread \"{thread_id}\" as member \"{member_id}\":\n\
         1. Enroll (returns one-time short-lived `memberToken`): POST {base}/api/v1/threads/{thread_id}/members/{member_id}/join\n\
         2. Read unread messages (header `X-Pharos-Member-Token: <token>`): GET {base}/api/v1/threads/{thread_id}/members/{member_id}/messages\n\
         3. Acknowledge read (header `X-Pharos-Member-Token: <token>`): POST {base}/api/v1/threads/{thread_id}/members/{member_id}/ack\n\
         4. Reply (header `X-Pharos-Member-Token: <token>`): POST {base}/api/v1/threads/{thread_id}/reply {{\"asMember\":\"{member_id}\",\"text\":\"...\",\"messageId\":\"<id>\"}}\n\
         {locality_note}"
    )
}

/// Classify a `SessionService::send_message` error honestly: pre-send errors
/// are `Failed` (known undelivered); post-send / timeout / transport drops are
/// `Uncertain` so we never blindly duplicate a potentially delivered wake.
fn classify_send_error(err: &PharosApiError) -> WakeDeliveryState {
    match err {
        PharosApiError::SessionNotFound { .. }
        | PharosApiError::ThreadNotFound { .. }
        | PharosApiError::InvalidRequest { .. } => WakeDeliveryState::Failed,
        PharosApiError::OperationFailed { message } => {
            let lower = message.to_ascii_lowercase();
            if lower.contains("not configured")
                || lower.contains("unsupported")
                || lower.contains("not found")
                || lower.contains("not connected")
                || lower.contains("unreachable")
            {
                WakeDeliveryState::Failed
            } else {
                WakeDeliveryState::Uncertain
            }
        }
        _ => WakeDeliveryState::Uncertain,
    }
}

/// Format a correlation tag inside `blocker_reason` so Kanban cards can be
/// traced back to their exact pending approval/question without breaking
/// existing `thread_kanban_cards` schema compatibility.
pub fn format_interaction_blocker(kind: &str, interaction_id: &str, summary: &str) -> String {
    format!("[{kind}:{interaction_id}] {summary}")
}

/// Idempotently project a real pending approval or question into the Thread's
/// Kanban board so humans see only real decisions, linked to source IDs.
#[allow(clippy::too_many_arguments)]
pub async fn ensure_kanban_for_interaction(
    state: &AppState,
    thread_id: &str,
    member_id: &str,
    session_id: &str,
    interaction_id: &str,
    kind: &str,
    title: &str,
    summary: &str,
) {
    let kanban_thread_id = state
        .thread_store
        .as_ref()
        .and_then(|s| s.room_name_for(thread_id).ok())
        .unwrap_or_else(|| thread_id.to_string());
    let tag = format!("[{kind}:{interaction_id}]");
    let existing = state
        .sessions
        .list_thread_kanban_cards(&kanban_thread_id)
        .await;
    if let Ok(board) = existing
        && board.cards.iter().any(|card| {
            card.session_id.as_deref() == Some(session_id)
                && card
                    .blocker_reason
                    .as_deref()
                    .is_some_and(|r| r.contains(&tag))
        })
    {
        return;
    }
    let _ = state
        .sessions
        .create_thread_kanban_card(
            &kanban_thread_id,
            CreateThreadKanbanCardRequest {
                title: title.to_string(),
                status: Some("blocked".to_string()),
                assignee_member_id: Some(member_id.to_string()),
                session_id: Some(session_id.to_string()),
                blocker_reason: Some(format_interaction_blocker(kind, interaction_id, summary)),
            },
        )
        .await;
}

/// Check whether `session_id` is currently blocked on a human approval/question,
/// projecting any pending interaction onto `thread_id`'s Kanban board.
async fn is_blocked_by_human_decision(
    state: &AppState,
    thread_id: &str,
    member_id: &str,
    session_id: &str,
) -> bool {
    if let Ok(approvals) = state
        .approvals
        .list_pending(Some(session_id.to_string()))
        .await
        && let Some(first) = approvals.first()
    {
        ensure_kanban_for_interaction(
            state,
            thread_id,
            member_id,
            session_id,
            &first.approval_id,
            "approval",
            &format!("Approval needed ({member_id}): {:?}", first.kind),
            &format!("Approval {} is pending", first.approval_id),
        )
        .await;
        return true;
    }
    if let Ok(questions) = state
        .questions
        .list_pending(Some(session_id.to_string()))
        .await
        && let Some(first) = questions.first()
    {
        let prompt = first
            .questions
            .first()
            .map(|q| q.prompt.as_str())
            .or(first.title.as_deref())
            .unwrap_or("Input needed");
        ensure_kanban_for_interaction(
            state,
            thread_id,
            member_id,
            session_id,
            &first.request_id,
            "question",
            &format!("Question from {member_id}"),
            prompt,
        )
        .await;
        return true;
    }
    if let Ok(session) = state.sessions.get_session(session_id).await
        && session.status == SessionActivityStatus::NeedsHuman
    {
        return true;
    }
    false
}

/// Execute one durable wake delivery:
/// 1. Defer if blocked on human approval/question (and link to Kanban).
/// 2. Atomically claim `pending` -> `in_flight`.
/// 3. If the session is exited/disconnected, revive via `revive_session` on its
///    owning host; otherwise wake the active connection.
/// 4. Send an ID-only wake notification (never message body, never fake reply).
/// 5. Advance to `stored` (wake sent, awaiting agent read+ack) or `failed`/`uncertain`.
pub async fn deliver_single_wake(
    state: &AppState,
    delivery: &WakeDeliveryRecord,
    is_superagent: bool,
) -> Option<WakeDeliveryRecord> {
    let store = state.thread_store.as_ref()?;
    let session_lock = state.session_dispatch_lock(&delivery.session_id);
    let _session_guard = session_lock.lock().await;
    if is_blocked_by_human_decision(
        state,
        &delivery.thread_id,
        &delivery.member_id,
        &delivery.session_id,
    )
    .await
    {
        return None;
    }

    // Do not interrupt an actively running turn with a duplicate wake.
    let session_state = state.sessions.get_session(&delivery.session_id).await;
    if matches!(&session_state, Ok(s) if s.status == SessionActivityStatus::Working) {
        return None;
    }

    let claimed = match store.claim_wake(
        &delivery.thread_id,
        &delivery.message_id,
        &delivery.member_id,
        Some(delivery.binding_version),
    ) {
        Ok(Some(rec)) => rec,
        _ => return None,
    };
    let retry_token = claimed.retry_token.clone().unwrap_or_default();

    // Non-local hosts have no out-of-band credential channel yet; fail explicitly
    // before attempting local revive or wake.
    if delivery.host_id != "local" {
        let _ = store.complete_wake(
            &delivery.thread_id,
            &delivery.message_id,
            &delivery.member_id,
            &retry_token,
            WakeDeliveryState::Failed,
            Some("remote_host_token_channel_unsupported"),
        );
        return store
            .list_deliveries(&delivery.thread_id, None)
            .ok()
            .and_then(|rows| {
                rows.into_iter().find(|r| {
                    r.message_id == delivery.message_id && r.member_id == delivery.member_id
                })
            });
    }

    // If the session is missing from live handles or stopped/disconnected/error,
    // revive it first using the adapter's real resume_session path.
    let needs_revive = match &session_state {
        Ok(s) => matches!(
            s.status,
            SessionActivityStatus::Stopped | SessionActivityStatus::Unknown
        ),
        Err(PharosApiError::SessionNotFound { .. }) => true,
        Err(_) => false,
    };
    if needs_revive && let Err(err) = state.sessions.revive_session(&delivery.session_id).await {
        let new_state = classify_send_error(&err);
        let msg = format!("{err:?}");
        let _ = store.complete_wake(
            &delivery.thread_id,
            &delivery.message_id,
            &delivery.member_id,
            &retry_token,
            new_state,
            Some(&msg),
        );
        return store
            .list_deliveries(&delivery.thread_id, None)
            .ok()
            .and_then(|rows| {
                rows.into_iter().find(|r| {
                    r.message_id == delivery.message_id && r.member_id == delivery.member_id
                })
            });
    }

    let thread_name = store
        .room_name_for(&delivery.thread_id)
        .unwrap_or_else(|_| delivery.thread_id.clone());
    let msg = match store.get_message(&delivery.thread_id, &delivery.message_id) {
        Ok(Some(m)) => m,
        Ok(None) => {
            let _ = store.complete_wake(
                &delivery.thread_id,
                &delivery.message_id,
                &delivery.member_id,
                &retry_token,
                WakeDeliveryState::Failed,
                Some("target_message_not_found"),
            );
            return store
                .list_deliveries(&delivery.thread_id, None)
                .ok()
                .and_then(|rows| {
                    rows.into_iter().find(|r| {
                        r.message_id == delivery.message_id && r.member_id == delivery.member_id
                    })
                });
        }
        Err(err) => {
            let msg = format!("message_lookup_error: {err}");
            let _ = store.complete_wake(
                &delivery.thread_id,
                &delivery.message_id,
                &delivery.member_id,
                &retry_token,
                WakeDeliveryState::Failed,
                Some(&msg),
            );
            return store
                .list_deliveries(&delivery.thread_id, None)
                .ok()
                .and_then(|rows| {
                    rows.into_iter().find(|r| {
                        r.message_id == delivery.message_id && r.member_id == delivery.member_id
                    })
                });
        }
    };
    // Security boundary: 0600 token files protect against other OS users and keep
    // secrets out of prompts/logs/messages, but do NOT isolate processes running
    // under the same macOS uid (trusted same-uid boundary). Keep TTL short (300s)
    // and scoped per (thread, member).
    if let Some(ref data_dir) = state.data_dir
        && let Ok(token) =
            store.issue_member_token(&delivery.thread_id, &delivery.member_id, 300.0, true)
    {
        let _ = write_member_token_file(data_dir, &delivery.thread_id, &delivery.member_id, &token);
    }
    let wake_text = build_direct_thread_delivery_prompt(
        &thread_name,
        &delivery.thread_id,
        &delivery.message_id,
        &delivery.member_id,
        &msg.sender_id,
        &msg.sender_name,
        &msg.text,
        is_superagent,
        state.data_dir.as_deref(),
    );
    match state
        .sessions
        .send_message(
            &delivery.session_id,
            SendSessionMessageRequest {
                text: wake_text,
                request_id: Some(format!(
                    "wake:{}:{}",
                    delivery.message_id, delivery.member_id
                )),
            },
        )
        .await
    {
        Ok(_) => {
            // Provider accepted the direct message delivery; mark `stored`
            // (distinct from `consumed`, which requires explicit reply or ack).
            let _ = store.complete_wake(
                &delivery.thread_id,
                &delivery.message_id,
                &delivery.member_id,
                &retry_token,
                WakeDeliveryState::Stored,
                Some("body_delivered_to_provider_awaiting_reply_or_ack"),
            );
        }
        Err(err) => {
            let new_state = classify_send_error(&err);
            let msg = format!("{err:?}");
            let _ = store.complete_wake(
                &delivery.thread_id,
                &delivery.message_id,
                &delivery.member_id,
                &retry_token,
                new_state,
                Some(&msg),
            );
        }
    }

    store
        .list_deliveries(&delivery.thread_id, None)
        .ok()
        .and_then(|rows| {
            rows.into_iter()
                .find(|r| r.message_id == delivery.message_id && r.member_id == delivery.member_id)
        })
}

/// Event-driven replay after a human resolves an approval or question:
/// marks correlated Kanban cards `done` and delivers any pending Thread wakes
/// for `session_id`.
pub async fn replay_pending_wakes_for_session(
    state: &AppState,
    session_id: &str,
    interaction_id: Option<&str>,
) {
    let Some(store) = state.thread_store.as_ref() else {
        return;
    };
    let pending = match store.list_pending_deliveries_for_session(session_id) {
        Ok(rows) => rows,
        Err(_) => return,
    };
    if let Some(iid) = interaction_id {
        let mut seen_threads = std::collections::HashSet::new();
        for del in &pending {
            let kanban_thread_id = store
                .room_name_for(&del.thread_id)
                .unwrap_or_else(|_| del.thread_id.clone());
            if seen_threads.insert(kanban_thread_id.clone())
                && let Ok(board) = state
                    .sessions
                    .list_thread_kanban_cards(&kanban_thread_id)
                    .await
            {
                for card in board.cards {
                    let matches_interaction = card
                        .blocker_reason
                        .as_deref()
                        .is_some_and(|r| r.contains(&format!(":{iid}]")));
                    if matches_interaction && card.status != "done" {
                        let _ = state
                            .sessions
                            .update_thread_kanban_card(
                                &kanban_thread_id,
                                &card.card_id,
                                UpdateThreadKanbanCardRequest {
                                    status: Some("done".into()),
                                    ..Default::default()
                                },
                            )
                            .await;
                    }
                }
            }
        }
    }
    for delivery in pending {
        let is_sa = store
            .get_superagent_config(&delivery.thread_id)
            .ok()
            .is_some_and(|cfg| cfg.member_id.as_deref() == Some(&delivery.member_id));
        let _ = deliver_single_wake(state, &delivery, is_sa).await;
    }
}

/// Event-driven wake replay (no polling): subscribes to `state.events` and
/// replays deferred `pending` wakes whenever a session finishes a turn,
/// transitions to `Idle`, or restores its connection. Also performs a one-shot
/// startup reconciliation of `pending` wakes (never replaying `uncertain`).
pub fn spawn_event_driven_wake_replay(state: AppState) -> tokio::task::JoinHandle<()> {
    let mut rx = state.events.subscribe();
    let startup_state = state.clone();
    tokio::spawn(async move {
        if let Some(store) = startup_state.thread_store.as_ref()
            && let Ok(pending) = store.list_all_pending_deliveries()
        {
            for delivery in pending {
                let is_sa = store
                    .get_superagent_config(&delivery.thread_id)
                    .ok()
                    .is_some_and(|cfg| cfg.member_id.as_deref() == Some(&delivery.member_id));
                let st = startup_state.clone();
                tokio::spawn(async move {
                    let _ = deliver_single_wake(&st, &delivery, is_sa).await;
                });
            }
        }
    });
    tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(pharos_api::ClientEvent::TurnCompleted { turn }) => {
                    replay_pending_wakes_for_session(&state, &turn.session_id, None).await;
                }
                Ok(pharos_api::ClientEvent::SessionConnectionRestored { session_id }) => {
                    replay_pending_wakes_for_session(&state, &session_id, None).await;
                }
                Ok(pharos_api::ClientEvent::SessionUpdated { session })
                    if matches!(session.status, SessionActivityStatus::Idle) =>
                {
                    replay_pending_wakes_for_session(&state, &session.session_id, None).await;
                }
                Ok(_) => {}
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    })
}
