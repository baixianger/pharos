//! Common bounded HTTP parsing for the PostgreSQL Node adapter.
//! The adapter must invoke the checked same-pool domain authority; this module
//! never treats a parsed tenant or bearer as authentication.
use axum::{body::{Body,to_bytes},http::{HeaderMap,header}};
use std::collections::HashSet;

pub(super) fn origin_allowed(headers:&HeaderMap,origins:&HashSet<String>)->bool {
    let mut values=headers.get_all(header::ORIGIN).iter();
    match (values.next(),values.next()) {
        (Some(value),None)=>value.to_str().ok().filter(|s|s.is_ascii() && *s!="null").is_some_and(|s|origins.contains(s)),
        _=>false,
    }
}
pub(super) fn bearer(headers:&HeaderMap)->Option<&str> {
    if headers.contains_key(header::COOKIE) { return None }
    let mut values=headers.get_all(header::AUTHORIZATION).iter();
    match (values.next(),values.next()) {
        (Some(value),None)=>value.to_str().ok().and_then(|s|s.strip_prefix("Bearer ")).filter(|s|!s.is_empty()),
        _=>None,
    }
}
pub(super) async fn json_body<T:serde::de::DeserializeOwned>(headers:&HeaderMap,body:Body)->Result<T,()> {
    let mut values=headers.get_all(header::CONTENT_TYPE).iter();
    let content=match (values.next(),values.next()) {(Some(v),None)=>v.to_str().ok(),_=>None};
    if content.and_then(|s|s.split(';').next()).map(str::trim)!=Some("application/json") {return Err(())}
    let bytes=to_bytes(body,16384).await.map_err(|_|())?;
    serde_json::from_slice(&bytes).map_err(|_|())
}
#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;
    #[test] fn duplicate_origins_and_bearers_fail_closed() {
        let mut h=HeaderMap::new();let origins=HashSet::from(["https://host.invalid".to_owned()]);
        h.append(header::ORIGIN,HeaderValue::from_static("https://host.invalid"));assert!(origin_allowed(&h,&origins));
        h.append(header::ORIGIN,HeaderValue::from_static("https://host.invalid"));assert!(!origin_allowed(&h,&origins));
        h.append(header::AUTHORIZATION,HeaderValue::from_static("Bearer synthetic"));assert_eq!(bearer(&h),Some("synthetic"));
        h.append(header::AUTHORIZATION,HeaderValue::from_static("Bearer synthetic"));assert_eq!(bearer(&h),None);
        h.remove(header::AUTHORIZATION);h.append(header::AUTHORIZATION,HeaderValue::from_static("Bearer synthetic"));h.insert(header::COOKIE,HeaderValue::from_static("synthetic=1"));assert_eq!(bearer(&h),None);
    }
    #[tokio::test] async fn duplicate_type_and_oversized_body_fail_closed() {
        let mut h=HeaderMap::new();h.append(header::CONTENT_TYPE,HeaderValue::from_static("application/json"));
        assert!(json_body::<serde_json::Value>(&h,Body::from("{}")).await.is_ok());
        h.append(header::CONTENT_TYPE,HeaderValue::from_static("application/json"));assert!(json_body::<serde_json::Value>(&h,Body::from("{}")).await.is_err());
        h.remove(header::CONTENT_TYPE);h.append(header::CONTENT_TYPE,HeaderValue::from_static("application/json"));assert!(json_body::<serde_json::Value>(&h,Body::from(vec![b' ';16385])).await.is_err());
    }
}
