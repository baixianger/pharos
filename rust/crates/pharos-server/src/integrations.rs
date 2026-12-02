//! Verify inbound deliveries before handing them to the durable inbox.
//! The caller loads subscriptions from private operator configuration; tenants,
//! channels, principals, and secrets never come from request payloads.
use hmac::{Hmac, Mac};
use serde_json::Value;
use sha2::{Digest, Sha256};

type HmacSha256 = Hmac<Sha256>;
const MAX_BODY: usize = 256 * 1024;

pub use crate::WebhookAuthMode as AuthMode;

/// Construct a generic webhook subscription (compatibility helper for HeaderSecret/HmacSha256).
pub fn generic_with_header_secret(
    id: impl Into<String>,
    tenant: impl Into<String>,
    channel: impl Into<String>,
    principal: impl Into<String>,
    secret: Vec<u8>,
) -> Subscription {
    Subscription {
        id: id.into(),
        tenant: tenant.into(),
        channel: channel.into(),
        principal: principal.into(),
        source: Source::Generic,
        secret,
    }
}

#[derive(Clone, Debug)]
pub enum Source {
    Github {
        repository_id: i64,
        installation_id: Option<i64>,
    },
    Linear {
        organization_id: String,
        team_id: Option<String>,
        project_id: Option<String>,
    },
    /// Any external system calling a per-Channel hook (ADR-0013). The hook id is
    /// the subscription id; there is no provider-side identity to match.
    Generic,
}
/// Secret is intentionally not Debug, serialized, or included in errors.
pub struct Subscription {
    pub id: String,
    pub tenant: String,
    pub channel: String,
    pub principal: String,
    pub source: Source,
    pub secret: Vec<u8>,
}
pub struct Delivery<'a> {
    pub delivery_id: &'a str,
    pub signature: &'a str,
    pub event: Option<&'a str>,
    pub body: &'a [u8],
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Accepted,
    Duplicate,
    Ignored,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rejection {
    Invalid,
    Forbidden,
    Conflict,
    Unavailable,
}
/// Implementations MUST atomically commit delivery id and body digest with the
/// authorized wake before returning Accepted. Reuse of an id with a different
/// digest must return Conflict; reuse of the same digest is Duplicate even if
/// an attacker varies the unsigned delivery header. Reopen preserves both.
pub trait DurableInbox {
    fn record(
        &mut self,
        subscription: &Subscription,
        delivery_id: &str,
        digest: &[u8; 32],
        event: &str,
        body: &[u8],
    ) -> Result<Outcome, Rejection>;
}
fn nonempty(value: &str, max: usize) -> bool {
    !value.is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}
// Preserve whole values only: never turn a truncated or malformed ref/OID into
// a seemingly valid execution target. Absence does not reject the delivery.
fn push_ref(value: &Value) -> Option<&str> {
    let s = value.as_str()?;
    if s.len() > 1024
        || !s.starts_with("refs/")
        || s.ends_with('/')
        || s.ends_with('.')
        || s.contains("..")
        || s.contains("@{")
        || s.contains("//")
        || s.chars()
            .any(|c| c.is_control() || matches!(c, ' ' | '~' | '^' | ':' | '?' | '*' | '[' | '\\'))
        || s.split('/')
            .any(|part| part.is_empty() || part.starts_with('.') || part.ends_with(".lock"))
    {
        return None;
    }
    Some(s)
}

fn push_oid(value: &Value) -> Option<&str> {
    let s = value.as_str()?;
    if !matches!(s.len(), 40 | 64) || !s.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Some(s)
}

