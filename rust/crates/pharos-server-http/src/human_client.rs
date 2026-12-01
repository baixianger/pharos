//! Header classification only; every route must still authenticate the user.
use axum::http::{header, HeaderMap};
use std::collections::HashSet;

pub fn human_headers(h: &HeaderMap) -> bool {
    let mut auth = h.get_all(header::AUTHORIZATION).iter();
    let mut cookies = h.get_all(header::COOKIE).iter();
    match (auth.next(), auth.next(), cookies.next(), cookies.next()) {
        (None, None, Some(_), None) => true,
        (Some(value), None, None, None) => value.to_str().ok().and_then(|v| v.strip_prefix("Bearer ")).is_some_and(|token| !token.is_empty() && !token.starts_with("phn1_") && !token.starts_with("pha1_") && !token.chars().any(char::is_whitespace)),
        _ => false,
    }
}

/// Cookies need the configured Origin; a bearer-only client may omit Origin.
pub fn origin(h: &HeaderMap, allowed: &HashSet<String>) -> bool {
    let mut origins = h.get_all(header::ORIGIN).iter();
    match (origins.next(), origins.next()) {
        (Some(v), None) => v.to_str().ok().filter(|s| s.is_ascii() && *s != "null").is_some_and(|s| allowed.contains(s)),
        (None, None) => human_headers(h) && h.contains_key(header::AUTHORIZATION),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;
    #[test]
    fn identity_and_origin_are_independent_gates() {
        let allowed = HashSet::from(["https://example.test".to_owned()]);
        let mut h = HeaderMap::new();
        h.insert(header::AUTHORIZATION, HeaderValue::from_static("Bearer user-session"));
        assert!(human_headers(&h)); assert!(origin(&h, &allowed));
        h.insert(header::ORIGIN, HeaderValue::from_static("https://other.test"));
        assert!(!origin(&h, &allowed));
        h.remove(header::ORIGIN); h.insert(header::COOKIE, HeaderValue::from_static("session=x"));
        assert!(!human_headers(&h)); assert!(!origin(&h, &allowed));
        h.remove(header::COOKIE); h.insert(header::AUTHORIZATION, HeaderValue::from_static("Bearer phn1_node"));
        assert!(!human_headers(&h)); assert!(!origin(&h, &allowed));
        h.insert(header::AUTHORIZATION, HeaderValue::from_static("Bearer pha1_agent"));
        assert!(!human_headers(&h)); assert!(!origin(&h, &allowed));
        h.remove(header::AUTHORIZATION); h.insert(header::COOKIE, HeaderValue::from_static("session=x"));
        assert!(human_headers(&h)); assert!(!origin(&h, &allowed));
        h.insert(header::ORIGIN, HeaderValue::from_static("https://example.test"));
        assert!(origin(&h, &allowed));
        h.append(header::ORIGIN, HeaderValue::from_static("https://example.test"));
        assert!(!origin(&h, &allowed));
    }
}
