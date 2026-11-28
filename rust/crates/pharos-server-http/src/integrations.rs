//! Bounded raw webhook HTTP boundary. Backend must load the subscription and
//! validate live configured actor authority before invoking the durable inbox.
use async_trait::async_trait;
use axum::{
    body::{to_bytes, Body},
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::post,
    Router,
};
use std::sync::Arc;

#[derive(Clone, Copy)]
pub enum Provider {
    Github,
    Linear,
}
#[derive(Debug, Clone, Copy)]
pub enum DeliveryResult {
    Accepted,
    Duplicate,
    Ignored,
    Invalid,
    Forbidden,
    Conflict,
    Unavailable,
}
#[async_trait]
pub trait Backend: Send + Sync + 'static {
    async fn receive(
        &self,
        provider: Provider,
        subscription: &str,
        signature: &str,
        delivery: &str,
        event: Option<&str>,
        raw: &[u8],
    ) -> DeliveryResult;
}
fn one<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut a = headers.get_all(name).iter();
    match (a.next(), a.next()) {
        (Some(v), None) => v.to_str().ok(),
        _ => None,
    }
}
async fn handle(
    backend: Arc<dyn Backend>,
    provider: Provider,
    subscription: String,
    headers: HeaderMap,
    body: Body,
) -> StatusCode {
    if subscription.is_empty()
        || subscription.len() > 256
        || subscription.chars().any(char::is_control)
    {
        return StatusCode::BAD_REQUEST;
    }
    let (signature, delivery, event) = match provider {
        Provider::Github => (
            one(&headers, "x-hub-signature-256"),
            one(&headers, "x-github-delivery"),
            one(&headers, "x-github-event"),
        ),
        Provider::Linear => (
            one(&headers, "linear-signature"),
            one(&headers, "linear-delivery"),
            None,
        ),
    };
    let (Some(signature), Some(delivery)) = (signature, delivery) else {
        return StatusCode::UNAUTHORIZED;
    };
    let raw = match to_bytes(body, 256 * 1024).await {
        Ok(v) => v,
        Err(_) => return StatusCode::PAYLOAD_TOO_LARGE,
    };
    match backend
        .receive(provider, &subscription, signature, delivery, event, &raw)
        .await
    {
        DeliveryResult::Accepted | DeliveryResult::Duplicate | DeliveryResult::Ignored => {
            StatusCode::OK
        }
        DeliveryResult::Invalid => StatusCode::BAD_REQUEST,
        DeliveryResult::Forbidden => StatusCode::FORBIDDEN,
        DeliveryResult::Conflict => StatusCode::CONFLICT,
        DeliveryResult::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
    }
}
async fn github(
    State(backend): State<Arc<dyn Backend>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Body,
) -> StatusCode {
    handle(backend, Provider::Github, id, headers, body).await
}
async fn linear(
    State(backend): State<Arc<dyn Backend>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Body,
) -> StatusCode {
    handle(backend, Provider::Linear, id, headers, body).await
}
pub fn router(backend: Arc<dyn Backend>) -> Router {
    Router::new()
        .route("/webhooks/github/{subscriptionId}", post(github))
        .route("/webhooks/linear/{subscriptionId}", post(linear))
        .with_state(backend)
}