fn signature(secret: &[u8], header: &str, body: &[u8], github: bool) -> bool {
    let hex = if github {
        match header.strip_prefix("sha256=") {
            Some(v) => v,
            None => return false,
        }
    } else {
        header
    };
    if hex.len() != 64 || secret.len() < 16 || secret.len() > 4096 {
        return false;
    }
    let Ok(bytes) = hex::decode(hex) else {
        return false;
    };
    let Ok(mut mac) = HmacSha256::new_from_slice(secret) else {
        return false;
    };
    mac.update(body);
    mac.verify_slice(&bytes).is_ok()
}
pub fn verify_github_signature(secret: &[u8], header: &str, body: &[u8]) -> bool { signature(secret, header, body, true) }
/// Verify the Linear signature before resolving a signed issue via its API.
pub fn verify_linear_signature(secret: &[u8], header: &str, body: &[u8]) -> bool {
    signature(secret, header, body, false)
}
/// Generic hook scheme (ADR-0013): header `t=<unix ms>,v1=<hex>`, where `v1` is
/// HMAC-SHA256 over `"<t>."` followed by the raw body, and `t` is within five
/// minutes of now. Replays inside the window are absorbed by the inbox's
/// delivery-id (Idempotency-Key) dedupe.
fn generic_signature(secret: &[u8], header: &str, body: &[u8], now_ms: i64) -> bool {
    if secret.len() < 16 || secret.len() > 4096 {
        return false;
    }
    let mut timestamp = None;
    let mut digest = None;
    for part in header.split(',') {
        match part.split_once('=') {
            Some(("t", value)) if timestamp.is_none() => timestamp = Some(value),
            Some(("v1", value)) if digest.is_none() => digest = Some(value),
            _ => return false,
        }
    }
    let (Some(t), Some(hex)) = (timestamp, digest) else {
        return false;
    };
    let Ok(sent) = t.parse::<i64>() else {
        return false;
    };
    if now_ms.abs_diff(sent) > 300_000 || hex.len() != 64 {
        return false;
    }
    let Ok(bytes) = hex::decode(hex) else {
        return false;
    };
    let Ok(mut mac) = HmacSha256::new_from_slice(secret) else {
        return false;
    };
    mac.update(t.as_bytes());
    mac.update(b".");
    mac.update(body);
    mac.verify_slice(&bytes).is_ok()
}
/// Constant-time verification for `X-Pharos-Secret` header mode.
fn generic_header_secret(secret: &[u8], header: &str) -> bool {
    if secret.len() < 16 || secret.len() > 4096 || header.is_empty() || header.chars().any(char::is_control) {
        return false;
    }
    let header_bytes = header.as_bytes();
    if header_bytes.len() != secret.len() {
        return false;
    }
    let Ok(mut mac) = HmacSha256::new_from_slice(b"pharos-generic-header-secret-cmp-v1") else {
        return false;
    };
    mac.update(secret);
    let expected = mac.finalize().into_bytes();

    let Ok(mut check) = HmacSha256::new_from_slice(b"pharos-generic-header-secret-cmp-v1") else {
        return false;
    };
    check.update(header_bytes);
    check.verify_slice(&expected).is_ok()
}
/// Verify only the generic signature/header secret without touching an inbox.
pub fn verify_generic_auth(
    secret: &[u8],
    header: &str,
    body: &[u8],
    now_ms: i64,
    mode: AuthMode,
) -> bool {
    match mode {
        AuthMode::HmacSha256 => generic_signature(secret, header, body, now_ms),
        AuthMode::HeaderSecret => generic_header_secret(secret, header),
    }
}
/// Verify raw bytes and source before the inbox sees any input.
/// Defaults `Source::Generic` to `AuthMode::HmacSha256`.
pub fn accept(
    inbox: &mut impl DurableInbox,
    sub: &Subscription,
    delivery: &Delivery<'_>,
    now_ms: i64,
) -> Result<Outcome, Rejection> {
    accept_with_mode(inbox, sub, delivery, now_ms, AuthMode::HmacSha256)
}
/// Scope returned by a trusted provider API lookup for this exact issue.
/// The lookup must use a verified, non-revoked Linear connection, not webhook data.
pub struct LinearIssueScope {
    pub issue_id: String,
    pub organization_id: String,
    pub team_id: String,
    pub project_id: Option<String>,
}

/// Verify raw bytes and source with explicit generic `AuthMode` before the inbox sees any input.
pub fn accept_with_mode(
    inbox: &mut impl DurableInbox,
    sub: &Subscription,
    delivery: &Delivery<'_>,
    now_ms: i64,
    auth_mode: AuthMode,
) -> Result<Outcome, Rejection> {
    accept_with_linear_resolver(inbox, sub, delivery, now_ms, auth_mode, |_| Err(Rejection::Unavailable))
}

