//! Phase B: GitHub multi-repo bindings, HMAC-SHA256 webhook verification,
//! delivery deduplication, and low-noise SuperAgent dispatch.

use pharos_api::{ClientEvent, SendThreadMessageRequest};
use pharos_thread::{DEFAULT_MAX_AUTO_HOPS, SenderIdentity};
use serde_json::Value;

use crate::services::{CreateThreadKanbanCardRequest, thread_delivery};
use crate::state::AppState;

const K256: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

fn sha256(data: &[u8]) -> [u8; 32] {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut padded = data.to_vec();
    let bit_len = (data.len() as u64).wrapping_mul(8);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (i, word) in w.iter_mut().take(16).enumerate() {
            let base = i * 4;
            *word = u32::from_be_bytes([
                chunk[base],
                chunk[base + 1],
                chunk[base + 2],
                chunk[base + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K256[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        for (slot, delta) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *slot = slot.wrapping_add(delta);
        }
    }

    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

/// Standard RFC 2104 HMAC-SHA256.
pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut k_block = [0u8; 64];
    if key.len() > 64 {
        let hashed = sha256(key);
        k_block[..32].copy_from_slice(&hashed);
    } else {
        k_block[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..64 {
        ipad[i] ^= k_block[i];
        opad[i] ^= k_block[i];
    }
    let mut inner = Vec::with_capacity(64 + data.len());
    inner.extend_from_slice(&ipad);
    inner.extend_from_slice(data);
    let inner_hash = sha256(&inner);

    let mut outer = Vec::with_capacity(64 + 32);
    outer.extend_from_slice(&opad);
    outer.extend_from_slice(&inner_hash);
    sha256(&outer)
}

/// Verify GitHub's `X-Hub-Signature-256: sha256=<hex>` in constant time.
pub fn verify_github_signature(secret: &str, payload: &[u8], header: Option<&str>) -> bool {
    let Some(raw) = header.map(str::trim) else {
        return false;
    };
    let Some(hex_sig) = raw.strip_prefix("sha256=") else {
        return false;
    };
    if hex_sig.len() != 64 {
        return false;
    }
    let mut provided = [0u8; 32];
    for (i, chunk) in hex_sig.as_bytes().as_chunks::<2>().0.iter().enumerate() {
        let Ok(s) = std::str::from_utf8(chunk) else {
            return false;
        };
        let Ok(byte) = u8::from_str_radix(s, 16) else {
            return false;
        };
        provided[i] = byte;
    }
    let expected = hmac_sha256(secret.as_bytes(), payload);
    let mut diff = 0u8;
    for (a, b) in provided.iter().zip(expected.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}

/// Decide whether a GitHub webhook event warrants escalating to the human Kanban
/// board (ordinary PRs and comments stay in the Thread/SuperAgent flow).
pub fn is_high_importance_github_event(event_name: &str, payload: &Value) -> Option<String> {
    let conclusion = payload
        .pointer("/check_run/conclusion")
        .or_else(|| payload.pointer("/workflow_run/conclusion"))
        .and_then(Value::as_str);
    if matches!(
        conclusion,
        Some("failure" | "action_required" | "timed_out")
    ) {
        return Some(format!(
            "GitHub {event_name} reported conclusion={}",
            conclusion.unwrap_or("unknown")
        ));
    }
    if payload
        .get("requiresHuman")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return Some(format!("GitHub {event_name} requires human decision"));
    }
    None
}

pub fn summarize_github_event(event_name: &str, payload: &Value) -> String {
    let repo = payload
        .pointer("/repository/full_name")
        .and_then(Value::as_str)
        .unwrap_or("unknown-repo");
    let action = payload.get("action").and_then(Value::as_str).unwrap_or("");
    let title = payload
        .pointer("/pull_request/title")
        .or_else(|| payload.pointer("/issue/title"))
        .or_else(|| payload.pointer("/check_run/name"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let url = payload
        .pointer("/pull_request/html_url")
        .or_else(|| payload.pointer("/comment/html_url"))
        .or_else(|| payload.pointer("/issue/html_url"))
        .or_else(|| payload.pointer("/repository/html_url"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let mut parts = vec![format!("[GitHub {event_name}] {repo}")];
    if !action.is_empty() {
        parts.push(format!("action={action}"));
    }
    if !title.is_empty() {
        parts.push(format!("title={title:?}"));
    }
    if !url.is_empty() {
        parts.push(url.to_string());
    }
    parts.join(" · ")
}

/// Process a verified, deduplicated GitHub webhook event across every bound Thread.
pub async fn dispatch_github_event(
    state: &AppState,
    delivery_id: &str,
    github_host: &str,
    repo_id: &str,
    event_name: &str,
    payload: &Value,
) -> Result<Vec<String>, String> {
    let Some(store) = state.thread_store.as_ref() else {
        return Err("thread store unavailable".into());
    };
    let bindings = store
        .threads_for_github_repo(github_host, repo_id)
        .map_err(|e| e.to_string())?;
    let summary = summarize_github_event(event_name, payload);
    let mut routed_threads = Vec::new();

    for binding in bindings {
        if !binding.allowed_events.is_empty()
            && !binding
                .allowed_events
                .iter()
                .any(|allowed| allowed == event_name || allowed == "*")
        {
            continue;
        }
        let thread_name = store
            .room_name_for(&binding.thread_id)
            .unwrap_or_else(|_| binding.thread_id.clone());
        let sa = match store.get_superagent_config(&binding.thread_id) {
            Ok(sa) => sa,
            Err(err) => {
                let msg = err.to_string();
                let _ = store.update_github_delivery_status(delivery_id, "failed", Some(&msg));
                return Err(msg);
            }
        };
        let target_member = sa
            .member_id
            .clone()
            .filter(|m| !m.trim().is_empty())
            .into_iter()
            .collect::<Vec<_>>();

        let sender = SenderIdentity {
            member_id: "human".into(),
            nick: "GitHub".into(),
        };
        let send_res = match store.dispatch_github_thread_message_atomic(
            delivery_id,
            &binding.thread_id,
            &sender,
            SendThreadMessageRequest {
                text: format!("{summary} (delivery={delivery_id})"),
                target_member_ids: target_member,
                reply_to_message_id: None,
                idempotency_key: None,
            },
            DEFAULT_MAX_AUTO_HOPS,
        ) {
            Ok(Some(res)) => res,
            Ok(None) => continue,
            Err(err) => {
                let msg = err.to_string();
                let _ = store.update_github_delivery_status(delivery_id, "failed", Some(&msg));
                return Err(msg);
            }
        };

        let mut message = send_res.message.clone();
        message.timestamp = crate::services::real_thread::normalize_timestamp(&message.timestamp);
        state.events.publish(ClientEvent::ThreadMessageReceived {
            thread_message: message,
        });

        for del in &send_res.deliveries {
            let is_sa = sa.member_id.as_deref() == Some(&del.member_id);
            let _ = thread_delivery::deliver_single_wake(state, del, is_sa).await;
        }

        if let Some(reason) = is_high_importance_github_event(event_name, payload) {
            let _ = state
                .sessions
                .create_thread_kanban_card(
                    &thread_name,
                    CreateThreadKanbanCardRequest {
                        title: format!("GitHub escalation: {event_name}"),
                        status: Some("blocked".into()),
                        assignee_member_id: sa.member_id.clone(),
                        session_id: sa.session_id.clone(),
                        blocker_reason: Some(format!("[github:{delivery_id}] {reason}")),
                    },
                )
                .await;
        }

        routed_threads.push(thread_name);
    }

    let _ = store.update_github_delivery_status(delivery_id, "succeeded", None);
    Ok(routed_threads)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hmac_sha256_matches_rfc_4231_case_2_and_github_header() {
        let key = b"Jefe";
        let data = b"what do ya want for nothing?";
        let mac = hmac_sha256(key, data);
        let hex: String = mac.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex,
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        assert!(verify_github_signature(
            "Jefe",
            data,
            Some(&format!("sha256={hex}"))
        ));
        assert!(!verify_github_signature(
            "Jefe",
            data,
            Some("sha256=deadbeef")
        ));
        assert!(!verify_github_signature(
            "wrong",
            data,
            Some(&format!("sha256={hex}"))
        ));
    }
}