/// Resolve comment issue scope only after the raw payload signature is verified.
/// Resolver errors fail closed and must not be interpreted as a scope match.
pub fn accept_with_linear_resolver(
    inbox: &mut impl DurableInbox,
    sub: &Subscription,
    delivery: &Delivery<'_>,
    now_ms: i64,
    auth_mode: AuthMode,
    resolve_issue: impl FnOnce(&str) -> Result<LinearIssueScope, Rejection>,
) -> Result<Outcome, Rejection> {
    if !nonempty(&sub.id, 256)
        || !nonempty(&sub.tenant, 256)
        || !nonempty(&sub.channel, 256)
        || !nonempty(&sub.principal, 512)
        || !nonempty(delivery.delivery_id, 256)
        || delivery.body.is_empty()
        || delivery.body.len() > match sub.source { Source::Github { .. } => 25 * 1024 * 1024, Source::Linear { .. } => 1024 * 1024, Source::Generic => MAX_BODY }
    {
        return Err(Rejection::Invalid);
    }
    let github = matches!(sub.source, Source::Github { .. });
    let verified = match sub.source {
        Source::Generic => {
            verify_generic_auth(&sub.secret, delivery.signature, delivery.body, now_ms, auth_mode)
        }
        _ => signature(&sub.secret, delivery.signature, delivery.body, github),
    };
    if !verified {
        return Err(Rejection::Forbidden);
    }
    let body: Value = serde_json::from_slice(delivery.body).map_err(|_| Rejection::Invalid)?;
    let event = match &sub.source {
        Source::Github {
            repository_id,
            installation_id,
        } => {
            if body["repository"]["id"].as_i64() != Some(*repository_id)
                || installation_id.is_some_and(|id| body["installation"]["id"].as_i64() != Some(id))
            {
                return Err(Rejection::Forbidden);
            }
            match delivery.event {
                Some(
                    e @ ("push"
                    | "pull_request"
                    | "issues"
                    | "issue_comment"
                    | "check_run"
                    | "check_suite"
                    | "workflow_run"
                    | "workflow_job"
                    | "status"
                    | "deployment"
                    | "deployment_status"
                    | "pull_request_review"),
                ) => e,
                _ => return Ok(Outcome::Ignored),
            }
        }
        Source::Linear {
            organization_id,
            team_id,
            project_id,
        } => {
            if body["organizationId"].as_str() != Some(organization_id.as_str()) {
                return Err(Rejection::Forbidden);
            }
            let sent = body["webhookTimestamp"].as_i64().ok_or(Rejection::Invalid)?;
            if now_ms.abs_diff(sent) > 60_000 { return Err(Rejection::Forbidden); }
            if !matches!((body["type"].as_str(), body["action"].as_str()), (Some("Issue" | "Comment"), Some("create" | "update" | "remove"))) {
                return Ok(Outcome::Ignored);
            }
            let is_comment = body["type"].as_str() == Some("Comment");
            if is_comment && (team_id.is_some() || project_id.is_some()) {
                let issue_id = body["data"]["issueId"].as_str()
                    .filter(|id| nonempty(id, 256)).ok_or(Rejection::Forbidden)?;
                let scope = resolve_issue(issue_id)?;
                if scope.issue_id != issue_id || scope.organization_id != *organization_id
                    || team_id.as_ref().is_some_and(|id| *id != scope.team_id)
                    || project_id.as_ref().is_some_and(|id| scope.project_id.as_ref() != Some(id))
                {
                    return Err(Rejection::Forbidden);
                }
            } else if team_id.as_ref().is_some_and(|id| body["data"]["teamId"].as_str() != Some(id.as_str())) {
                return Err(Rejection::Forbidden);
            }
            // Issue project is signed in the payload; Comment scope is resolved above.
            if let Some(project) = project_id {
                if !is_comment && body["type"].as_str() != Some("Issue") {
                    return Ok(Outcome::Ignored);
                }
                if !is_comment && body["data"]["projectId"].as_str() != Some(project.as_str()) {
                    return Ok(Outcome::Ignored);
                }
            }
            match (body["type"].as_str(), body["action"].as_str()) {
                (Some("Issue" | "Comment"), Some("create" | "update" | "remove")) => {
                    body["type"].as_str().unwrap()
                }
                _ => return Ok(Outcome::Ignored),
            }
        }
        // Event names for a generic hook are caller-chosen labels, never trusted.
        Source::Generic => delivery
            .event
            .filter(|e| nonempty(e, 64))
            .unwrap_or("message"),
    };
    let digest: [u8; 32] = if matches!(sub.source, Source::Generic) {
        match auth_mode {
            AuthMode::HmacSha256 => {
                // The signed header carries the timestamp and a MAC over it. Hashing it
                // with the body means a replay of the same signed delivery is a
                // Duplicate whatever Idempotency-Key it carries, while an identical body
                // sent again later (a new signed timestamp) is a new delivery.
                let mut hasher = Sha256::new();
                hasher.update(delivery.signature.as_bytes());
                hasher.update(b"\n");
                hasher.update(delivery.body);
                hasher.finalize().into()
            }
            AuthMode::HeaderSecret => {
                // Never hash the raw secret into durable dedupe digests. In header-secret
                // mode, Idempotency-Key distinguishes separate deliveries of identical bodies.
                let mut hasher = Sha256::new();
                hasher.update(b"header-secret\0");
                hasher.update((delivery.delivery_id.len() as u64).to_be_bytes());
                hasher.update(delivery.delivery_id.as_bytes());
                hasher.update(b"\0");
                hasher.update(delivery.body);
                hasher.finalize().into()
            }
        }
    } else {
        Sha256::digest(delivery.body).into()
    };
    // Preset providers keep their bounded summaries. Generic below preserves the
    // JSON payload; the digest always covers the complete authenticated raw body.
    let bounded = |v: &Value| -> Option<String> {
        let text = match v {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            _ => return None,
        };
        Some(text.chars().take(256).collect())
    };
    let provider = match sub.source {
        Source::Github { .. } => "github",
        Source::Linear { .. } => "linear",
        Source::Generic => "generic",
    };
    let mut summary = serde_json::json!({
        "provider": provider,
        "event": event,
        "action": bounded(&body["action"]),
        "repositoryId": bounded(&body["repository"]["id"]),
        "installationId": bounded(&body["installation"]["id"]),
        "organizationId": bounded(&body["organizationId"]),
        "issueId": bounded(&body["data"]["issueId"]),
        "objectId": bounded(&body["data"]["id"]).or_else(|| bounded(&body["issue"]["id"])).or_else(|| bounded(&body["pull_request"]["id"])).or_else(|| bounded(&body["workflow_run"]["id"])),
        "number": bounded(&body["issue"]["number"]).or_else(|| bounded(&body["pull_request"]["number"])),
        "url": bounded(&body["url"]).or_else(|| bounded(&body["repository"]["html_url"])),
        "payloadOmitted": true,
    });
    if matches!(sub.source, Source::Github { .. }) && event == "push" {
        // GitHub uses all-zero OIDs for absent sides of a ref update. Preserve
        // that sentinel verbatim; it is not an object to fetch or check out.
        summary["ref"] = serde_json::json!(push_ref(&body["ref"]));
        summary["before"] = serde_json::json!(push_oid(&body["before"]));
        summary["after"] = serde_json::json!(push_oid(&body["after"]));
        summary["deleted"] = serde_json::json!(body["deleted"].as_bool());
    }
    if matches!(sub.source, Source::Generic) {
        // Preserve the complete JSON as untrusted input. Keep routing metadata
        // outside it so caller keys cannot replace the verified hook origin.
        fn sanitize(value: &mut Value) {
            match value {
                Value::String(s) => s.retain(|c| !c.is_control() || matches!(c, '\n' | '\t')),
                Value::Array(values) => values.iter_mut().for_each(sanitize),
                Value::Object(values) => values.values_mut().for_each(sanitize),
                _ => {}
            }
        }
        let mut payload = body.clone();
        sanitize(&mut payload);
        summary = serde_json::json!({
            "provider": provider,
            "event": event,
            "origin": format!("webhook:{}", sub.id),
            "payload": payload,
        });
    }
    let summary = summary.to_string();
    inbox.record(
        sub,
        delivery.delivery_id,
        &digest,
        event,
        summary.as_bytes(),
    )
}

#[cfg(test)]
mod generic_tests {
    use super::*;

    struct Capture {
        seen: Vec<(String, String, Vec<u8>, [u8; 32])>,
    }
    impl DurableInbox for Capture {
        fn record(
            &mut self,
            _subscription: &Subscription,
            delivery_id: &str,
            digest: &[u8; 32],
            event: &str,
            body: &[u8],
        ) -> Result<Outcome, Rejection> {
            self.seen
                .push((delivery_id.into(), event.into(), body.to_vec(), *digest));
            Ok(Outcome::Accepted)
        }
    }

    const SECRET: &[u8] = b"0123456789abcdef-secret";
    const NOW: i64 = 1_800_000_000_000;

    fn subscription() -> Subscription {
        Subscription {
            id: "hook-1".into(),
            tenant: "tenant".into(),
            channel: "channel".into(),
            principal: "principal".into(),
            source: Source::Generic,
            secret: SECRET.to_vec(),
        }
    }

    fn sign(t: i64, body: &[u8]) -> String {
        let mut mac = HmacSha256::new_from_slice(SECRET).unwrap();
        mac.update(t.to_string().as_bytes());
        mac.update(b".");
        mac.update(body);
        format!("t={t},v1={}", hex::encode(mac.finalize().into_bytes()))
    }

    fn deliver(
        header: &str,
        event: Option<&str>,
        body: &[u8],
    ) -> (Result<Outcome, Rejection>, Capture) {
        deliver_with_id("delivery-1", header, event, body)
    }

    fn deliver_with_id(
        delivery_id: &str,
        header: &str,
        event: Option<&str>,
        body: &[u8],
    ) -> (Result<Outcome, Rejection>, Capture) {
        let mut inbox = Capture { seen: Vec::new() };
        let incoming = Delivery {
            delivery_id,
            signature: header,
            event,
            body,
        };
        let outcome = accept(&mut inbox, &subscription(), &incoming, NOW);
        (outcome, inbox)
    }

    fn github_summary(value: Value, event: &str) -> Value {
        let body = value.to_string();
        let mut mac = HmacSha256::new_from_slice(SECRET).unwrap();
        mac.update(body.as_bytes());
        let sig = format!("sha256={}", hex::encode(mac.finalize().into_bytes()));
        let sub = Subscription {
            source: Source::Github {
                repository_id: 42,
                installation_id: None,
            },
            ..subscription()
        };
        let delivery = Delivery {
            delivery_id: "delivery",
            signature: &sig,
            event: Some(event),
            body: body.as_bytes(),
        };
        let mut inbox = Capture { seen: vec![] };
        assert_eq!(
            accept(&mut inbox, &sub, &delivery, NOW),
            Ok(Outcome::Accepted)
        );
        serde_json::from_slice(&inbox.seen[0].2).unwrap()
    }

    #[test]
    fn github_push_summary_keeps_valid_metadata_and_deletion_sentinel() {
        let before = "1".repeat(40);
        let after = "a".repeat(40);
        let body = serde_json::json!({"repository":{"id":42},"ref":"refs/heads/feature/topic", "before":before,"after":after,"deleted":false,"private":"not exposed"});
        let summary = github_summary(body.clone(), "push");
        assert_eq!(summary["ref"], body["ref"]);
        assert_eq!(summary["before"], body["before"]);
        assert_eq!(summary["after"], body["after"]);
        assert_eq!(summary["deleted"], false);
        assert_eq!(summary["payloadOmitted"], true);
        assert!(summary.get("private").is_none());
        let mut deleted = body;
        deleted["ref"] = serde_json::json!("refs/tags/v1.0");
        deleted["after"] = serde_json::json!("0".repeat(40));
        deleted["deleted"] = serde_json::json!(true);
        let summary = github_summary(deleted.clone(), "push");
        assert_eq!(summary["after"], deleted["after"]);
        assert_eq!(summary["deleted"], true);
    }

    #[test]
    fn github_push_invalid_fields_are_omitted_without_rejecting_event() {
        for invalid in [
            "refs/heads/a..b".to_owned(),
            "refs/heads/a\nnext".to_owned(),
            format!("refs/heads/{}", "x".repeat(1024)),
            "refs/heads/a.lock".to_owned(),
        ] {
            let summary = github_summary(
                serde_json::json!({"repository":{"id":42},"ref":invalid,"before":"a".repeat(41),"after":"g".repeat(40),"deleted":"true"}),
                "push",
            );
            for key in ["ref", "before", "after", "deleted"] {
                assert!(summary[key].is_null(), "{key}");
            }
        }
        let oversized = github_summary(serde_json::json!({"repository":{"id":42},"ref":"refs/heads/main","before":"a".repeat(4096),"after":"b".repeat(64),"deleted":false}), "push");
        assert!(oversized["before"].is_null());
        assert_eq!(oversized["after"], "b".repeat(64));
        let missing = github_summary(serde_json::json!({"repository":{"id":42}}), "push");
        assert!(missing["ref"].is_null());
        let other = github_summary(
            serde_json::json!({"repository":{"id":42},"ref":"refs/heads/main","after":"a".repeat(40)}),
            "issues",
        );
        assert!(other.get("ref").is_none());
    }

    #[test]
    fn linear_comment_requires_verified_issue_scope_after_signature() {
        let body = format!(r#"{{"organizationId":"org","type":"Comment","action":"create","webhookTimestamp":{NOW},"data":{{"id":"comment","issueId":"issue"}}}}"#);
        let mut mac = HmacSha256::new_from_slice(SECRET).unwrap();
        mac.update(body.as_bytes());
        let sig = hex::encode(mac.finalize().into_bytes());
        let sub = Subscription { id: "l".into(), tenant: "t".into(), channel: "c".into(), principal: "p".into(), source: Source::Linear { organization_id: "org".into(), team_id: Some("team".into()), project_id: Some("project".into()) }, secret: SECRET.to_vec() };
        let d = Delivery { delivery_id: "d", signature: &sig, event: None, body: body.as_bytes() };
        let mut inbox = Capture { seen: vec![] };
        assert_eq!(accept(&mut inbox, &sub, &d, NOW), Err(Rejection::Unavailable));
        let resolve = |team: &str| LinearIssueScope { issue_id: "issue".into(), organization_id: "org".into(), team_id: team.into(), project_id: Some("project".into()) };
        assert_eq!(accept_with_linear_resolver(&mut inbox, &sub, &d, NOW, AuthMode::HmacSha256, |_| Ok(resolve("other"))), Err(Rejection::Forbidden));
        assert!(inbox.seen.is_empty());
        assert_eq!(accept_with_linear_resolver(&mut inbox, &sub, &d, NOW, AuthMode::HmacSha256, |_| { let mut scope = resolve("team"); scope.project_id = Some("other".into()); Ok(scope) }), Err(Rejection::Forbidden));
        assert_eq!(accept_with_linear_resolver(&mut inbox, &sub, &d, NOW, AuthMode::HmacSha256, |_| { let mut scope = resolve("team"); scope.organization_id = "other".into(); Ok(scope) }), Err(Rejection::Forbidden));
        assert_eq!(accept_with_linear_resolver(&mut inbox, &sub, &d, NOW, AuthMode::HmacSha256, |_| Ok(resolve("team"))), Ok(Outcome::Accepted));
        let summary: Value = serde_json::from_slice(&inbox.seen[0].2).unwrap();
        assert_eq!(summary["issueId"], "issue");
        let bad = Delivery { signature: "invalid", ..d };
        assert_eq!(accept_with_linear_resolver(&mut inbox, &sub, &bad, NOW, AuthMode::HmacSha256, |_| panic!("lookup before authentication")), Err(Rejection::Forbidden));
    }

    #[test]
    fn valid_delivery_is_accepted_and_marked_with_its_origin() {
        let body = br#"{"text":"build failed on main"}"#;
        let (outcome, inbox) = deliver(&sign(NOW, body), Some("ci"), body);
        assert_eq!(outcome, Ok(Outcome::Accepted));
        assert_eq!(inbox.seen[0].0, "delivery-1");
        assert_eq!(inbox.seen[0].1, "ci");
        let summary: Value = serde_json::from_slice(&inbox.seen[0].2).unwrap();
        assert_eq!(summary["provider"], "generic");
        assert_eq!(summary["origin"], "webhook:hook-1");
        assert_eq!(summary["payload"]["text"], "build failed on main");
        assert!(summary.get("payloadOmitted").is_none());
    }

    #[test]
    fn generic_preserves_nested_json_and_sanitizes_all_string_values() {
        let body = br#"{"text":"a\u001bb\nc\td\re","origin":"untrusted","extra":{"items":[{"value":"x\u0000y\u007fz"},42,true,null]}}"#;
        let (outcome, inbox) = deliver(&sign(NOW, body), None, body);
        assert_eq!(outcome, Ok(Outcome::Accepted));
        let summary: Value = serde_json::from_slice(&inbox.seen[0].2).unwrap();
        assert_eq!(summary["origin"], "webhook:hook-1");
        assert_eq!(summary["payload"]["origin"], "untrusted");
        assert_eq!(summary["payload"]["text"], "ab\nc\tde");
        assert_eq!(summary["payload"]["extra"]["items"], serde_json::json!([{"value":"xyz"},42,true,null]));
    }

    #[test]
    fn generic_accepts_whole_json_at_hard_body_limit() {
        for value in [serde_json::json!([1, {"extra": true}]), serde_json::json!(null), serde_json::json!("top-level")] {
            let body = value.to_string();
            let (outcome, inbox) = deliver(&sign(NOW, body.as_bytes()), None, body.as_bytes());
            assert_eq!(outcome, Ok(Outcome::Accepted));
            let summary: Value = serde_json::from_slice(&inbox.seen[0].2).unwrap();
            assert_eq!(summary["payload"], value);
        }
        let body = serde_json::json!({"extra": "x".repeat(256 * 1024 - 12)}).to_string();
        assert_eq!(body.len(), 256 * 1024);
        let (outcome, inbox) = deliver(&sign(NOW, body.as_bytes()), None, body.as_bytes());
        assert_eq!(outcome, Ok(Outcome::Accepted));
        let summary: Value = serde_json::from_slice(&inbox.seen[0].2).unwrap();
        assert_eq!(summary["payload"].to_string(), body);
    }

    #[test]
    fn tampered_body_or_wrong_secret_is_forbidden() {
        let body = br#"{"text":"original"}"#;
        let header = sign(NOW, body);
        let (outcome, inbox) = deliver(&header, None, br#"{"text":"changed!"}"#);
        assert_eq!(outcome, Err(Rejection::Forbidden));
        assert!(inbox.seen.is_empty());

        let mut wrong_sub = subscription();
        wrong_sub.secret = b"wrong-secret-0123456789abcdef".to_vec();
        let mut wrong_inbox = Capture { seen: Vec::new() };
        let incoming = Delivery {
            delivery_id: "delivery-wrong-secret",
            signature: &header,
            event: None,
            body,
        };
        assert_eq!(
            accept(&mut wrong_inbox, &wrong_sub, &incoming, NOW),
            Err(Rejection::Forbidden)
        );
        assert!(wrong_inbox.seen.is_empty());

        // Secrets shorter than 16 bytes are refused even if MAC matches.
        let short_secret = b"too-short";
        let mut mac = HmacSha256::new_from_slice(short_secret).unwrap();
        mac.update(NOW.to_string().as_bytes());
        mac.update(b".");
        mac.update(body);
        let short_header = format!("t={NOW},v1={}", hex::encode(mac.finalize().into_bytes()));
        let mut short_sub = subscription();
        short_sub.secret = short_secret.to_vec();
        let mut short_inbox = Capture { seen: Vec::new() };
        let short_incoming = Delivery {
            delivery_id: "delivery-short-secret",
            signature: &short_header,
            event: None,
            body,
        };
        assert_eq!(
            accept(&mut short_inbox, &short_sub, &short_incoming, NOW),
            Err(Rejection::Forbidden)
        );
    }

    #[test]
    fn timestamp_window_is_five_minutes() {
        let body = br#"{"text":"x"}"#;
        assert_eq!(
            deliver(&sign(NOW - 300_000, body), None, body).0,
            Ok(Outcome::Accepted)
        );
        assert_eq!(
            deliver(&sign(NOW + 300_000, body), None, body).0,
            Ok(Outcome::Accepted)
        );
        assert_eq!(
            deliver(&sign(NOW - 300_001, body), None, body).0,
            Err(Rejection::Forbidden)
        );
        assert_eq!(
            deliver(&sign(NOW + 300_001, body), None, body).0,
            Err(Rejection::Forbidden)
        );
    }

    #[test]
    fn malformed_signature_headers_are_forbidden() {
        let body = br#"{"text":"x"}"#;
        let good = sign(NOW, body);
        let digest = good.split("v1=").nth(1).unwrap().to_owned();
        for header in [
            String::new(),
            "t=1".to_owned(),
            format!("v1={digest}"),
            format!("t={NOW},v1={digest},v1={digest}"),
            format!("t={NOW},v1={digest},extra=1"),
            format!("t=abc,v1={digest}"),
            format!("t={NOW},v1=zz"),
        ] {
            assert_eq!(
                deliver(&header, None, body).0,
                Err(Rejection::Forbidden),
                "accepted {header}"
            );
        }
    }

    #[test]
    fn full_text_is_preserved_and_event_label_is_sanitized() {
        let long = "x".repeat(5000);
        let body = format!(r#"{{"text":"{long}"}}"#).into_bytes();
        let (outcome, inbox) = deliver(&sign(NOW, &body), Some("bad\nlabel"), &body);
        assert_eq!(outcome, Ok(Outcome::Accepted));
        assert_eq!(inbox.seen[0].1, "message");
        let summary: Value = serde_json::from_slice(&inbox.seen[0].2).unwrap();
        assert_eq!(summary["payload"]["text"].as_str().unwrap().chars().count(), 5000);
    }

    #[test]
    fn digest_separates_repeated_bodies_but_absorbs_replays() {
        let body = br#"{"text":"tick"}"#;
        let digest = |delivery_id: &str, t: i64| {
            deliver_with_id(delivery_id, &sign(t, body), None, body).1.seen[0].3
        };
        // Same signed delivery under a different Idempotency-Key: same digest,
        // so the inbox treats it as a replay.
        assert_eq!(digest("key-a", NOW), digest("key-b", NOW));
        // An identical body sent later carries a new signed timestamp.
        assert_ne!(digest("key-a", NOW), digest("key-a", NOW + 1_000));
    }

    #[test]
    fn control_characters_are_stripped_from_text_but_newlines_stay() {
        let body = serde_json::json!({ "text": "a\u{1b}[31mb\nc\td\u{7}" })
            .to_string()
            .into_bytes();
        let (_, inbox) = deliver(&sign(NOW, &body), None, &body);
        let summary: Value = serde_json::from_slice(&inbox.seen[0].2).unwrap();
        assert_eq!(summary["payload"]["text"], "a[31mb\nc\td");
    }

    #[test]
    fn non_json_body_is_invalid_even_when_signed() {
        let body = b"plain text, not json";
        assert_eq!(
            deliver(&sign(NOW, body), None, body).0,
            Err(Rejection::Invalid)
        );
    }

    #[test]
    fn header_secret_mode_verifies_constant_time_and_hides_secret_from_digest() {
        let secret_str = std::str::from_utf8(SECRET).unwrap();
        let sub = generic_with_header_secret("hook-hs", "tenant", "channel", "principal", SECRET.to_vec());
        let body = br#"{"text":"hello header secret"}"#;

        let mut inbox = Capture { seen: Vec::new() };
        let ok = accept_with_mode(
            &mut inbox,
            &sub,
            &Delivery {
                delivery_id: "d-1",
                signature: secret_str,
                event: Some("ping"),
                body,
            },
            NOW,
            AuthMode::HeaderSecret,
        );
        assert_eq!(ok, Ok(Outcome::Accepted));
        assert_eq!(inbox.seen.len(), 1);
        assert_eq!(inbox.seen[0].1, "ping");

        // Wrong secret or wrong length is rejected.
        for bad in ["wrong-secret-0123456789", "", "0123456789abcdef-secre"] {
            let mut bad_inbox = Capture { seen: Vec::new() };
            assert_eq!(
                accept_with_mode(
                    &mut bad_inbox,
                    &sub,
                    &Delivery {
                        delivery_id: "d-bad",
                        signature: bad,
                        event: None,
                        body,
                    },
                    NOW,
                    AuthMode::HeaderSecret,
                ),
                Err(Rejection::Forbidden)
            );
            assert!(bad_inbox.seen.is_empty());
        }

        // Different delivery_id produces a distinct digest in HeaderSecret mode.
        let mut inbox2 = Capture { seen: Vec::new() };
        accept_with_mode(
            &mut inbox2,
            &sub,
            &Delivery {
                delivery_id: "d-2",
                signature: secret_str,
                event: Some("ping"),
                body,
            },
            NOW,
            AuthMode::HeaderSecret,
        )
        .unwrap();
        assert_ne!(inbox.seen[0].3, inbox2.seen[0].3);
    }
}
